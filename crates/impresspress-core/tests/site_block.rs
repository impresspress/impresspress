#![cfg(feature = "block-site")]
//! A site from its published versions: what a visitor gets while its owner
//! publishes, undoes and fails to, and what is kept.
//!
//! The owner's side is called as the block itself. What a visitor gets comes
//! from a runtime that the production builder made with `site::install`, over
//! the same database and store, through its `site-main` flow.

use std::{
    collections::BTreeSet,
    future::Future,
    sync::{Arc, Mutex},
};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use futures::{future::BoxFuture, FutureExt};
use impresspress_core::{
    blocks::site::{
        self, config,
        store::{self, FOLDER},
        versions::{self, FileEntry, NotPublished, Version},
        SiteBlock, SiteShared,
    },
    builder::{fill_config_service, ImpresspressBuilder, RuntimeConfig},
    crypto::JwtSecret,
    pages_site::content_security_policy,
    test_support::{FailingDbOpContext, FailingServiceOpContext, TestContext},
    util::{json_map, sha256_hex, RecordExt},
};
use serde_json::json;
use wafer_block::{
    http_codec::{build_http_message, collect_http_response, HttpResponseParts},
    ErrorCode, WaferError,
};
use wafer_core::{
    clients::database as db,
    interfaces::{
        network::service::{NetworkError, NetworkService, Request, Response},
        storage::service::{
            FolderInfo, ListOptions, ObjectInfo, ObjectList, StorageError, StorageService,
        },
    },
};
use wafer_run::{Block as _, Context, InputStream, Message, OutputStream, Wafer};

const HOST: &str = "bakery.example";
const NO_PAGE: &str = "There is no page at this address.";
const NO_PAGES: &str = "This site has no pages yet.";

// ---------------------------------------------------------------------------
// A site, its owner and its visitors
// ---------------------------------------------------------------------------

struct NoNetwork;

#[wafer_block::wafer_async_trait]
impl NetworkService for NoNetwork {
    async fn do_request(&self, request: &Request) -> Result<Response, NetworkError> {
        Err(NetworkError::Other(request.url.clone()))
    }
}

/// A store that does not answer.
struct NoStorage;

fn no_storage<T>() -> Result<T, StorageError> {
    Err(StorageError::Internal("the store is gone".into()))
}

#[wafer_block::wafer_async_trait]
impl StorageService for NoStorage {
    async fn put(&self, _: &str, _: &str, _: &[u8], _: &str) -> Result<(), StorageError> {
        no_storage()
    }
    async fn get(&self, _: &str, _: &str) -> Result<(Vec<u8>, ObjectInfo), StorageError> {
        no_storage()
    }
    async fn delete(&self, _: &str, _: &str) -> Result<(), StorageError> {
        no_storage()
    }
    async fn list(&self, _: &str, _: &ListOptions) -> Result<ObjectList, StorageError> {
        no_storage()
    }
    async fn create_folder(&self, _: &str, _: bool) -> Result<(), StorageError> {
        no_storage()
    }
    async fn delete_folder(&self, _: &str) -> Result<(), StorageError> {
        no_storage()
    }
    async fn list_folders(&self) -> Result<Vec<FolderInfo>, StorageError> {
        no_storage()
    }
}

async fn runtime(ctx: &TestContext, storage: Arc<dyn StorageService>) -> Wafer {
    const SECRET: &str = "site-block-test-secret-0123456789-0123456789";
    let (builder, ()) = RuntimeConfig::new()
        .install(
            ImpresspressBuilder::new()
                .database(ctx.database_service(), wafer_sql_utils::Backend::Sqlite)
                .storage(storage),
            |map| {
                let service = Arc::new(wafer_core::service_blocks::config::EnvConfigService::new());
                (fill_config_service(service, map), ())
            },
        )
        .expect("read the shared configuration");
    let builder = builder
        .crypto(Arc::new(
            wafer_block_crypto::service::Argon2JwtCryptoService::new(SECRET.to_string())
                .expect("a usable secret"),
        ))
        .jwt_secret(JwtSecret::new(SECRET.to_string()).expect("a usable secret"))
        .network(Arc::new(NoNetwork))
        .logger(Arc::new(wafer_core::service_blocks::logger::TracingLogger));
    let mut wafer = site::install(builder).build().expect("build the runtime");
    wafer.seal().await.expect("seal the runtime");
    wafer
}

/// What happens before the first call of this operation.
type Meanwhile = (&'static str, BoxFuture<'static, ()>);

/// `ctx` with something odd about it: its reads of the store are answered by
/// `shown`, or `meanwhile` happens just before the first call of an operation,
/// as if another process did it.
#[derive(Clone)]
struct Odd {
    ctx: TestContext,
    shown: Option<TestContext>,
    meanwhile: Arc<Mutex<Option<Meanwhile>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Odd {
    fn new(ctx: &TestContext) -> Self {
        Self {
            ctx: ctx.clone(),
            shown: None,
            meanwhile: Arc::default(),
            calls: Arc::default(),
        }
    }

    fn showing(ctx: &TestContext, shown: &TestContext) -> Self {
        Self {
            shown: Some(shown.clone()),
            ..Self::new(ctx)
        }
    }

    fn before(
        ctx: &TestContext,
        operation: &'static str,
        meanwhile: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        let odd = Self::new(ctx);
        *odd.meanwhile.lock().unwrap() = Some((operation, meanwhile.boxed()));
        odd
    }

    /// How many calls of `operation` were made.
    fn count(&self, operation: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|call| *call == operation).count()
    }
}

#[wafer_block::wafer_async_trait]
impl Context for Odd {
    fn check_resource_access(
        &self,
        resource: &str,
        resource_type: wafer_run::ResourceType,
        access: wafer_block::ResourceAccess,
    ) -> Result<(), WaferError> {
        self.ctx
            .check_resource_access(resource, resource_type, access)
    }

    fn resource_access_admitted(
        &self,
        resource: &str,
        resource_type: wafer_run::ResourceType,
        access: wafer_block::ResourceAccess,
    ) -> bool {
        self.ctx
            .resource_access_admitted(resource, resource_type, access)
    }

    async fn call_block(&self, name: &str, msg: Message, input: InputStream) -> OutputStream {
        let operation = msg.action().to_string();
        self.calls.lock().unwrap().push(operation.clone());
        let now = self
            .meanwhile
            .lock()
            .unwrap()
            .take_if(|(before, _)| *before == operation);
        if let Some((_, meanwhile)) = now {
            meanwhile.await;
        }
        match &self.shown {
            Some(shown) if operation.starts_with("storage.get") => {
                shown.call_block(name, msg, input).await
            }
            _ => self.ctx.call_block(name, msg, input).await,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.ctx.is_cancelled()
    }

    fn registered_blocks(&self) -> &[Arc<wafer_run::BlockInfo>] {
        self.ctx.registered_blocks()
    }

    fn config_get(&self, key: &str) -> Option<&str> {
        self.ctx.config_get(key)
    }

    fn clone_arc(&self) -> Arc<dyn Context> {
        Arc::new(self.clone())
    }
}

struct Site {
    ctx: TestContext,
    shared: SiteShared,
    wafer: Wafer,
}

/// The files of a site, as path and content.
type Files<'a> = &'a [(&'a str, &'a str)];

fn entries(files: Files<'_>) -> Vec<FileEntry> {
    files
        .iter()
        .map(|(path, content)| FileEntry {
            path: (*path).to_string(),
            sha256: sha256_hex(content.as_bytes()),
            size: content.len() as u64,
        })
        .collect()
}

impl Site {
    async fn new() -> Self {
        let ctx = TestContext::with_site().await;
        let wafer = runtime(&ctx, ctx.storage_service()).await;
        Self {
            ctx,
            shared: SiteShared::default(),
            wafer,
        }
    }

    /// Send every file and publish them, as `ctx`.
    async fn publish_as(
        &self,
        ctx: &dyn Context,
        base: i64,
        files: Files<'_>,
    ) -> Result<Result<Version, NotPublished>, WaferError> {
        for (_, content) in files {
            let bytes = content.as_bytes();
            store::put(ctx, &self.shared, &sha256_hex(bytes), bytes).await?;
        }
        versions::publish(ctx, &self.shared, base, entries(files)).await
    }

    async fn publish(&self, base: i64, files: Files<'_>) -> Version {
        self.publish_as(&self.ctx, base, files)
            .await
            .expect("the database and the store work")
            .expect("nothing is in the way")
    }

    /// Publish `files`, which are live as the version `number`: every file is
    /// sent, and there is no new version.
    async fn send_live_again(&self, number: i64, files: Files<'_>) {
        let again = self.publish_as(&self.ctx, number, files).await;
        let again = again.expect("the database and the store work");
        assert!(
            matches!(&again, Err(NotPublished::AlreadyLive(live)) if live.number == number),
            "{again:?}"
        );
    }

    /// Publish `n` versions whose start page says which one it is.
    async fn publish_many(&self, n: i64) {
        for number in 1..=n {
            let page = format!("page {number}");
            let version = self.publish(number - 1, &[("index.html", &page)]).await;
            assert_eq!(version.number, number);
        }
    }

    /// Undo the live version `base`, to bring back the version `to`.
    async fn undo(&self, base: i64, to: i64) -> Result<Version, NotPublished> {
        versions::undo(&self.ctx, &self.shared, base, to)
            .await
            .expect("the database works")
    }

    async fn live(&self) -> i64 {
        let live = versions::live(&self.ctx).await.expect("read it");
        live.map_or(0, |version| version.number)
    }

    async fn kept(&self) -> Vec<i64> {
        let rows = db::list_all(&self.ctx, versions::TABLE, vec![]).await;
        let mut kept: Vec<i64> = rows
            .expect("read the versions")
            .iter()
            .map(|row| row.i64_field("number"))
            .collect();
        kept.sort_unstable();
        kept
    }

    /// Whether the file with `content` is in the store, and whether it has its
    /// mark (1 or 0), `None` without a row.
    async fn stored(&self, content: &str) -> (bool, Option<i64>) {
        let sha256 = sha256_hex(content.as_bytes());
        let in_store = self
            .ctx
            .storage_get(SiteBlock::BLOCK_NAME, FOLDER, &sha256)
            .await
            .is_ok();
        let row = db::get(&self.ctx, store::TABLE, &sha256).await;
        let marked = |row: db::Record| i64::from(!row.str_field("stored_at").is_empty());
        (in_store, row.ok().map(marked))
    }

    /// Send the file with `content`, as `ctx`.
    async fn put_as(&self, ctx: &dyn Context, content: &str) -> Result<(), WaferError> {
        let bytes = content.as_bytes();
        store::put(ctx, &self.shared, &sha256_hex(bytes), bytes).await
    }

    async fn put(&self, content: &str) {
        let put = self.put_as(&self.ctx, content).await;
        put.expect("the database and the store work");
    }

    /// Delete the file with `content` from the store behind the block's back.
    async fn lose(&self, content: &str) {
        let sha256 = sha256_hex(content.as_bytes());
        self.ctx
            .storage_delete(SiteBlock::BLOCK_NAME, FOLDER, &sha256)
            .await
            .expect("take it away");
    }

    /// Put something else in the place of the file with `content`.
    async fn damage(&self, content: &str) {
        let sha256 = sha256_hex(content.as_bytes());
        self.ctx
            .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
            .await
            .expect("damage it");
    }

    /// Put `at` in the column of the file with `content`.
    async fn set_time(&self, content: &str, column: &str, at: DateTime<Utc>) {
        let at = at.to_rfc3339_opts(SecondsFormat::Micros, true);
        let sha256 = sha256_hex(content.as_bytes());
        db::update(
            &self.ctx,
            store::TABLE,
            &sha256,
            json_map(json!({ column: at })),
        )
        .await
        .expect("set the time");
    }

    async fn clean_up_after(&self, hours: i64) -> Result<(), WaferError> {
        let later = Utc::now() + Duration::hours(hours);
        store::clean_up(&self.ctx, &self.shared, later).await
    }

    async fn ask(&self, path: &str) -> HttpResponseParts {
        ask(&self.wafer, "GET", path, &[]).await
    }

    async fn page(&self, path: &str) -> (u16, String) {
        let answer = self.ask(path).await;
        (answer.status, text(&answer))
    }
}

async fn ask(
    wafer: &Wafer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> HttpResponseParts {
    let headers = [("Host", HOST)].iter().chain(headers).copied();
    let msg = build_http_message(method, path, "", "127.0.0.1", headers);
    collect_http_response(wafer.run("site-main", msg, InputStream::empty()).await).await
}

fn text(answer: &HttpResponseParts) -> String {
    String::from_utf8_lossy(&answer.body).into_owned()
}

fn headers<'a>(answer: &'a HttpResponseParts, name: &str) -> Vec<&'a str> {
    answer
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn says(answer: &HttpResponseParts, status: u16, sentence: &str) {
    assert_eq!(answer.status, status, "{}", text(answer));
    assert!(text(answer).contains(sentence), "{}", text(answer));
    assert_eq!(headers(answer, "Cache-Control"), ["no-store"]);
}

const FIRST: Files<'_> = &[("index.html", "first page"), ("style.css", "first style")];
const SECOND: Files<'_> = &[("index.html", "second page"), ("style.css", "second style")];

// ---------------------------------------------------------------------------
// Publishing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_published_site_is_served_and_a_change_replaces_all_of_it_at_once() {
    let site = Site::new().await;
    says(&site.ask("/").await, 404, NO_PAGES);

    let first = site.publish(0, &[FIRST[1], FIRST[0]]).await;
    assert_eq!((first.number, first.back_to), (1, 0));
    assert_eq!(site.page("/").await, (200, "first page".into()));
    assert_eq!(site.page("/style.css").await, (200, "first style".into()));
    let page = site.ask("/").await;
    assert_eq!(headers(&page, "Content-Type"), ["text/html; charset=utf-8"]);

    // Its files are in path order, however they came.
    let paths = |version: &Version| -> Vec<String> {
        version.files.iter().map(|file| file.path.clone()).collect()
    };
    assert_eq!(paths(&first), ["index.html", "style.css"]);

    // All of the next one is sent, and the site is still the first.
    for (_, content) in SECOND {
        let sha256 = sha256_hex(content.as_bytes());
        store::put(&site.ctx, &site.shared, &sha256, content.as_bytes())
            .await
            .expect("store a file");
        assert_eq!(site.page("/").await, (200, "first page".into()));
        assert_eq!(site.page("/style.css").await, (200, "first style".into()));
    }
    let second = site.publish(1, SECOND).await;
    assert_eq!((second.number, second.back_to), (2, 1));
    assert_eq!(site.page("/").await, (200, "second page".into()));
    assert_eq!(site.page("/style.css").await, (200, "second style".into()));
}

#[tokio::test]
async fn an_outdated_start_is_refused_and_changes_nothing() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let second = site.publish(1, SECOND).await;
    for base in [0, 1, 3] {
        let late = site
            .publish_as(&site.ctx, base, &[("index.html", "late page")])
            .await
            .expect("the database works");
        let live = Some(second.clone());
        assert_eq!(late, Err(NotPublished::Outdated { live }), "from {base}");
    }
    assert_eq!(site.page("/").await, (200, "second page".into()));
    assert_eq!(site.kept().await, [1, 2]);
}

#[tokio::test]
async fn a_start_older_than_every_kept_version_is_refused() {
    let site = Site::new().await;
    site.publish_many(25).await;
    assert_eq!(site.kept().await, (5..=25).collect::<Vec<_>>());
    let late = site
        .publish_as(&site.ctx, 3, FIRST)
        .await
        .expect("the database works");
    assert!(
        matches!(&late, Err(NotPublished::Outdated { live: Some(live) }) if live.number == 25),
        "{late:?}"
    );
    assert_eq!(site.page("/").await, (200, "page 25".into()));
}

#[tokio::test]
async fn the_rules_of_a_site_of_pages_hold() {
    let mut site = Site::new().await;
    let refused = |answer| match answer {
        Ok(Err(NotPublished::Refused(why))) => why.join(" "),
        other => panic!("not refused: {other:?}"),
    };
    let script = &[("index.html", "page"), ("run.js", "script")];
    let why = refused(site.publish_as(&site.ctx, 0, script).await);
    assert!(why.contains("run.js"), "{why}");

    // A size that is not the stored one would get around the limits.
    store::put(
        &site.ctx,
        &site.shared,
        &sha256_hex(b"first page"),
        b"first page",
    )
    .await
    .expect("store a file");
    let mut lies = entries(&FIRST[..1]);
    lies[0].size = 1;
    let why = refused(versions::publish(&site.ctx, &site.shared, 0, lies).await);
    assert!(why.contains("index.html has 10 bytes"), "{why}");

    site.ctx.set_config(config::MAX_FILES_KEY, "1");
    let why = refused(site.publish_as(&site.ctx, 0, FIRST).await);
    assert!(why.contains("at most 1 files"), "{why}");
    assert_eq!(site.live().await, 0);

    // What is online stays when a limit is lowered under it.
    site.ctx.set_config(config::MAX_FILES_KEY, "2");
    let large = "x".repeat(2048);
    site.publish(0, &[("index.html", &large)]).await;
    site.ctx.set_config(config::MAX_FILE_KB_KEY, "1");
    assert_eq!(site.page("/").await, (200, large));
}

#[tokio::test]
async fn a_version_with_a_file_that_was_never_stored_is_not_published() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let mut files = entries(FIRST);
    files.extend(entries(&[
        ("new.html", "never sent"),
        ("copy.html", "never sent"),
    ]));
    let answer = versions::publish(&site.ctx, &site.shared, 1, files)
        .await
        .expect("the database works");
    let missing = vec![sha256_hex(b"never sent")];
    assert_eq!(answer, Err(NotPublished::Missing(missing)));
    assert_eq!(site.live().await, 1);
}

#[tokio::test]
async fn a_file_is_stored_under_its_own_fingerprint_only() {
    let mut site = Site::new().await;
    let sha256 = sha256_hex(b"one thing");
    let refused = store::put(&site.ctx, &site.shared, &sha256, b"another").await;
    assert_eq!(
        refused.expect_err("refused").code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(site.stored("one thing").await, (false, None));

    let large = vec![0; 512 * 1024 + 1];
    let refused = store::put(&site.ctx, &site.shared, &sha256_hex(&large), &large).await;
    assert_eq!(
        refused.expect_err("refused").code,
        ErrorCode::InvalidArgument
    );

    // A file may be larger than the site, by its own setting.
    site.ctx.set_config(config::MAX_FILE_KB_KEY, "2048");
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let large = vec![0; 1024 * 1024 + 1];
    let refused = store::put(&site.ctx, &site.shared, &sha256_hex(&large), &large).await;
    assert_eq!(
        refused.expect_err("refused").code,
        ErrorCode::InvalidArgument
    );
    site.put(&"x".repeat(1024 * 1024)).await;
}

// ---------------------------------------------------------------------------
// Undo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn undo_goes_back_one_more_step_each_time() {
    let site = Site::new().await;
    assert_eq!(site.undo(0, 0).await, Err(NotPublished::NothingToUndo));
    site.publish_many(3).await;

    let fourth = site.undo(3, 2).await.expect("back to 2");
    assert_eq!((fourth.number, fourth.back_to), (4, 1));
    assert_eq!(site.page("/").await, (200, "page 2".into()));
    // The same press again, on a page that does not know of the first.
    assert!(matches!(
        site.undo(3, 2).await,
        Err(NotPublished::Outdated { .. })
    ));

    let fifth = site.undo(4, 1).await.expect("back to 1");
    assert_eq!((fifth.number, fifth.back_to), (5, 0));
    assert_eq!(site.page("/").await, (200, "page 1".into()));
    assert_eq!(site.undo(5, 1).await, Err(NotPublished::NothingToUndo));
    assert_eq!(site.page("/").await, (200, "page 1".into()));
}

#[tokio::test]
async fn undo_to_a_version_with_a_damaged_file_changes_nothing() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let second = site.publish(1, SECOND).await;
    let sha256 = sha256_hex(b"first page");
    site.ctx
        .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
        .await
        .expect("damage it");
    // Whoever reads it finds that out.
    let read = store::get(&site.ctx, &sha256).await;
    assert_eq!(read.expect_err("damaged").code, ErrorCode::DataLoss);

    assert_eq!(site.undo(2, 1).await, Err(NotPublished::Damaged));
    let live = versions::live(&site.ctx).await.expect("read it");
    assert_eq!(live, Some(second));
    assert_eq!(site.kept().await, [1, 2]);
    assert_eq!(site.page("/").await, (200, "second page".into()));
    assert_eq!(site.page("/style.css").await, (200, "second style".into()));
}

/// As often as versions are kept, although each time makes a new version.
#[tokio::test]
async fn twenty_changes_can_be_undone_one_after_another() {
    let site = Site::new().await;
    site.publish_many(30).await;
    for step in 1..=20 {
        let undone = site.undo(29 + step, 30 - step).await;
        undone.expect("there is one to undo");
        let page = format!("page {}", 30 - step);
        assert_eq!(site.page("/").await, (200, page));
        // The live one and those that can still be brought back.
        let left: Vec<i64> = (10..30 - step).chain([30 + step]).collect();
        assert_eq!(site.kept().await, left, "{step}");
    }
    assert_eq!(site.undo(50, 9).await, Err(NotPublished::NothingToUndo));
    assert_eq!(site.page("/").await, (200, "page 10".into()));
}

/// What was undone does not come back, and what is published after it can be
/// undone to where it started.
#[tokio::test]
async fn a_change_after_an_undo_goes_back_to_what_was_online() {
    let site = Site::new().await;
    site.publish_many(3).await;
    site.undo(3, 2).await.expect("back to 2");
    site.publish(4, FIRST).await;
    for (base, to, page) in [(5, 4, "page 2"), (6, 1, "page 1")] {
        site.undo(base, to).await.expect("there is one to undo");
        assert_eq!(site.page("/").await, (200, page.into()));
    }
    assert_eq!(site.undo(7, 1).await, Err(NotPublished::NothingToUndo));
}

// ---------------------------------------------------------------------------
// What stops halfway
// ---------------------------------------------------------------------------

/// Each write of an upload and a publication fails once, in their order. Until
/// the row of the version is there the old site is online, all of it, and then
/// the new one is.
#[tokio::test]
async fn a_crash_at_any_write_leaves_the_old_site_live() {
    let outage = || WaferError::new(ErrorCode::Internal, "stopped here");
    let at = |ctx: &TestContext, op, table| {
        FailingDbOpContext::failing_with(ctx.clone(), vec![(op, table)], outage()).once()
    };
    let new_files = [store::TABLE, versions::TABLE];
    for stop in 0..9 {
        let site = Site::new().await;
        site.publish(0, FIRST).await;
        let ctx = &site.ctx;
        let [files, all] = new_files;
        let (failing, is_live): (Arc<dyn Context>, bool) = match stop {
            0 => (Arc::new(at(ctx, "database.upsert", files)), false),
            1 => (
                Arc::new(at(ctx, "database.upsert", files).after_passing(1)),
                false,
            ),
            2 => {
                let storage = FailingServiceOpContext::failing_with(
                    ctx.clone(),
                    "wafer-run/storage",
                    vec!["storage.put", "storage.put_streaming"],
                    outage(),
                );
                (Arc::new(storage), false)
            }
            3 => (Arc::new(at(ctx, "database.update", files)), false),
            4 => (
                Arc::new(at(ctx, "database.update", files).although_applied()),
                false,
            ),
            5 => (Arc::new(at(ctx, "database.update_where", files)), false),
            6 => (Arc::new(at(ctx, "database.upsert", all)), false),
            // The row is there, and its publisher is told that it is not.
            7 => (
                Arc::new(at(ctx, "database.upsert", all).although_applied()),
                true,
            ),
            // Past the publication: only the clean-up stops.
            _ => (Arc::new(at(ctx, "database.delete_where", all)), true),
        };
        let answer = site.publish_as(&*failing, 1, SECOND).await;
        assert_eq!(answer.is_err(), stop != 8, "{stop}: {answer:?}");
        let (page, style) = if is_live {
            ("second page", "second style")
        } else {
            ("first page", "first style")
        };
        assert_eq!(site.page("/").await, (200, page.into()), "{stop}");
        assert_eq!(site.page("/style.css").await, (200, style.into()), "{stop}");

        for (_, content) in SECOND {
            // Otherwise the next publication would go online without it.
            let (in_store, mark) = site.stored(content).await;
            assert!(
                in_store || mark != Some(1),
                "{stop}: {content} is not there"
            );
            // Otherwise no clean-up would ever find it.
            assert!(!in_store || mark.is_some(), "{stop}: {content} has no row");
        }

        let live = site.live().await;
        let again = site.publish_as(&site.ctx, live, SECOND).await;
        let again = match again.expect("the database and the store work") {
            Err(NotPublished::AlreadyLive(version)) if is_live => version,
            again => again.expect("nothing is in the way"),
        };
        assert_eq!(again.number, 2, "{stop}");
        assert_eq!(site.page("/").await, (200, "second page".into()), "{stop}");
        assert_eq!(site.page("/style.css").await, (200, "second style".into()));
    }
}

/// A clean-up that stops at any of its writes harms nothing, and the next one
/// finishes it.
#[tokio::test]
async fn a_clean_up_that_stops_is_finished_by_the_next() {
    let later = Utc::now() + Duration::hours(25);
    for stop in [
        "database.update_where_count",
        "storage.delete",
        "database.delete_where_count",
    ] {
        let site = Site::new().await;
        site.publish(0, FIRST).await;
        let sha256 = sha256_hex(b"abandoned");
        store::put(&site.ctx, &site.shared, &sha256, b"abandoned")
            .await
            .expect("store a file");

        let outage = WaferError::new(ErrorCode::Internal, "stopped here");
        let failing: Arc<dyn Context> = if stop == "storage.delete" {
            let ctx = site.ctx.clone();
            let block = "wafer-run/storage";
            Arc::new(FailingServiceOpContext::failing_with(
                ctx,
                block,
                vec![stop],
                outage,
            ))
        } else {
            let failing = vec![(stop, store::TABLE)];
            Arc::new(FailingDbOpContext::failing_with(
                site.ctx.clone(),
                failing,
                outage,
            ))
        };
        let stopped = store::clean_up(&*failing, &site.shared, later).await;
        assert!(stopped.is_err(), "{stop}");
        assert_eq!(site.page("/").await, (200, "first page".into()), "{stop}");
        // Whenever the content is gone, the row does not say that it is there.
        let (in_store, mark) = site.stored("abandoned").await;
        assert!(in_store || mark == Some(0), "{stop}: {mark:?}");

        store::clean_up(&site.ctx, &site.shared, later)
            .await
            .expect("nothing is in the way");
        assert_eq!(site.stored("abandoned").await, (false, None), "{stop}");
        assert_eq!(site.page("/").await, (200, "first page".into()), "{stop}");
    }
}

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

#[tokio::test]
async fn twenty_one_versions_are_kept_and_the_files_only_older_ones_name_go() {
    let site = Site::new().await;
    for number in 1..=25 {
        let page = format!("page {number}");
        site.publish(
            number - 1,
            &[("index.html", &page), ("style.css", "in every version")],
        )
        .await;
    }
    assert_eq!(site.kept().await, (5..=25).collect::<Vec<_>>());
    // Every one of them was wanted today.
    assert_eq!(site.stored("page 1").await, (true, Some(1)));

    let later = Utc::now() + Duration::hours(25);
    store::clean_up(&site.ctx, &site.shared, later)
        .await
        .expect("clean up");
    for number in 1..=25 {
        let expected = if number < 5 {
            (false, None)
        } else {
            (true, Some(1))
        };
        let page = format!("page {number}");
        assert_eq!(site.stored(&page).await, expected, "{page}");
    }
    assert_eq!(site.stored("in every version").await, (true, Some(1)));
    assert_eq!(site.page("/").await, (200, "page 25".into()));
}

#[tokio::test]
async fn a_file_wanted_within_a_day_stays() {
    let site = Site::new().await;
    let sha256 = sha256_hex(b"on its way");
    store::put(&site.ctx, &site.shared, &sha256, b"on its way")
        .await
        .expect("store a file");
    for (hours, expected) in [(23, (true, Some(1))), (25, (false, None))] {
        let later = Utc::now() + Duration::hours(hours);
        store::clean_up(&site.ctx, &site.shared, later)
            .await
            .expect("clean up");
        assert_eq!(site.stored("on its way").await, expected, "{hours} hours");
    }
}

/// A publication that asks for what is missing takes a while. What it has is
/// wanted from then on, however long ago it was sent.
#[tokio::test]
async fn a_publication_under_way_keeps_the_files_it_found() {
    let site = Site::new().await;
    let sha256 = sha256_hex(b"first page");
    store::put(&site.ctx, &site.shared, &sha256, b"first page")
        .await
        .expect("store a file");
    let long_ago = json_map(json!({ "wanted_at": "2020-01-01T00:00:00.000000Z" }));
    db::update(&site.ctx, store::TABLE, &sha256, long_ago)
        .await
        .expect("make it old");
    let answer = versions::publish(&site.ctx, &site.shared, 0, entries(FIRST)).await;
    let missing = vec![sha256_hex(b"first style")];
    assert_eq!(answer, Ok(Err(NotPublished::Missing(missing))));
    store::clean_up(&site.ctx, &site.shared, Utc::now())
        .await
        .expect("clean up");
    assert_eq!(site.stored("first page").await, (true, Some(1)));
}

/// Leave half a list of files in a version's row.
async fn damage_version(site: &Site, number: i64) {
    let rows = db::list_all(&site.ctx, versions::TABLE, vec![]).await;
    for row in rows.expect("read the versions") {
        if row.i64_field("number") == number {
            let damaged = json_map(json!({ "files": "[{\"path\":" }));
            db::update(&site.ctx, versions::TABLE, &row.id, damaged)
                .await
                .expect("damage it");
        }
    }
}

/// What a version that cannot be read names is not known, so nothing is
/// deleted.
#[tokio::test]
async fn nothing_is_cleaned_up_beside_a_version_that_cannot_be_read() {
    let site = Site::new().await;
    site.publish_many(2).await;
    damage_version(&site, 1).await;
    let later = Utc::now() + Duration::hours(25);
    let stopped = store::clean_up(&site.ctx, &site.shared, later).await;
    assert_eq!(stopped.expect_err("it stops").code, ErrorCode::DataLoss);
    assert_eq!(site.stored("page 1").await, (true, Some(1)));
    assert_eq!(site.stored("page 2").await, (true, Some(1)));
}

/// Uploads that nobody finished have room for one site together. The oldest
/// make way for a new one, and no version loses a file.
#[tokio::test]
async fn unfinished_uploads_make_way_for_a_new_one() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let part = |name: char| name.to_string().repeat(400 * 1024);
    let live = part('a');
    site.publish(0, &[("index.html", &live)]).await;
    for name in ['b', 'c', 'd'] {
        site.put(&part(name)).await;
    }
    assert_eq!(site.stored(&live).await, (true, Some(1)));
    assert_eq!(site.stored(&part('b')).await, (false, None));
    assert_eq!(site.stored(&part('c')).await, (true, Some(1)));
    assert_eq!(site.stored(&part('d')).await, (true, Some(1)));
}

/// The start of the program cleans up, and starts when that fails.
#[tokio::test]
async fn the_start_cleans_up_what_is_left_over() {
    let site = Site::new().await;
    site.publish_many(25).await;
    let sha256 = sha256_hex(b"abandoned");
    store::put(&site.ctx, &site.shared, &sha256, b"abandoned")
        .await
        .expect("store a file");
    let long_ago = json_map(json!({ "wanted_at": "2020-01-01T00:00:00.000000Z" }));
    db::update(&site.ctx, store::TABLE, &sha256, long_ago)
        .await
        .expect("make it old");

    let init = || wafer_run::LifecycleEvent {
        event_type: wafer_run::LifecycleType::Init,
        data: Vec::new(),
    };
    let outage = WaferError::new(ErrorCode::Internal, "stopped here");
    let failing = FailingServiceOpContext::failing_with(
        site.ctx.clone(),
        "wafer-run/storage",
        vec!["storage.delete"],
        outage,
    );
    let start = SiteBlock::new().lifecycle(&failing, init()).await;
    assert_eq!(start, Ok(()));
    assert_eq!(site.stored("abandoned").await, (true, Some(0)));
    let start = SiteBlock::new().lifecycle(&site.ctx, init()).await;
    assert_eq!(start, Ok(()));
    assert_eq!(site.stored("abandoned").await, (false, None));
}

// ---------------------------------------------------------------------------
// A store that lost something
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_damaged_file_is_an_error_and_publishing_again_repairs_it() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let sha256 = sha256_hex(b"first page");
    site.ctx
        .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
        .await
        .expect("damage it");

    says(&site.ask("/").await, 503, "cannot be shown right now");
    assert_eq!(site.stored("first page").await, (true, Some(0)));
    let answer = versions::publish(&site.ctx, &site.shared, 1, entries(FIRST)).await;
    assert_eq!(answer, Ok(Err(NotPublished::Missing(vec![sha256]))));

    site.send_live_again(1, FIRST).await;
    assert_eq!(site.page("/").await, (200, "first page".into()));
}

#[tokio::test]
async fn a_file_just_written_that_is_not_found_yet_stays_marked() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let sha256 = sha256_hex(b"first page");
    let block = SiteBlock::BLOCK_NAME;
    site.ctx
        .storage_delete(block, FOLDER, &sha256)
        .await
        .expect("take it away");
    says(&site.ask("/").await, 503, "cannot be shown right now");
    assert_eq!(site.stored("first page").await, (false, Some(1)));

    site.ctx
        .storage_put(block, FOLDER, &sha256, b"first page", "x/y")
        .await
        .expect("bring it back");
    assert_eq!(site.page("/").await, (200, "first page".into()));
}

// ---------------------------------------------------------------------------
// Addresses and answers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_address_that_is_not_there_is_404() {
    let site = Site::new().await;
    let without_store = runtime(&site.ctx, Arc::new(NoStorage)).await;
    let addresses = [
        "/nothing",
        "/nothing.png",
        "/robots.txt",
        "/llms.txt",
        "/.env",
    ];
    for address in ["/", "/index.html"].iter().chain(&addresses) {
        says(&site.ask(address).await, 404, NO_PAGES);
        says(
            &ask(&without_store, "GET", address, &[]).await,
            404,
            NO_PAGES,
        );
    }

    site.publish(0, FIRST).await;
    for address in addresses {
        says(&site.ask(address).await, 404, NO_PAGE);
        says(
            &ask(&without_store, "GET", address, &[]).await,
            404,
            NO_PAGE,
        );
        says(&ask(&site.wafer, "POST", address, &[]).await, 404, NO_PAGE);
    }
    // A page that is there cannot be shown then, and that is no 404.
    let page = ask(&without_store, "GET", "/", &[]).await;
    says(&page, 503, "cannot be shown right now");
    let refused = ask(&site.wafer, "POST", "/", &[]).await;
    assert_eq!(refused.status, 405);
    assert_eq!(headers(&refused, "Allow"), ["GET, HEAD"]);
    assert_eq!(ask(&site.wafer, "HEAD", "/", &[]).await.status, 200);

    let files = &[
        ("index.html", "first page"),
        ("404.html", "<p>We moved</p>"),
        ("robots.txt", "User-agent: *"),
        ("llms.txt", "A bakery"),
    ];
    site.publish(1, files).await;
    says(&site.ask("/nothing").await, 404, "<p>We moved</p>");
    says(
        &ask(&without_store, "GET", "/nothing", &[]).await,
        404,
        NO_PAGE,
    );
    assert_eq!(
        site.page("/robots.txt").await,
        (200, "User-agent: *".into())
    );
    assert_eq!(site.page("/llms.txt").await, (200, "A bakery".into()));
}

/// `live_page_names.json` says which files an address can mean. The first that
/// the site has is the answer, and an address that means none is 404.
#[tokio::test]
async fn the_addresses_of_the_table_answer_with_their_files() {
    #[derive(serde::Deserialize)]
    struct Row {
        path: String,
        names: Option<Vec<String>>,
    }
    let rows: Vec<Row> =
        serde_json::from_str(include_str!("live_page_names.json")).expect("a list of rows");
    // A file without an ending is in no site of pages.
    let names: BTreeSet<&str> = rows
        .iter()
        .flat_map(|row| row.names.iter().flatten())
        .map(String::as_str)
        .filter(|name| impresspress_core::pages_site::admits(name).is_ok())
        .collect();
    let site = Site::new().await;

    // With all of them, then without those that stood in front.
    let mut left = names;
    for base in 0..2 {
        let files: Vec<(&str, &str)> = left.iter().map(|name| (*name, *name)).collect();
        site.publish(base, &files).await;
        let mut first = BTreeSet::new();
        for row in &rows {
            let mut names = row.names.iter().flatten().map(String::as_str);
            let expected = names.find(|name| left.contains(name));
            // As the block gets it: a server writes an address in its one
            // spelling first.
            let mut msg = Message::new("http.request");
            msg.set_meta("req.action", "retrieve");
            msg.set_meta("req.resource", &row.path);
            let answer = SiteBlock::new()
                .handle(&site.ctx, msg, InputStream::empty())
                .await;
            let answer = collect_http_response(answer).await;
            match expected {
                Some(name) => {
                    assert_eq!((answer.status, text(&answer)), (200, name.into()));
                    first.insert(name);
                }
                None => assert_eq!(answer.status, 404, "{}", row.path),
            }
        }
        left.retain(|name| !first.contains(name));
    }
}

#[tokio::test]
async fn every_answer_has_the_policy_of_a_site_of_pages() {
    let site = Site::new().await;
    let policy = content_security_policy(HOST, &[], &[]);
    let holds = |answer: &HttpResponseParts, what: &str| {
        // Beside the one every answer of the program has. A browser holds a
        // page to both.
        let policies = headers(answer, "Content-Security-Policy").join(", ");
        let ours = policies.split(", ").any(|one| one == policy);
        assert!(ours, "{what}: {policies}");
        let nosniff = headers(answer, "X-Content-Type-Options");
        assert_eq!(nosniff, ["nosniff"], "{what}");
    };
    holds(&site.ask("/").await, "no version");
    let files = &[
        ("index.html", "page"),
        ("cake.png", "cake"),
        ("a.svg", "<svg/>"),
    ];
    site.publish(0, files).await;
    for address in ["/", "/cake.png", "/a.svg", "/nothing"] {
        holds(&site.ask(address).await, address);
    }
    holds(&ask(&site.wafer, "POST", "/", &[]).await, "405");
    let etag = format!("\"{}\"", sha256_hex(b"page"));
    let kept = ask(&site.wafer, "GET", "/", &[("If-None-Match", &etag)]).await;
    holds(&kept, "304");
    let without_store = runtime(&site.ctx, Arc::new(NoStorage)).await;
    holds(&ask(&without_store, "GET", "/", &[]).await, "503");
}

#[tokio::test]
async fn a_browser_that_has_the_file_gets_304() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let page = site.ask("/").await;
    let etag = format!("\"{}\"", sha256_hex(b"first page"));
    assert_eq!(headers(&page, "ETag"), [etag.as_str()]);
    assert_eq!(headers(&page, "Cache-Control"), ["no-cache"]);

    let has_it = [("If-None-Match", etag.as_str())];
    let answer = ask(&site.wafer, "GET", "/", &has_it).await;
    assert_eq!((answer.status, answer.body.len()), (304, 0));
    site.publish(1, SECOND).await;
    let answer = ask(&site.wafer, "GET", "/", &has_it).await;
    assert_eq!((answer.status, text(&answer)), (200, "second page".into()));
}

// ---------------------------------------------------------------------------
// The mark of a file
// ---------------------------------------------------------------------------

/// A deleted file that the store still shows is written when it is sent again.
#[tokio::test]
async fn a_file_is_written_although_a_late_store_still_shows_it() {
    let site = Site::new().await;
    let before = Site::new().await;
    before.put("first page").await;
    let late = Odd::showing(&site.ctx, &before.ctx);
    site.publish_as(&late, 0, FIRST)
        .await
        .expect("the database works")
        .expect("nothing is in the way");
    assert_eq!(site.page("/").await, (200, "first page".into()));
}

/// A store that does not show yet what it was given is no reason to ask for it
/// again. Once it had its time, the file is gone, and publishing the same
/// pages brings it back.
#[tokio::test]
async fn a_file_that_is_gone_comes_back_by_publishing_again() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    site.lose("first page").await;
    for (minutes, mark) in [(9, 1), (11, 0)] {
        let written = Utc::now() - Duration::minutes(minutes);
        site.set_time("first page", "stored_at", written).await;
        says(&site.ask("/").await, 503, "cannot be shown right now");
        assert_eq!(site.stored("first page").await, (false, Some(mark)));
    }
    let again = versions::publish(&site.ctx, &site.shared, 1, entries(FIRST)).await;
    let missing = vec![sha256_hex(b"first page")];
    assert_eq!(again, Ok(Err(NotPublished::Missing(missing))));
    site.send_live_again(1, FIRST).await;
    assert_eq!(site.page("/").await, (200, "first page".into()));
}

/// Wherever sending a stored file again stops, the file is still stored.
#[tokio::test]
async fn sending_a_stored_file_again_never_takes_its_mark() {
    for stop in ["storage.put", "database.update"] {
        let site = Site::new().await;
        site.publish(0, FIRST).await;
        site.publish(1, SECOND).await;
        let outage = WaferError::new(ErrorCode::Internal, "stopped here");
        let ctx = site.ctx.clone();
        let failing: Arc<dyn Context> = if stop == "storage.put" {
            let block = "wafer-run/storage";
            Arc::new(FailingServiceOpContext::failing_with(
                ctx,
                block,
                vec![stop],
                outage,
            ))
        } else {
            let failing = vec![(stop, store::TABLE)];
            Arc::new(FailingDbOpContext::failing_with(ctx, failing, outage))
        };
        let stopped = site.put_as(&*failing, "first page").await;
        assert!(stopped.is_err(), "{stop}");
        assert_eq!(site.stored("first page").await, (true, Some(1)), "{stop}");
        site.undo(2, 1).await.expect("nothing is missing");
        assert_eq!(site.page("/").await, (200, "first page".into()));
    }
}

/// A visitor reads the damaged file while its owner sends it again: what the
/// visitor found is not true any more.
#[tokio::test]
async fn a_read_does_not_take_the_mark_of_a_file_written_since() {
    let site = Site::new().await;
    site.publish(0, FIRST).await;
    let sha256 = sha256_hex(b"first page");
    let damage = || async {
        site.ctx
            .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
            .await
            .expect("damage it");
    };
    // Before the row is read, and between that and the write.
    for operation in ["database.get", "database.update_where_count"] {
        damage().await;
        let ctx = site.ctx.clone();
        let send = async move {
            let shared = SiteShared::default();
            store::put(&ctx, &shared, &sha256_hex(b"first page"), b"first page")
                .await
                .expect("send it again");
        };
        let odd = Odd::before(&site.ctx, operation, send);
        let read = store::get(&odd, &sha256).await;
        assert_eq!(read.expect_err("damaged").code, ErrorCode::DataLoss);
        assert_eq!(
            site.stored("first page").await,
            (true, Some(1)),
            "{operation}"
        );
    }

    // The first read takes the mark, and no later one writes.
    damage().await;
    let odd = Odd::new(&site.ctx);
    for _ in 0..3 {
        store::get(&odd, &sha256).await.expect_err("damaged");
    }
    assert_eq!(site.stored("first page").await, (true, Some(0)));
    assert_eq!(odd.count("database.update_where_count"), 1);
}

/// Another process publishes a file while this one is about to delete it.
#[tokio::test]
async fn a_file_that_somebody_publishes_meanwhile_is_not_deleted() {
    for uploading in [false, true] {
        let mut site = Site::new().await;
        site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
        let page = "x".repeat(400 * 1024);
        site.put(&page).await;
        let long_ago = Utc::now() - Duration::hours(25);
        site.set_time(&page, "wanted_at", long_ago).await;

        let (ctx, files) = (site.ctx.clone(), entries(&[("index.html", &page)]));
        let publish = async move {
            let published = versions::publish(&ctx, &SiteShared::default(), 0, files).await;
            published
                .expect("the database works")
                .expect("nothing is in the way");
        };
        let odd = Odd::before(&site.ctx, "database.update_where_count", publish);
        if uploading {
            let (c, d) = ("c".repeat(400 * 1024), "d".repeat(400 * 1024));
            site.put(&c).await;
            site.put_as(&odd, &d).await.expect("store a file");
        } else {
            store::clean_up(&odd, &site.shared, Utc::now())
                .await
                .expect("clean up");
        }
        assert_eq!(site.live().await, 1);
        assert_eq!(site.page("/").await, (200, page), "{uploading}");
    }
}

/// Another process sends a file while this one deletes it. The content may be
/// gone, so it is asked for once more.
#[tokio::test]
async fn a_file_that_somebody_sends_while_it_is_deleted_is_asked_for_again() {
    let site = Site::new().await;
    site.put("first page").await;
    let ctx = site.ctx.clone();
    let send = async move {
        let shared = SiteShared::default();
        store::put(&ctx, &shared, &sha256_hex(b"first page"), b"first page")
            .await
            .expect("send it");
    };
    let odd = Odd::before(&site.ctx, "storage.delete", send);
    let later = Utc::now() + Duration::hours(25);
    store::clean_up(&odd, &site.shared, later)
        .await
        .expect("clean up");
    assert_eq!(site.stored("first page").await, (false, Some(0)));
}

#[tokio::test]
async fn a_file_that_cannot_be_deleted_stops_nobody() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    site.ctx.set_config(config::MAX_FILE_KB_KEY, "1024");
    let part = |name: &str| name.repeat(400 * 1024);
    for (name, hours) in [("a", 27), ("b", 26)] {
        site.put(&part(name)).await;
        let earlier = Utc::now() - Duration::hours(hours);
        site.set_time(&part(name), "wanted_at", earlier).await;
    }
    site.put("small").await;
    let stuck = sha256_hex(part("a").as_bytes());
    let refuse = || {
        let block = SiteBlock::BLOCK_NAME;
        site.ctx
            .fail_next_storage_delete_of(block, FOLDER, &stuck, "it stays");
    };
    refuse();
    site.put(&part("cc")).await;
    assert_eq!(site.stored(&part("a")).await, (true, Some(0)));
    assert_eq!(site.stored(&part("b")).await, (false, None));
    assert_eq!(site.stored(&part("cc")).await, (true, Some(1)));

    refuse();
    let stopped = site.clean_up_after(25).await;
    assert!(stopped.is_err());
    assert_eq!(site.stored(&part("a")).await, (true, Some(0)));
    assert_eq!(site.stored(&part("cc")).await, (false, None));
    assert_eq!(site.stored("small").await, (false, None));
    site.clean_up_after(25).await.expect("it goes now");
    assert_eq!(site.stored(&part("a")).await, (false, None));
}

/// What an earlier version names is not known when it cannot be read. Then
/// nothing is deleted, and the owner can still publish.
#[tokio::test]
async fn an_earlier_version_that_cannot_be_read_stops_no_publication() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let part = |name: &str| name.repeat(400 * 1024);
    site.publish(0, &[("index.html", &part("a"))]).await;
    site.publish(1, &[("index.html", &part("b"))]).await;
    damage_version(&site, 1).await;
    site.publish(2, &[("index.html", &part("c"))]).await;
    assert_eq!(site.page("/").await, (200, part("c")));
    for name in ["a", "b", "c"] {
        assert_eq!(site.stored(&part(name)).await, (true, Some(1)), "{name}");
    }
}

/// A page of a megabyte, another one for each `n`.
fn megabyte(n: i64) -> String {
    format!("{n:04}{}", "x".repeat(1024 * 1024 - 4))
}

/// Until a version that cannot be read is out of reach of *Undo*, every
/// publication leaves the files of the version it drops. There is room for
/// them, and then they go.
#[tokio::test]
async fn a_site_outlives_a_version_that_cannot_be_read() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    site.ctx.set_config(config::MAX_FILE_KB_KEY, "1024");
    for number in 1..=41 {
        let page = megabyte(number);
        site.publish(number - 1, &[("index.html", &page)]).await;
        if number == 21 {
            damage_version(&site, 20).await;
        }
    }
    assert_eq!(site.kept().await, Vec::from_iter(21..=41));
    site.clean_up_after(25).await.expect("all can be read");
    assert_eq!(site.stored(&megabyte(20)).await, (false, None));
    assert_eq!(site.stored(&megabyte(21)).await, (true, Some(1)));
}

/// What such a version names is not known, how much it had is.
#[tokio::test]
async fn uploads_beside_a_version_that_cannot_be_read_have_an_end() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    site.ctx.set_config(config::MAX_FILE_KB_KEY, "1024");
    site.publish(0, &[("index.html", &megabyte(0))]).await;
    site.publish(1, FIRST).await;
    damage_version(&site, 1).await;
    for n in 1..=22 {
        site.put(&megabyte(n)).await;
    }
    let refused = site.put_as(&site.ctx, &megabyte(23)).await;
    let refused = refused.expect_err("there is no room");
    assert_eq!(refused.code, ErrorCode::ResourceExhausted);
    assert!(refused
        .message
        .contains("an earlier version cannot be read"));
    assert_eq!(site.stored(&megabyte(23)).await, (false, None));
    // A file that a version is known to name takes no more room.
    site.put("first page").await;
}

/// Files that cannot be deleted are no reason to refuse an upload until the
/// unnamed ones have twice the size of a site.
#[tokio::test]
async fn uploads_that_cannot_be_deleted_have_an_end() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let outage = WaferError::new(ErrorCode::Internal, "it stays");
    let block = "wafer-run/storage";
    let failing = vec!["storage.delete"];
    let stuck = FailingServiceOpContext::failing_with(site.ctx.clone(), block, failing, outage);
    let part = |name: &str| name.repeat(400 * 1024);
    for name in ["a", "b", "c", "d", "e"] {
        site.put_as(&stuck, &part(name)).await.expect(name);
    }
    let refused = site.put_as(&stuck, &part("f")).await;
    let refused = refused.expect_err("there is no room");
    assert_eq!(refused.code, ErrorCode::ResourceExhausted);
    assert!(refused.message.contains("cannot be deleted"));
    assert_eq!(site.stored(&part("f")).await, (false, None));

    site.put(&part("f")).await;
    for (name, stored) in [("a", None), ("d", None), ("e", Some(1)), ("f", Some(1))] {
        assert_eq!(site.stored(&part(name)).await, (stored.is_some(), stored));
    }
}

/// Such a file does not make an upload throw out its own first files.
#[tokio::test]
async fn a_file_that_cannot_be_deleted_costs_an_upload_nothing() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let part = |name: &str| name.repeat(400 * 1024);
    let stuck = sha256_hex(part("a").as_bytes());
    for name in ["a", "b", "c"] {
        let block = SiteBlock::BLOCK_NAME;
        site.ctx
            .fail_next_storage_delete_of(block, FOLDER, &stuck, "it stays");
        site.put(&part(name)).await;
    }
    assert_eq!(site.stored(&part("a")).await, (true, Some(0)));
    let files = [("index.html", part("b")), ("cake.html", part("c"))];
    let files = files.each_ref().map(|(path, page)| (*path, page.as_str()));
    let published = versions::publish(&site.ctx, &site.shared, 0, entries(&files)).await;
    published
        .expect("the database works")
        .expect("both files are stored");
}

/// The clock was set back: a file seems to be written tomorrow. When it is
/// damaged or gone, publishing the same pages still puts it right.
#[tokio::test]
async fn a_file_written_at_a_time_to_come_comes_back_too() {
    for damaged in [true, false] {
        let site = Site::new().await;
        site.publish(0, FIRST).await;
        let tomorrow = Utc::now() + Duration::days(1);
        site.set_time("first page", "stored_at", tomorrow).await;
        if damaged {
            let sha256 = sha256_hex(b"first page");
            site.ctx
                .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
                .await
                .expect("damage it");
        } else {
            site.lose("first page").await;
        }
        says(&site.ask("/").await, 503, "cannot be shown right now");
        assert_eq!(site.stored("first page").await, (damaged, Some(0)));
        site.send_live_again(1, FIRST).await;
        assert_eq!(site.page("/").await, (200, "first page".into()));
    }
}

/// The clock was set back: an unfinished upload seems to be wanted next month.
/// It goes a day after the clean-up that finds it, not a day after that month.
#[tokio::test]
async fn an_upload_wanted_at_a_time_to_come_goes_too() {
    let site = Site::new().await;
    let next_month = Utc::now() + Duration::days(30);
    for page in ["first page", "unfinished"] {
        site.put(page).await;
    }
    site.publish(0, FIRST).await;
    for page in ["first page", "unfinished"] {
        site.set_time(page, "wanted_at", next_month).await;
    }
    site.clean_up_after(0).await.expect("clean up");
    assert_eq!(site.stored("unfinished").await, (true, Some(1)));
    site.clean_up_after(25).await.expect("clean up");
    assert_eq!(site.stored("unfinished").await, (false, None));
    assert_eq!(site.stored("first page").await, (true, Some(1)));
}

/// It is also the first to make way for a new one.
#[tokio::test]
async fn an_upload_wanted_at_a_time_to_come_makes_way_first() {
    let mut site = Site::new().await;
    site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
    let part = |name: &str| name.repeat(400 * 1024);
    site.put(&part("a")).await;
    let tomorrow = Utc::now() + Duration::days(1);
    site.set_time(&part("a"), "wanted_at", tomorrow).await;
    site.put(&part("b")).await;
    site.put(&part("c")).await;
    assert_eq!(site.stored(&part("a")).await, (false, None));
    assert_eq!(site.stored(&part("b")).await, (true, Some(1)));
    assert_eq!(site.stored(&part("c")).await, (true, Some(1)));
}

/// *Undo* steps over a version that cannot be read, to the one before it, and
/// goes on from there.
#[tokio::test]
async fn undo_steps_over_a_version_that_cannot_be_read() {
    let site = Site::new().await;
    site.publish_many(5).await;
    damage_version(&site, 4).await;
    damage_version(&site, 3).await;
    assert_eq!(site.undo(5, 2).await.expect("version 2").number, 6);
    assert_eq!(site.page("/").await, (200, "page 2".into()));
    assert_eq!(site.undo(6, 1).await.expect("version 1").number, 7);
    assert_eq!(site.page("/").await, (200, "page 1".into()));
    assert_eq!(site.undo(7, 1).await, Err(NotPublished::NothingToUndo));
}

/// With nothing else to go back to, the damage is said and not hidden.
#[tokio::test]
async fn undo_to_nothing_but_damage_says_so() {
    let site = Site::new().await;
    site.publish_many(2).await;
    damage_version(&site, 1).await;
    assert_eq!(site.undo(2, 1).await, Err(NotPublished::Damaged));
    assert_eq!(site.page("/").await, (200, "page 2".into()));
}

/// The damage shows only when undo reads the files. What was asked for cannot
/// come back then, and nothing else does without being asked for.
#[tokio::test]
async fn undo_brings_back_the_version_that_was_asked_for_or_none() {
    let site = Site::new().await;
    site.publish_many(3).await;
    let live = versions::live(&site.ctx).await.expect("read it");
    site.damage("page 2").await;
    let Err(NotPublished::AnotherVersion(found)) = site.undo(3, 2).await else {
        panic!("version 2 is damaged");
    };
    assert_eq!(
        (found.number, found.files),
        (1, entries(&[("index.html", "page 1")]))
    );
    assert_eq!(versions::live(&site.ctx).await.expect("read it"), live);
    assert_eq!(site.kept().await, [1, 2, 3]);
    assert_eq!(site.page("/").await, (200, "page 3".into()));

    // And what is whole is not brought back in the place of another.
    for to in [0, 3, 9] {
        let other = site.undo(3, to).await;
        assert!(matches!(other, Err(NotPublished::AnotherVersion(v)) if v.number == 1));
    }
    assert_eq!(site.undo(3, 1).await.expect("version 1").number, 4);
    assert_eq!(site.page("/").await, (200, "page 1".into()));
}

/// Undo reads the files without holding anybody up. When the site changed in the
/// meantime, it does nothing more.
#[tokio::test]
async fn undo_does_not_hold_up_another_one() {
    let site = Arc::new(Site::new().await);
    site.publish_many(3).await;
    let other = site.clone();
    let between = Odd::before(&site.ctx, "storage.get_streaming", async move {
        assert_eq!(other.undo(3, 2).await.expect("version 2").number, 4);
        assert_eq!(other.undo(4, 1).await.expect("version 1").number, 5);
    });
    let late = versions::undo(&between, &site.shared, 3, 2);
    let waited = tokio::time::timeout(std::time::Duration::from_secs(20), late).await;
    let late = waited.expect("nobody waits").expect("the database works");
    let live = versions::live(&site.ctx).await.expect("read it");
    assert_eq!(late, Err(NotPublished::Outdated { live }));
    assert_eq!((site.live().await, site.kept().await), (5, vec![5]));
    assert_eq!(site.page("/").await, (200, "page 1".into()));
}

/// Even the row of the file is gone, so nothing can say that it is damaged.
#[tokio::test]
async fn undo_steps_over_a_version_with_a_file_nobody_knows() {
    let site = Site::new().await;
    site.publish_many(3).await;
    site.lose("page 2").await;
    db::delete(&site.ctx, store::TABLE, &sha256_hex(b"page 2"))
        .await
        .expect("delete its row");
    let undo = tokio::time::timeout(std::time::Duration::from_secs(20), site.undo(3, 1));
    let undone = undo.await.expect("it has an end").expect("version 1");
    assert_eq!((undone.number, undone.back_to), (4, 0));
    assert_eq!(site.page("/").await, (200, "page 1".into()));
}

/// A store that does not answer, or does not show yet what it was just given,
/// says nothing about the file. So undo waits for it and steps over nothing.
#[tokio::test]
async fn undo_steps_over_nothing_when_the_store_does_not_answer() {
    let site = Site::new().await;
    site.publish_many(3).await;
    let outage = WaferError::new(ErrorCode::Unavailable, "no answer");
    let reads = vec!["storage.get_streaming"];
    let ctx = site.ctx.clone();
    let silent = FailingServiceOpContext::failing_with(ctx, "wafer-run/storage", reads, outage);
    let stopped = versions::undo(&silent, &site.shared, 3, 2).await;
    assert_eq!(stopped.expect_err("no answer").code, ErrorCode::Unavailable);

    site.lose("page 2").await;
    let stopped = versions::undo(&site.ctx, &site.shared, 3, 2).await;
    assert_eq!(stopped.expect_err("too early").code, ErrorCode::NotFound);
    assert_eq!(site.kept().await, [1, 2, 3]);
    assert_eq!(site.page("/").await, (200, "page 3".into()));

    // Once it had its time, the file is gone.
    let written = Utc::now() - Duration::minutes(11);
    site.set_time("page 2", "stored_at", written).await;
    assert_eq!(site.undo(3, 1).await.expect("version 1").number, 4);
    assert_eq!(site.page("/").await, (200, "page 1".into()));
}

/// Sending a file again is wanting it.
#[tokio::test]
async fn an_upload_renews_when_a_file_was_wanted() {
    let site = Site::new().await;
    site.put("first page").await;
    let long_ago = Utc::now() - Duration::hours(25);
    site.set_time("first page", "wanted_at", long_ago).await;
    site.put("first page").await;
    site.clean_up_after(0).await.expect("clean up");
    assert_eq!(site.stored("first page").await, (true, Some(1)));
}
