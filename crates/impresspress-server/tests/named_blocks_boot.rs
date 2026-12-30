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
    config_vars::APP_NAME_KEY,
    platform_state::{
        block_settings::{self, BlockSettingsPatch},
        user_roles, variables, wrap_grants,
    },
    routing::RouteAccess,
    test_support::CapturedEvents,
};
use impresspress_native::{InfraConfig, ListenerEnv};
use impresspress_server::{start_native, AppHooks};
use wafer_block::{db::ListOptions, GrantWrite};
use wafer_core::{clients::database as db, interfaces::database::service::DatabaseService};
use wafer_run::{Block, BlockInfo, Context, InputStream, Message, OutputStream};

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

async fn database(folder: &Path) -> Arc<dyn DatabaseService> {
    let infra = infra(folder);
    impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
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
        folder: &Path,
        env: &[(&str, &str)],
        only_blocks: Option<&'static [&'static str]>,
    ) -> Self {
        let hooks = AppHooks {
            only_blocks,
            ..AppHooks::none()
        };
        Self::start_with(folder, env, hooks).await
    }

    async fn start_with(folder: &Path, env: &[(&str, &str)], hooks: AppHooks) -> Self {
        let log = CapturedEvents::install();
        let env: HashMap<String, String> = env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let wafer = start_native(
            &infra(folder),
            database(folder).await,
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
async fn rows(folder: &Path, table: &str) -> Vec<String> {
    let listed = database(folder)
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

async fn stored(folder: &Path, key: &str) -> Option<String> {
    variables::find_by_key(&database(folder).await, key)
        .await
        .expect("read the variables")
        .map(|row| row.value)
}

#[tokio::test]
async fn it_starts_in_an_empty_folder_without_a_setting() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), &[], Some(NAMED)).await;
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
    assert_eq!(stored(folder.path(), JWT_SECRET_KEY).await, None);

    // One with every block makes its secret, and says that nobody can sign in.
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), &[], None).await;
    assert!(server.logged().contains("administrator"));
    server.stop().await;
    assert!(stored(folder.path(), JWT_SECRET_KEY).await.is_some());
}

#[tokio::test]
async fn accounts_left_from_before_stay_as_they_were() {
    let folder = tempfile::tempdir().expect("a folder");
    let env = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "admin@example.com"),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery-staple"),
        (APP_NAME_KEY, "The Bakery"),
    ];
    Server::start(folder.path(), &env, None).await.stop().await;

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
        before.push(rows(folder.path(), table).await);
    }
    assert_eq!(before[0].len(), 1, "there is an administrator");

    let server = Server::start(folder.path(), &[], Some(NAMED)).await;
    assert_eq!(server.status("/b/auth/login").await, 404);
    let form = reqwest::get(format!("http://{}/b/contact/form", server.address)).await;
    let form = form.expect("an answer").text().await.expect("a page");
    assert!(form.contains("The Bakery"), "a shared setting counts");
    server.stop().await;

    for (table, before) in of_accounts.into_iter().zip(before) {
        assert_eq!(rows(folder.path(), table).await, before, "{table}");
    }
}

#[tokio::test]
async fn a_named_block_that_was_once_switched_off_runs() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), &[], None).await;
    server.stop().await;
    let off = BlockSettingsPatch {
        enabled: Some(false),
        ..Default::default()
    };
    block_settings::upsert_fields_via_service(&database(folder.path()).await, CONTACT, off)
        .await
        .expect("switch the form off");
    let server = Server::start(folder.path(), &[], None).await;
    assert_eq!(server.status("/b/contact/form").await, 404, "it is off");
    server.stop().await;

    let server = Server::start(folder.path(), &[], Some(NAMED)).await;
    assert_eq!(server.status("/b/contact/form").await, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_setting_of_a_block_that_is_not_there_is_not_taken() {
    const OF_ANOTHER_BLOCK: &str = "IMPRESSPRESS__TICKETS__SUPPORT_EMAIL";
    let folder = tempfile::tempdir().expect("a folder");
    let env = [
        (OF_ANOTHER_BLOCK, "help@example.com"),
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "admin@example.com"),
        (APP_NAME_KEY, "The Bakery"),
    ];
    Server::start(folder.path(), &env, Some(NAMED))
        .await
        .stop()
        .await;
    assert_eq!(stored(folder.path(), OF_ANOTHER_BLOCK).await, None);
    let email = stored(folder.path(), BOOTSTRAP_ADMIN_EMAIL_KEY).await;
    assert_ne!(email.as_deref(), Some("admin@example.com"));
    assert_eq!(
        stored(folder.path(), APP_NAME_KEY).await.as_deref(),
        Some("The Bakery")
    );

    let folder = tempfile::tempdir().expect("a folder");
    Server::start(folder.path(), &env, None).await.stop().await;
    assert_eq!(
        stored(folder.path(), OF_ANOTHER_BLOCK).await.as_deref(),
        Some("help@example.com")
    );
}

/// A grant that an administrator stored opens what it names to a runtime with
/// accounts. In one without, nobody could take it back, so it opens nothing.
#[tokio::test]
async fn a_stored_grant_opens_nothing() {
    const WITH_READER: &[&str] = &["impresspress/system", CONTACT, READER];
    let folder = tempfile::tempdir().expect("a folder");
    let answer = async |only_blocks| {
        let hooks = AppHooks {
            register_blocks: Box::new(|builder| {
                Ok(builder.extra_block(READER, Arc::new(Reader)).add_route(
                    "/b/reader",
                    READER,
                    RouteAccess::Public,
                ))
            }),
            only_blocks,
            ..AppHooks::none()
        };
        let server = Server::start_with(folder.path(), &[], hooks).await;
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
    database(folder.path())
        .await
        .create(wrap_grants::TABLE, grant.into_row().to_data())
        .await
        .expect("store the grant");
    let stored = rows(folder.path(), wrap_grants::TABLE).await;
    assert_eq!(answer(None).await, "read");
    assert_eq!(answer(Some(WITH_READER)).await, "PermissionDenied");
    assert_eq!(rows(folder.path(), wrap_grants::TABLE).await, stored);
}

#[tokio::test]
async fn the_form_still_counts() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), &[], Some(NAMED)).await;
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
