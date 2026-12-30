//! The native server of a program that names its blocks
//! (`AppHooks::only_blocks`): it starts in an empty folder without a setting,
//! makes no secret and speaks of no administrator, and what an earlier start
//! with every block stored for the others stays as it was.
//!
//! Each start is the binary's (`start_native`), and each request goes over
//! HTTP to the socket it opened.

use std::{collections::HashMap, net::SocketAddr, path::Path, sync::Arc};

use impresspress_core::{
    blocks::{
        auth::{
            config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
            repo, JWT_SECRET_KEY,
        },
        contact::service as contact,
    },
    config_vars::{APP_NAME_KEY, FAVICON_URL_KEY, FRONTEND_URL_KEY},
    platform_state::{
        block_settings::{self, BlockSettingsPatch},
        user_roles, variables, wrap_grants,
    },
    routing::{ExtraRoute, RouteAccess},
    test_support::{migration_history::build_admin_before_edit_tracking, CapturedEvents},
};
use impresspress_native::{InfraConfig, ListenerEnv};
use impresspress_server::{start_native, AppHooks};
use wafer_block::{db::ListOptions, GrantWrite};
use wafer_core::{clients::database as db, interfaces::database::service::DatabaseService};
use wafer_run::{
    AuthLevel, Block, BlockEndpoint, BlockInfo, Context, InputStream, Message, OutputStream,
};

const CONTACT: &str = "impresspress/contact";
const NAMED: &[&str] = &["impresspress/system", CONTACT];

fn infra(folder: &Path) -> InfraConfig {
    let at = |name: &str| folder.join(name).to_str().expect("UTF-8").to_string();
    std::fs::create_dir_all(folder.join("storage")).expect("a folder for the files");
    InfraConfig {
        listen: "127.0.0.1:0".to_string(),
        db_type: wafer_sql_utils::Backend::Sqlite,
        db_path: at("site.sqlite3"),
        db_url: None,
        storage_type: "local".to_string(),
        storage_root: at("storage"),
        model_cache_dir: at("models"),
        listener: ListenerEnv::default(),
    }
}

/// The folder of a site that never started, which goes with the first value.
fn empty_site() -> (tempfile::TempDir, InfraConfig) {
    let folder = tempfile::tempdir().expect("a folder");
    let site = infra(folder.path());
    (folder, site)
}

async fn database(site: &InfraConfig) -> Arc<dyn DatabaseService> {
    impresspress_native::make_database_service(site.db_type, &site.db_path, site.db_url.as_deref())
        .await
        .expect("open the database")
}

const READER: &str = "test/reader";

/// Reads the messages of the contact form, which are no block's but the
/// form's own.
struct Reader;

#[wafer_block::wafer_async_trait]
impl Block for Reader {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(READER, "0.0.1", "http-handler@v1", "reads another's table")
            .endpoints(vec![BlockEndpoint::get("/b/reader").auth(AuthLevel::Public)])
    }

    async fn handle(&self, ctx: &dyn Context, _: Message, _: InputStream) -> OutputStream {
        match db::list(ctx, contact::TABLE, &ListOptions::default()).await {
            Ok(_) => OutputStream::respond(b"read".to_vec()),
            Err(e) => OutputStream::respond(format!("{:?}", e.code).into_bytes()),
        }
    }
}

struct Server {
    wafer: Arc<wafer_run::Wafer>,
    address: SocketAddr,
    log: CapturedEvents,
}

impl Server {
    async fn start(
        site: &InfraConfig,
        env: &[(&str, &str)],
        only_blocks: Option<&'static [&'static str]>,
    ) -> Self {
        let hooks = AppHooks {
            only_blocks,
            ..AppHooks::none()
        };
        Self::start_with(site, env, hooks).await
    }

    async fn start_with(site: &InfraConfig, env: &[(&str, &str)], hooks: AppHooks) -> Self {
        let log = CapturedEvents::install();
        let env: HashMap<String, String> = env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let wafer = start_native(
            site,
            database(site).await,
            &env,
            Default::default(),
            "site-main",
            hooks,
        )
        .await
        .expect("the server starts");
        let address = log.listening_address().expect("the server listens");
        Self {
            wafer,
            address,
            log,
        }
    }

    async fn status(&self, path: &str) -> u16 {
        let answer = reqwest::get(format!("http://{}{path}", self.address)).await;
        answer.expect("the server answers").status().as_u16()
    }

    /// Send a message with the contact form, as a page of the site does.
    async fn send_message(&self, message: &str) -> u16 {
        let answer = reqwest::Client::new()
            .post(format!("http://{}/b/contact/api/messages", self.address))
            .header("sec-fetch-site", "same-origin")
            .json(&serde_json::json!({
                "name": "Ada", "email": "ada@example.com", "message": message,
            }))
            .send()
            .await;
        answer.expect("the server answers").status().as_u16()
    }

    /// Every word the start logged, in lower case.
    fn logged(&self) -> String {
        let events = self.log.events();
        let words: Vec<String> = events
            .iter()
            .flat_map(|event| event.fields.values().map(|value| value.to_lowercase()))
            .collect();
        words.join("\n")
    }

    async fn stop(self) {
        self.wafer.shutdown().await;
    }
}

/// Every row of `table`, in the order of its key.
async fn rows(site: &InfraConfig, table: &str) -> Vec<String> {
    let listed = database(site)
        .await
        .list(table, &ListOptions::default())
        .await
        .unwrap_or_else(|e| panic!("list {table}: {e}"));
    let mut rows: Vec<String> = listed
        .records
        .iter()
        .map(|row| {
            let columns: std::collections::BTreeMap<_, _> = row.data.iter().collect();
            format!("{} {columns:?}", row.id)
        })
        .collect();
    rows.sort();
    rows
}

/// A fresh PostgreSQL database named `name` on the server
/// `IMPRESSPRESS_TEST_POSTGRES_URL` names, for the site in `folder`.
async fn on_postgres(folder: &Path, name: &str) -> InfraConfig {
    let url = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let mut site = infra(folder);
    site.db_type = wafer_sql_utils::Backend::Postgres;
    site.db_url = Some(url.clone());
    let server = database(&site).await;
    // Test-fixture setup: a database of its own, created fresh.
    for statement in ["DROP DATABASE IF EXISTS", "CREATE DATABASE"] {
        server
            .exec_raw(&format!("{statement} {name}"), &[])
            .await
            .expect("make the test's database");
    }
    let (base, _) = url.rsplit_once('/').expect("a database URL");
    site.db_url = Some(format!("{base}/{name}"));
    site
}

async fn stored(site: &InfraConfig, key: &str) -> Option<String> {
    variables::find_by_key(&database(site).await, key)
        .await
        .expect("read the variables")
        .map(|row| row.value)
}

#[tokio::test]
async fn it_starts_in_an_empty_folder_without_a_setting() {
    let (_folder, site) = empty_site();
    let server = Server::start(&site, &[], Some(NAMED)).await;
    assert_eq!(server.status("/b/contact/form").await, 200);
    assert_eq!(server.status("/health").await, 200);
    for address in ["/b/auth/login", "/b/admin", "/b/inspector", "/"] {
        assert_eq!(server.status(address).await, 404, "{address}");
    }
    let log = server.logged();
    for word in ["administrator", "bootstrap", "pepper", "jwt"] {
        let lines: Vec<&str> = log.lines().filter(|line| line.contains(word)).collect();
        assert!(lines.is_empty(), "the log speaks of {word}: {lines:#?}");
    }
    server.stop().await;
    assert_eq!(stored(&site, JWT_SECRET_KEY).await, None);

    // One with every block makes its secret, and says that nobody can sign in.
    let (_folder, site) = empty_site();
    let server = Server::start(&site, &[], None).await;
    assert!(server.logged().contains("administrator"));
    server.stop().await;
    assert!(stored(&site, JWT_SECRET_KEY).await.is_some());
}

#[tokio::test]
async fn accounts_left_from_before_stay_as_they_were() {
    let (_folder, site) = empty_site();
    let env = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "admin@example.com"),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery-staple"),
        (APP_NAME_KEY, "The Bakery"),
    ];
    Server::start(&site, &env, None).await.stop().await;

    let of_accounts = [
        repo::users::TABLE,
        repo::local_credentials::TABLE,
        repo::sessions::TABLE,
        repo::api_keys::TABLE,
        user_roles::TABLE,
        block_settings::TABLE,
        variables::TABLE,
    ];
    let mut before = Vec::new();
    for table in of_accounts {
        before.push(rows(&site, table).await);
    }
    assert_eq!(before[0].len(), 1, "there is an administrator");

    let server = Server::start(&site, &[], Some(NAMED)).await;
    assert_eq!(server.status("/b/auth/login").await, 404);
    let form = reqwest::get(format!("http://{}/b/contact/form", server.address)).await;
    let form = form.expect("an answer").text().await.expect("a page");
    assert!(form.contains("The Bakery"), "a shared setting counts");
    server.stop().await;

    for (table, before) in of_accounts.into_iter().zip(before) {
        assert_eq!(rows(&site, table).await, before, "{table}");
    }
}

#[tokio::test]
async fn a_named_block_that_was_once_switched_off_runs() {
    let (_folder, site) = empty_site();
    let server = Server::start(&site, &[], None).await;
    server.stop().await;
    let off = BlockSettingsPatch {
        enabled: Some(false),
        ..Default::default()
    };
    block_settings::upsert_fields_via_service(&database(&site).await, CONTACT, off)
        .await
        .expect("switch the form off");
    let server = Server::start(&site, &[], None).await;
    assert_eq!(server.status("/b/contact/form").await, 404, "it is off");
    server.stop().await;

    let server = Server::start(&site, &[], Some(NAMED)).await;
    assert_eq!(server.status("/b/contact/form").await, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_setting_of_a_block_that_is_not_there_is_not_taken() {
    const OF_ANOTHER_BLOCK: &str = "IMPRESSPRESS__TICKETS__SUPPORT_EMAIL";
    let (_folder, site) = empty_site();
    let env = [
        (OF_ANOTHER_BLOCK, "help@example.com"),
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "admin@example.com"),
        (APP_NAME_KEY, "The Bakery"),
    ];
    Server::start(&site, &env, Some(NAMED)).await.stop().await;
    assert_eq!(stored(&site, OF_ANOTHER_BLOCK).await, None);
    let email = stored(&site, BOOTSTRAP_ADMIN_EMAIL_KEY).await;
    assert_ne!(email.as_deref(), Some("admin@example.com"));
    assert_eq!(
        stored(&site, APP_NAME_KEY).await.as_deref(),
        Some("The Bakery")
    );

    let (_folder, site) = empty_site();
    Server::start(&site, &env, None).await.stop().await;
    assert_eq!(
        stored(&site, OF_ANOTHER_BLOCK).await.as_deref(),
        Some("help@example.com")
    );
}

/// A grant that an administrator stored opens what it names to a runtime with
/// accounts. In one without, nobody could take it back, so it opens nothing.
#[tokio::test]
async fn a_stored_grant_opens_nothing() {
    const WITH_READER: &[&str] = &["impresspress/system", CONTACT, READER];
    let (_folder, site) = empty_site();
    let answer = async |only_blocks| {
        let hooks = AppHooks {
            register_blocks: Box::new(|builder| {
                Ok(builder
                    .extra_block(READER, Arc::new(Reader))
                    .add_extra_route(ExtraRoute::refined(
                        "/b/reader",
                        READER,
                        RouteAccess::Public,
                    )))
            }),
            only_blocks,
            ..AppHooks::none()
        };
        let server = Server::start_with(&site, &[], hooks).await;
        let answer = reqwest::get(format!("http://{}/b/reader", server.address)).await;
        let answer = answer.expect("the server answers").text().await;
        server.stop().await;
        answer.expect("a text")
    };
    assert_eq!(
        answer(None).await,
        "PermissionDenied",
        "no grant is stored yet"
    );

    let grant = wrap_grants::NewWrapGrant {
        grantee: READER.to_string(),
        resource: contact::TABLE.to_string(),
        write: GrantWrite::None,
        resource_type: "db".to_string(),
        description: String::new(),
    };
    database(&site)
        .await
        .create(wrap_grants::TABLE, grant.into_row().to_data())
        .await
        .expect("store the grant");
    let stored = rows(&site, wrap_grants::TABLE).await;
    assert_eq!(answer(None).await, "read");
    assert_eq!(answer(Some(WITH_READER)).await, "PermissionDenied");
    assert_eq!(rows(&site, wrap_grants::TABLE).await, stored);
}

#[tokio::test]
async fn the_form_still_counts() {
    let (_folder, site) = empty_site();
    let server = Server::start(&site, &[], Some(NAMED)).await;
    for message in ["One", "Two", "Three"] {
        assert_eq!(server.send_message(message).await, 201, "{message}");
    }
    assert_eq!(
        server.send_message("Four").await,
        429,
        "the fourth of an hour"
    );
    server.stop().await;
}

const TICKETS: &str = "impresspress/tickets";
const TICKETS_PAGE: &str = "/b/tickets/submit";

/// The switch of the tickets block, as `site` stores it, and what its default
/// was when it was stored.
async fn tickets_switch(site: &InfraConfig) -> (bool, String) {
    let settings = block_settings::load(&database(site).await)
        .await
        .expect("read the switches");
    let state = settings.state(TICKETS);
    (state.enabled, state.seed_defaults_hash)
}

/// A block that is off until somebody switches it on stays off for a site
/// that first ran it by name and has every block later.
async fn a_block_run_by_name_is_not_switched_on(site: &InfraConfig, always_full: &InfraConfig) {
    const WITH_TICKETS: &[&str] = &["impresspress/system", TICKETS];
    let server = Server::start(site, &[], Some(WITH_TICKETS)).await;
    assert_eq!(server.status(TICKETS_PAGE).await, 200, "it is named");
    server.stop().await;

    for site in [site, always_full] {
        let server = Server::start(site, &[], None).await;
        assert_eq!(server.status(TICKETS_PAGE).await, 404, "nobody chose it");
        server.stop().await;
    }
    assert_eq!(
        tickets_switch(site).await,
        tickets_switch(always_full).await
    );
}

#[tokio::test]
async fn a_block_run_by_name_is_not_switched_on_for_later() {
    let ((_named, site), (_full, always_full)) = (empty_site(), empty_site());
    a_block_run_by_name_is_not_switched_on(&site, &always_full).await;
}

/// A site from before edits were marked does not say who chose a stored value.
/// A start of named blocks decides that for none of them: not for a setting it
/// has, whose stored value counts, and not for one it does not have. The first
/// start with every block still keeps them all.
async fn an_unmarked_edit_waits_for_every_block(site: &InfraConfig) {
    const OF_ANOTHER_BLOCK: &str = "IMPRESSPRESS__TICKETS__SUPPORT_EMAIL";
    const EDITS: [(&str, &str); 2] = [
        (OF_ANOTHER_BLOCK, "edited@example.com"),
        (APP_NAME_KEY, "The Edited Bakery"),
    ];
    let env = [
        (OF_ANOTHER_BLOCK, "exported@example.com"),
        (APP_NAME_KEY, "The Exported Bakery"),
    ];
    let db = database(site).await;
    build_admin_before_edit_tracking(&db, site.db_type)
        .await
        .expect("build the older database");
    for (key, value) in EDITS {
        variables::set(&db, key, value, "", "", None)
            .await
            .expect("store the edit");
    }
    drop(db);
    let mark = async |key| {
        let row = variables::find_by_key(&database(site).await, key).await;
        row.expect("read the variables").expect("a row").updated_by
    };

    for _ in 0..2 {
        let server = Server::start(site, &env, Some(NAMED)).await;
        let log = server.logged();
        assert!(
            log.contains(&APP_NAME_KEY.to_lowercase()) && log.contains("not in effect"),
            "an export that does not count is named: {log}"
        );
        server.stop().await;
        for (key, value) in EDITS {
            assert_eq!(stored(site, key).await.as_deref(), Some(value), "{key}");
            assert_eq!(mark(key).await, "", "{key}: nothing is decided");
        }
        let decided = stored(site, variables::ENV_PRECEDENCE_TRANSITION_KEY).await;
        assert_eq!(decided, None);
    }

    Server::start(site, &env, None).await.stop().await;
    for (key, value) in EDITS {
        assert_eq!(stored(site, key).await.as_deref(), Some(value), "{key}");
        assert_ne!(mark(key).await, "", "{key}: kept for good");
    }
    let decided = stored(site, variables::ENV_PRECEDENCE_TRANSITION_KEY).await;
    assert!(decided.is_some());
}

#[tokio::test]
async fn an_unmarked_edit_waits_for_a_start_with_every_block() {
    let (_folder, site) = empty_site();
    an_unmarked_edit_waits_for_every_block(&site).await;
}

/// On such a database, what a start of named blocks takes from the environment
/// is the environment's: each later start changes it, the first one with every
/// block as well. That is so for a setting that had no value, and for an
/// address that gave way because nobody could be served there.
async fn a_value_from_the_environment_stays_the_environments(site: &InfraConfig) {
    let db = database(site).await;
    build_admin_before_edit_tracking(&db, site.db_type)
        .await
        .expect("build the older database");
    let unusable = "http://bakery.example/app";
    variables::set(&db, FRONTEND_URL_KEY, unusable, "", "", None)
        .await
        .expect("store the address");
    assert_eq!(stored(site, FAVICON_URL_KEY).await, None);
    drop(db);

    for (value, only_blocks) in [
        ("https://a.example", Some(NAMED)),
        ("https://b.example", Some(NAMED)),
        ("https://b.example", None),
        ("https://c.example", None),
    ] {
        let env = [(FAVICON_URL_KEY, value), (FRONTEND_URL_KEY, value)];
        Server::start(site, &env, only_blocks).await.stop().await;
        for (key, _) in env {
            let row = variables::find_by_key(&database(site).await, key).await;
            let row = row.expect("read the variables").expect("a row");
            let case = format!("{key} with every block: {}", only_blocks.is_none());
            assert_eq!(row.value, value, "{case}");
            assert_eq!(variables::pin_of(&row), None, "{case}");
        }
    }
}

#[tokio::test]
async fn a_value_a_start_of_named_blocks_took_stays_the_environments() {
    let (_folder, site) = empty_site();
    a_value_from_the_environment_stays_the_environments(&site).await;
}

/// The same three against PostgreSQL, each on databases of its own.
#[tokio::test]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn on_postgres_a_block_run_by_name_is_not_switched_on_for_later() {
    let folders = [(); 2].map(|()| tempfile::tempdir().expect("a folder"));
    let [named, full] = &folders;
    a_block_run_by_name_is_not_switched_on(
        &on_postgres(named.path(), "impresspress_named_blocks_named").await,
        &on_postgres(full.path(), "impresspress_named_blocks_full").await,
    )
    .await;
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn on_postgres_an_unmarked_edit_waits_for_a_start_with_every_block() {
    let folder = tempfile::tempdir().expect("a folder");
    let site = on_postgres(folder.path(), "impresspress_named_blocks_edited").await;
    an_unmarked_edit_waits_for_every_block(&site).await;
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn on_postgres_a_value_a_start_of_named_blocks_took_stays_the_environments() {
    let folder = tempfile::tempdir().expect("a folder");
    let site = on_postgres(folder.path(), "impresspress_named_blocks_taken").await;
    a_value_from_the_environment_stays_the_environments(&site).await;
}
