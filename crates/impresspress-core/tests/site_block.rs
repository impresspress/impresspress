#![cfg(feature = "block-site")]
//! A site from its published versions: what a visitor gets while its owner
//! publishes, undoes and fails to, and what is kept.
//!
//! The owner's side is called as the block itself. What a visitor gets comes
//! from a runtime that the production builder made with `site::install`, over
//! the same database and store, through its `site-main` flow.

use std::{collections::BTreeSet, sync::Arc};

use chrono::{Duration, Utc};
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
use wafer_run::{Block as _, Context, InputStream, Message, Wafer};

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

    /// Publish `n` versions whose start page says which one it is.
    async fn publish_many(&self, n: i64) {
        for number in 1..=n {
            let page = format!("page {number}");
            let version = self.publish(number - 1, &[("index.html", &page)]).await;
            assert_eq!(version.number, number);
        }
    }

    async fn undo(&self, base: i64) -> Result<Version, NotPublished> {
        versions::undo(&self.ctx, &self.shared, base)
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

    /// Whether the file with `content` is in the store, and its mark, `None`
    /// without a row.
    async fn stored(&self, content: &str) -> (bool, Option<i64>) {
        let sha256 = sha256_hex(content.as_bytes());
        let in_store = self
            .ctx
            .storage_get(SiteBlock::BLOCK_NAME, FOLDER, &sha256)
            .await
            .is_ok();
        let row = db::get(&self.ctx, store::TABLE, &sha256).await;
        (in_store, row.ok().map(|row| row.i64_field("stored")))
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

    let first = site.publish(0, FIRST).await;
    assert_eq!((first.number, first.back_to), (1, 0));
    assert_eq!(site.page("/").await, (200, "first page".into()));
    assert_eq!(site.page("/style.css").await, (200, "first style".into()));
    let page = site.ask("/").await;
    assert_eq!(headers(&page, "Content-Type"), ["text/html; charset=utf-8"]);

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
    let site = Site::new().await;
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
}

// ---------------------------------------------------------------------------
// Undo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn undo_goes_back_one_more_step_each_time() {
    let site = Site::new().await;
    assert_eq!(site.undo(0).await, Err(NotPublished::NothingToUndo));
    site.publish_many(3).await;

    let fourth = site.undo(3).await.expect("back to 2");
    assert_eq!((fourth.number, fourth.back_to), (4, 1));
    assert_eq!(site.page("/").await, (200, "page 2".into()));
    // The same press again, on a page that does not know of the first.
    assert!(matches!(
        site.undo(3).await,
        Err(NotPublished::Outdated { .. })
    ));

    let fifth = site.undo(4).await.expect("back to 1");
    assert_eq!((fifth.number, fifth.back_to), (5, 0));
    assert_eq!(site.page("/").await, (200, "page 1".into()));
    assert_eq!(site.undo(5).await, Err(NotPublished::NothingToUndo));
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

    let missing = NotPublished::Missing(vec![sha256]);
    assert_eq!(site.undo(2).await, Err(missing));
    let live = versions::live(&site.ctx).await.expect("read it");
    assert_eq!(live, Some(second));
    assert_eq!(site.kept().await, [1, 2]);
    assert_eq!(site.page("/").await, (200, "second page".into()));
    assert_eq!(site.page("/style.css").await, (200, "second style".into()));
}

#[tokio::test]
async fn ten_changes_can_be_undone_one_after_another() {
    let site = Site::new().await;
    site.publish_many(30).await;
    for step in 1..=10 {
        site.undo(29 + step).await.expect("there is one to undo");
        let page = format!("page {}", 30 - step);
        assert_eq!(site.page("/").await, (200, page));
    }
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
        let again = site.publish(live, SECOND).await;
        assert_eq!(again.number, live + 1, "{stop}");
        assert_eq!(site.page("/").await, (200, "second page".into()), "{stop}");
        assert_eq!(site.page("/style.css").await, (200, "second style".into()));
    }
}

/// A clean-up that stops at any of its writes harms nothing, and the next one
/// finishes it.
#[tokio::test]
async fn a_clean_up_that_stops_is_finished_by_the_next() {
    let later = Utc::now() + Duration::hours(25);
    for stop in ["database.update", "storage.delete", "database.delete"] {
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

/// What a version that cannot be read names is not known, so nothing is
/// deleted.
#[tokio::test]
async fn nothing_is_cleaned_up_beside_a_version_that_cannot_be_read() {
    let site = Site::new().await;
    site.publish_many(2).await;
    let rows = db::list_all(&site.ctx, versions::TABLE, vec![]).await;
    for row in rows.expect("read the versions") {
        if row.i64_field("number") == 1 {
            let damaged = json_map(json!({ "files": "[{\"path\":" }));
            db::update(&site.ctx, versions::TABLE, &row.id, damaged)
                .await
                .expect("damage it");
        }
    }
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
        let bytes = part(name);
        store::put(
            &site.ctx,
            &site.shared,
            &sha256_hex(bytes.as_bytes()),
            bytes.as_bytes(),
        )
        .await
        .expect("there is room");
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

    site.publish(1, FIRST).await;
    assert_eq!(site.page("/").await, (200, "first page".into()));
}

#[tokio::test]
async fn a_file_that_is_not_found_is_an_error_and_stays_marked() {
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
    assert_eq!(ask(&site.wafer, "POST", "/", &[]).await.status, 405);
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
