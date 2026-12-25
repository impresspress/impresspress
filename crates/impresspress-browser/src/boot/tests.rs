//! The boot funnel as a consumer drives it, on real sql.js under
//! `wasm-pack test --node` (the in-memory OPFS of
//! `database::test_support`): what [`super::BrowserServices::builder`]
//! configures, that an [`AppSeed`] reaches the blocks still to initialize,
//! that both holders of the token secret agree after a boot and that a boot
//! replaces a stored one it cannot use, and that a final override the consumer
//! declares on the funnel's builder is the runtime
//! [`super::BrowserServices::boot`] serves.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use wafer_block::{
    core_types::{LifecycleEvent, WaferError},
    http_codec,
};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_run::{Block, BlockInfo, ConfigSource, Context, InputStream, Message, OutputStream};
use wasm_bindgen::JsValue;
use wasm_bindgen_test::wasm_bindgen_test;

use super::{infrastructure_config, AppSeed, BrowserServices};

/// Browser builds log server errors only, on both config surfaces — the
/// pipeline reads the policy off the synchronous snapshot.
#[wasm_bindgen_test]
fn a_browser_build_logs_server_errors_only() {
    let config = infrastructure_config(String::new());
    let key = impresspress_core::config_vars::REQUEST_LOG_CONFIG_KEY;
    assert_eq!(config.service_get(key), Some("errors"));
    assert!(config.snapshot_contains(key));
}

/// A key no block declares a default for, so only the app's seed can put a
/// value in it.
const SEEDED_KEY: &str = "TEST__APP__SEEDED_MARKER";
const SEEDED_VALUE: &str = "seeded-by-the-app";

/// The app seed under test: writes [`SEEDED_KEY`] and counts its calls.
struct MarkerSeed {
    calls: Rc<Cell<u32>>,
}

#[wafer_block::wafer_async_trait]
impl AppSeed for MarkerSeed {
    async fn seed(&self, db: &Arc<dyn DatabaseService>) -> Result<(), String> {
        self.calls.set(self.calls.get() + 1);
        impresspress_core::platform_state::variables::seed_if_absent(
            db,
            SEEDED_KEY,
            SEEDED_VALUE,
            "Seeded marker",
            "written by the app's seed hook",
            false,
        )
        .await
        .map(|_| ())
    }
}

/// What the runtime's config source resolves [`SEEDED_KEY`] to for a block
/// that declares it — the value that block's `Init` would be handed. `None`
/// is the source refusing: the key is required (no default), so a block
/// declaring it would fail its `Init` permanently.
async fn resolved_for_a_declaring_block(services: &BrowserServices) -> Option<String> {
    let declared = [wafer_block::ConfigVar::new(SEEDED_KEY, "a seeded key", "")];
    let config = services
        .config_source
        .load_for_block("test/declares-the-key", &declared)
        .await
        .ok()?;
    config.get(SEEDED_KEY).map(str::to_string)
}

/// **The app seed runs once per boot, after admin's migration and before the
/// variables are loaded back**, so what it writes is in the map published to
/// the blocks still to initialize. Before the seed hook was the funnel's, an
/// app that seeded did it in its own copy of the funnel.
#[wasm_bindgen_test]
async fn an_app_seed_reaches_the_blocks_still_to_initialize() {
    let db: Arc<dyn DatabaseService> = Arc::new(crate::database::test_support::fresh_db().await);
    let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
    let calls = Rc::new(Cell::new(0));

    let seed = MarkerSeed {
        calls: Rc::clone(&calls),
    };
    let builder = services.builder().await.expect("a builder");
    services
        .boot(builder, Some(&seed))
        .await
        .expect("the runtime boots");

    assert_eq!(calls.get(), 1, "the funnel runs the app seed exactly once");
    // Through the config source rather than the table: a seed that ran
    // AFTER the load would leave the row and miss the published map.
    assert_eq!(
        resolved_for_a_declaring_block(&services).await.as_deref(),
        Some(SEEDED_VALUE),
        "the seeded value is what a declaring block resolves at its Init",
    );
    let stored = impresspress_core::platform_state::variables::load_all(&db)
        .await
        .expect("the variables load");
    assert_eq!(
        stored.get(SEEDED_KEY).map(String::as_str),
        Some(SEEDED_VALUE)
    );
}

/// `msg` through `wafer`'s `site-main` flow: the status and the JSON body.
async fn site_main(
    wafer: &wafer_run::Wafer,
    msg: Message,
    body: Vec<u8>,
) -> (u16, serde_json::Value) {
    let out = wafer
        .run("site-main", msg, InputStream::from_bytes(body))
        .await;
    let parts = http_codec::collect_http_response(out).await;
    let json = serde_json::from_slice(&parts.body).unwrap_or_else(|e| {
        panic!(
            "status {}, not JSON ({e}): {}",
            parts.status,
            String::from_utf8_lossy(&parts.body)
        )
    });
    (parts.status, json)
}

const EMAIL: &str = "someone@example.com";
const PASSWORD: &str = "correct horse battery staple";

/// The access token `path` (sign-up or sign-in) answers for the test account.
async fn token_from(wafer: &wafer_run::Wafer, path: &str, expected: u16) -> String {
    let mut msg = Message::new("http.request");
    msg.set_meta("req.action", "create");
    msg.set_meta("req.resource", path);
    msg.set_meta("http.header.content-type", "application/json");
    let account = serde_json::json!({ "email": EMAIL, "password": PASSWORD });
    let (status, answer) = site_main(wafer, msg, account.to_string().into_bytes()).await;
    assert_eq!(status, expected, "{path}: {answer}");
    answer["access_token"]
        .as_str()
        .unwrap_or_else(|| panic!("{path} answers a token: {answer}"))
        .to_string()
}

/// `GET /b/auth/api/me` with `token`: the status and the JSON body.
async fn me(wafer: &wafer_run::Wafer, token: &str) -> (u16, serde_json::Value) {
    let mut msg = Message::new("http.request");
    msg.set_meta("req.action", "retrieve");
    msg.set_meta("req.resource", "/b/auth/api/me");
    msg.set_meta("http.header.authorization", format!("Bearer {token}"));
    site_main(wafer, msg, Vec::new()).await
}

/// **The seed is optional.** A runtime with nothing of its own to seed boots,
/// and still gets the shared seeding — the generated token secret, given to
/// BOTH of its holders: the crypto service that signs tokens and the router
/// that checks them. So the token a sign-up answers signs its holder in on the
/// next request. A browser has no environment, so the seeding leaves no record
/// of one.
#[wasm_bindgen_test]
async fn a_runtime_without_an_app_seed_boots_with_the_shared_seeds() {
    use impresspress_core::{config_vars::APP_NAME_KEY, platform_state::variables};

    let db: Arc<dyn DatabaseService> = Arc::new(crate::database::test_support::fresh_db().await);
    let services = BrowserServices::new(Vec::new()).expect("the browser services construct");

    let builder = services.builder().await.expect("a builder");
    let wafer = services
        .boot(builder, None)
        .await
        .expect("the runtime boots");

    assert_eq!(resolved_for_a_declaring_block(&services).await, None);

    let token = token_from(&wafer, "/b/auth/api/signup", 201).await;
    let (status, me) = me(&wafer, &token).await;
    assert_eq!(status, 200, "{me}");
    assert_eq!(me["user"]["email"], EMAIL, "{me}");

    let stored = variables::load_all(&db).await.expect("the variables load");
    assert!(stored.contains_key(APP_NAME_KEY));
    assert!(!stored.contains_key(variables::ENV_PRECEDENCE_TRANSITION_KEY));
}

/// The lines `console.warn` is given while this lives. They still reach the
/// console.
struct ConsoleWarnings {
    console: JsValue,
    warn: JsValue,
    lines: js_sys::Array,
}

impl ConsoleWarnings {
    fn record() -> Self {
        let console = js_sys::Reflect::get(&js_sys::global(), &"console".into()).expect("console");
        let warn = js_sys::Reflect::get(&console, &"warn".into()).expect("console.warn");
        let lines = js_sys::Array::new();
        let recorder = js_sys::Function::new_with_args(
            "lines, console, warn",
            "return (...line) => { lines.push(line.join(' ')); warn.apply(console, line); };",
        )
        .call3(&JsValue::NULL, &lines, &console, &warn)
        .expect("a recorder");
        js_sys::Reflect::set(&console, &"warn".into(), &recorder).expect("record console.warn");
        Self {
            console,
            warn,
            lines,
        }
    }

    /// The recorded lines that contain `text`.
    fn containing(&self, text: &str) -> Vec<String> {
        self.lines
            .iter()
            .filter_map(|line| line.as_string())
            .filter(|line| line.contains(text))
            .collect()
    }
}

impl Drop for ConsoleWarnings {
    fn drop(&mut self) {
        js_sys::Reflect::set(&self.console, &"warn".into(), &self.warn)
            .expect("put console.warn back");
    }
}

/// **A boot over a stored token secret that is too short starts, with a new
/// one.** Nobody operates a browser install, so nobody could correct the
/// value: the boot replaces it and says once, on the console, that everyone
/// has to sign in again. Every other row stays, the accounts among them, and
/// the next boot keeps the new secret.
#[wasm_bindgen_test]
async fn a_boot_over_a_short_token_secret_replaces_it_and_keeps_every_other_row() {
    use impresspress_core::{blocks::auth::JWT_SECRET_KEY, platform_state::variables};

    const ASKS_TO_SIGN_IN: &str = "sign in again";
    let db: Arc<dyn DatabaseService> = Arc::new(crate::database::test_support::fresh_db().await);
    // As `prepare_worker` does for a service worker: `tracing` reaches the
    // console.
    let _ = crate::init_console_tracing();
    let all_variables = || async { variables::load_all(&db).await.expect("the variables load") };

    let first = runtime_over_this_database().await;
    let old_token = token_from(&first, "/b/auth/api/signup", 201).await;
    drop(first);
    variables::set(&db, JWT_SECRET_KEY, "0123456789", "", "", None)
        .await
        .expect("store a short secret");
    let mut before = all_variables().await;

    let console = ConsoleWarnings::record();
    let second = runtime_over_this_database().await;
    let said = console.containing(ASKS_TO_SIGN_IN);
    drop(console);
    assert_eq!(said.len(), 1, "one warning: {said:?}");
    let mut after = all_variables().await;
    let secret = after.remove(JWT_SECRET_KEY).expect("a stored secret");
    assert!(
        impresspress_core::crypto::JwtSecret::new(secret.clone()).is_ok(),
        "the new secret is long enough"
    );
    before.remove(JWT_SECRET_KEY);
    assert_eq!(after, before, "every other variable stays");
    let (status, answer) = me(&second, &old_token).await;
    assert_eq!(status, 401, "the old secret's tokens are over: {answer}");
    let token = token_from(&second, "/b/auth/api/login", 200).await;
    drop(second);

    let console = ConsoleWarnings::record();
    let third = runtime_over_this_database().await;
    assert_eq!(console.containing(ASKS_TO_SIGN_IN), Vec::<String>::new());
    drop(console);
    assert_eq!(all_variables().await.get(JWT_SECRET_KEY), Some(&secret));
    let (status, answer) = me(&third, &token).await;
    assert_eq!(status, 200, "a token of the boot before is good: {answer}");
}

/// The route the consumer declares ahead of the shipped table.
const WRAPPED_PATH: &str = "/wrapped-by-the-consumer";
const WRAPPED_BODY: &[u8] = b"answered-by-the-consumer-block";

/// A consumer block, reached only through the route the consumer declared on
/// the outer router.
struct ConsumerBlock {
    reached: Arc<AtomicUsize>,
}

#[wafer_block::wafer_async_trait]
impl Block for ConsumerBlock {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(
            "test/consumer",
            "0.1.0",
            "test/consumer@v1",
            "consumer page",
        )
    }
    async fn handle(&self, _c: &dyn Context, _m: Message, _i: InputStream) -> OutputStream {
        self.reached.fetch_add(1, Ordering::SeqCst);
        OutputStream::respond(WRAPPED_BODY.to_vec())
    }
    async fn lifecycle(&self, _c: &dyn Context, _e: LifecycleEvent) -> Result<(), WaferError> {
        Ok(())
    }
}

/// **A final router override declared on the funnel's builder takes
/// effect.** A consumer that replaces the outer `wafer-run/router`'s route
/// table with `final_block_config` — as gizza-site does to serve its own
/// pages outside `/b/**` — gets that table in the runtime the funnel boots:
/// the request reaches the consumer's block, not `wafer-run/web`, which
/// `site_main::default_routes` sends every unclaimed path to. Declared, not
/// patched onto a built runtime, so prepared-plan export and parity checks
/// see it too.
#[wasm_bindgen_test]
async fn a_final_router_override_declared_on_the_builder_takes_effect() {
    crate::database::test_support::fresh_db().await;
    let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
    let reached = Arc::new(AtomicUsize::new(0));

    // The consumer's route ahead of the shipped table.
    let mut routes = vec![serde_json::json!({ "path": WRAPPED_PATH, "block": "test/consumer" })];
    routes.extend(
        impresspress_core::flows::site_main::default_routes()
            .as_array()
            .expect("the shipped table is a list")
            .iter()
            .cloned(),
    );
    let builder = services
        .builder()
        .await
        .expect("a builder")
        .extra_block(
            "test/consumer",
            Arc::new(ConsumerBlock {
                reached: Arc::clone(&reached),
            }),
        )
        .final_block_config("wafer-run/router", serde_json::json!({ "routes": routes }));
    let wafer = services
        .boot(builder, None)
        .await
        .expect("the runtime boots");

    let mut msg = Message::new("http.request");
    msg.set_meta("req.action", "retrieve");
    msg.set_meta("req.resource", WRAPPED_PATH);
    let parts =
        http_codec::collect_http_response(wafer.run("site-main", msg, InputStream::empty()).await)
            .await;

    assert_eq!(
        reached.load(Ordering::SeqCst),
        1,
        "the consumer's route reached its block (status {}, body {:?})",
        parts.status,
        String::from_utf8_lossy(&parts.body),
    );
    assert_eq!(parts.body, WRAPPED_BODY);
}

/// A runtime the funnel booted, with its `wafer-run/auth` block, through
/// [`BrowserServices::boot`] on a fresh database.
async fn booted_runtime() -> wafer_run::Wafer {
    crate::database::test_support::fresh_db().await;
    runtime_over_this_database().await
}

/// A runtime booted over the database as it is, on services of its own: what
/// the next service worker of an install does.
async fn runtime_over_this_database() -> wafer_run::Wafer {
    let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
    let builder = services.builder().await.expect("a builder");
    services
        .boot(builder, None)
        .await
        .expect("the runtime boots")
}

/// A `Weak` on `wafer`'s registered `wafer-run/auth` block. The runtime's
/// context owns every registered block, so anything that keeps a context of
/// this runtime alive keeps that block alive too.
fn auth_block_probe(wafer: &wafer_run::Wafer) -> std::sync::Weak<dyn Block> {
    Arc::downgrade(
        &wafer
            .lookup_block("wafer-run/auth")
            .expect("the auth block is registered")
            .1,
    )
}

/// **A booted runtime is freed when it is dropped.** Until 2026-10
/// `AuthServiceImpl::init` kept its `Init` context in the service the auth
/// block owns: a reference cycle, and no runtime was ever freed. This is the
/// wasm half of `impresspress-server`'s `runtime_drop` test, over the boot
/// funnel the browser shares with native, on the wasm32 build. Of core's
/// feature blocks it has only those this crate's dev-dependency turns on; the
/// native test covers the full block set.
#[wasm_bindgen_test]
async fn a_booted_runtime_is_freed_when_dropped() {
    let wafer = booted_runtime().await;
    let probe = auth_block_probe(&wafer);
    drop(wafer);
    assert!(
        probe.upgrade().is_none(),
        "the auth block outlived its runtime: something keeps a context of it"
    );
}

/// **A runtime swapped out by an activation is freed once its handle goes.**
/// Every dev-sandbox activation `replace_wafer`s, and `impresspress-web`'s
/// `RetainedRuntime` keeps the displaced runtime for one rollback only. When
/// that last handle is dropped the displaced runtime, auth block included,
/// must go with it, or each activation leaks the runtime it replaced.
#[wasm_bindgen_test]
async fn a_runtime_replace_wafer_displaced_is_freed_with_its_last_handle() {
    let first = booted_runtime().await;
    let probe = auth_block_probe(&first);
    // Other tests in this binary may have installed a runtime already.
    if crate::is_initialized() {
        drop(crate::replace_wafer(first).expect("a runtime is installed"));
    } else {
        crate::store_wafer(first).expect("the first runtime installs");
    }

    let second = booted_runtime().await;
    let displaced = crate::replace_wafer(second).expect("a runtime is installed");
    assert!(
        probe.upgrade().is_some(),
        "the displaced runtime lives while its handle does"
    );
    drop(displaced);
    assert!(
        probe.upgrade().is_none(),
        "the displaced runtime's auth block outlived its last handle"
    );
}

/// Configures a bootstrap admin token, as an operator's variable does.
struct BootstrapTokenSeed;

#[wafer_block::wafer_async_trait]
impl AppSeed for BootstrapTokenSeed {
    async fn seed(&self, db: &Arc<dyn DatabaseService>) -> Result<(), String> {
        use impresspress_core::blocks::auth::config;

        impresspress_core::platform_state::variables::seed_if_absent(
            db,
            config::BOOTSTRAP_ADMIN_TOKEN_KEY,
            &"t".repeat(config::BOOTSTRAP_ADMIN_TOKEN_MIN_LEN),
            "Bootstrap admin token",
            "the token the rebuild test provisions with",
            true,
        )
        .await
        .map(|_| ())
    }
}

/// Every `bootstrap_tokens` row, as `(token_hash, expires_at)`.
async fn bootstrap_token_rows(db: &Arc<dyn DatabaseService>) -> Vec<(String, String)> {
    let text = |row: &wafer_core::interfaces::database::service::Record, column: &str| {
        row.data
            .get(column)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("{column} is text: {row:?}"))
            .to_string()
    };
    db.list(
        impresspress_core::blocks::auth::repo::bootstrap_tokens::TABLE,
        &wafer_block::db::ListOptions::default(),
    )
    .await
    .expect("list bootstrap tokens")
    .records
    .iter()
    .map(|row| (text(row, "token_hash"), text(row, "expires_at")))
    .collect()
}

/// **A runtime rebuilt with a bootstrap token configured and no administrator
/// yet boots**, on real sql.js. Every build runs auth's `Init`, and while there
/// is no administrator `Init` runs the token step; the first build installs
/// the token's row and the rebuild finds it and leaves it as it is, expiry
/// included. It used to insert the same `token_hash` again, fail its UNIQUE
/// constraint and fail the rebuild.
#[wasm_bindgen_test]
async fn a_rebuild_with_a_bootstrap_token_configured_boots() {
    let db: Arc<dyn DatabaseService> = Arc::new(crate::database::test_support::fresh_db().await);
    // A browser boot tolerates a failed `Init` (it logs it and keeps the
    // block failed), so each build asks the auth block for its own outcome.
    let build = || async {
        let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
        let builder = services.builder().await.expect("a builder");
        let wafer = services
            .boot(builder, Some(&BootstrapTokenSeed))
            .await
            .expect("the runtime boots");
        if let Err(e) = wafer.init_block("wafer-run/auth").await {
            panic!("auth's Init fails: {e:?}");
        }
        wafer
    };

    drop(build().await);
    let first = bootstrap_token_rows(&db).await;
    assert_eq!(first.len(), 1, "the first build installs the token");

    drop(build().await);
    assert_eq!(
        bootstrap_token_rows(&db).await,
        first,
        "the rebuild leaves the first build's row as it is"
    );
}

/// **A browser build whose shared-variable seed fails does not boot.** A
/// browser build is a provisioning build, so admin's `Init` seeds the shared
/// variables, and a failed seed fails that `Init`. Under `Tolerant` the boot
/// aborts on it, as on a failed seed hook, instead of booting on with the
/// admin block failed for the runtime's lifetime — the surface that would
/// repair the row. The database here refuses one seed insert (a trigger,
/// installed after the pre-build migrations created the table).
#[wasm_bindgen_test]
async fn a_failed_shared_variable_seed_stops_the_boot() {
    let db: Arc<dyn DatabaseService> = Arc::new(crate::database::test_support::fresh_db().await);
    let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
    let builder = services.builder().await.expect("a builder");
    // Test-fixture setup: no typed API installs a trigger.
    db.exec_raw(
        &format!(
            "CREATE TRIGGER refuse_the_app_name BEFORE INSERT ON {} \
             WHEN NEW.key = '{}' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END",
            impresspress_core::platform_state::variables::TABLE,
            impresspress_core::config_vars::APP_NAME_KEY,
        ),
        &[],
    )
    .await
    .expect("install the refusing trigger");

    let error = match services.boot(builder, None).await {
        Ok(_) => panic!("a build whose seed failed must not boot"),
        Err(e) => e.as_string().unwrap_or_default(),
    };
    assert!(
        error.contains(impresspress_core::blocks::admin::ADMIN_BLOCK_ID)
            && error.contains(impresspress_core::config_vars::APP_NAME_KEY),
        "the boot error names admin and the key whose write failed: {error}"
    );
}

/// What every block's pre-build migration pass ([`super::apply_block_migrations`])
/// does with a database file from before the per-file ledger, on real sql.js.
mod pre_ledger_migrations {
    use std::sync::Arc;

    use impresspress_core::{
        blocks::admin::{
            migrations::{BLOCK_SETTINGS_CLEAR_BLESSED_HASH, MIGRATIONS},
            ADMIN_BLOCK_ID,
        },
        migration_helper::{legacy_runner, migration_set_hash, MigrationFile},
        platform_state::{
            applied_migrations::{self, Origin},
            block_settings,
        },
    };
    use wafer_core::interfaces::database::service::DatabaseService;
    use wasm_bindgen::JsValue;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::super::{apply_block_migrations, MIGRATION_REFUSED};
    use crate::database::test_support::fresh_db;

    /// Admin 009 as it first shipped (2026-10-15, `56ab1250`): `ADD COLUMN
    /// blessed_hash` then an `UPDATE` emptying it. A byte-exact copy of the
    /// text main carried, pinned by the history table's fixture.
    const FIRST_009: &str = include_str!(
        "../../../impresspress-core/src/blocks/admin/migrations/history/009_block_settings_clear_blessed_hash.3863a42e.sqlite.sql"
    );

    /// The history entry first seen at `commit`, for admin's SQLite list.
    fn admin_state(commit: &str) -> &'static str {
        impresspress_core::migration_history::admin::SQLITE
            .iter()
            .find(|state| state.first_seen.ends_with(commit))
            .expect("an admin state")
            .list_hash
    }

    /// Record `hash` as `block`'s applied list, as the old runner left it.
    ///
    /// Raw SQL naming only the columns admin's 001 creates (test-fixture
    /// setup): a state from before admin's 003 has no `seed_defaults_hash`,
    /// and a typed write would name it.
    async fn record(db: &Arc<dyn DatabaseService>, block: &str, hash: &str) {
        db.exec_raw(
            &format!(
                "INSERT INTO {} (id, block_name, enabled, current_hash, created_at, updated_at) \
                 VALUES (?, ?, 1, ?, '2026-10-16T00:00:00Z', '2026-10-16T00:00:00Z')",
                block_settings::TABLE
            ),
            &[
                serde_json::json!(format!("bs_{block}")),
                serde_json::json!(block),
                serde_json::json!(hash),
            ],
        )
        .await
        .expect("record the list as the old runner did");
    }

    fn name_of(error: &JsValue) -> Option<String> {
        js_sys::Reflect::get(error, &"name".into())
            .ok()
            .and_then(|name| name.as_string())
    }

    /// **A database file the old runner left on main's 2026-10-15 list
    /// (`0f4bad57`) is adopted, and keeps its rows.** Built with the runner
    /// from before the ledger, from the texts that list carried (today's
    /// 001-008 and the first 009), and recorded as that runner recorded it.
    /// The pass adopts 001-008 from that record, runs today's 009 — the
    /// history marks the first 009 as not applied — and the files after it,
    /// and drops the column, and a grant the database held survives.
    #[wasm_bindgen_test]
    async fn a_pre_ledger_database_file_is_adopted_and_keeps_its_rows() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        // That list ended at 009: today's 001-008, then the first 009.
        let at_009 = MIGRATIONS
            .sqlite
            .iter()
            .position(|(name, _)| *name == BLOCK_SETTINGS_CLEAR_BLESSED_HASH)
            .expect("009 is wired into admin's SQLite list");
        let mut files: Vec<MigrationFile<'static>> = MIGRATIONS.sqlite[..at_009].to_vec();
        files.push((BLOCK_SETTINGS_CLEAR_BLESSED_HASH, FIRST_009));
        let state = admin_state("56ab1250");
        assert_eq!(
            migration_set_hash(&files),
            state,
            "the file is the 0f4bad57 list"
        );
        legacy_runner::apply(&db, &files)
            .await
            .expect("the old runner applies the list");
        record(&db, ADMIN_BLOCK_ID, state).await;
        let mut grant = std::collections::HashMap::new();
        for (column, value) in [
            ("id", "ur_kept"),
            ("user_id", "u1"),
            ("role", "admin"),
            ("assigned_at", "2026-10-16T00:00:00Z"),
            ("assigned_by", ""),
            ("created_at", "2026-10-16T00:00:00Z"),
            ("updated_at", "2026-10-16T00:00:00Z"),
        ] {
            grant.insert(column.to_string(), serde_json::json!(value));
        }
        db.create(impresspress_core::platform_state::user_roles::TABLE, grant)
            .await
            .expect("a grant the database held");

        apply_block_migrations(&db)
            .await
            .unwrap_or_else(|e| panic!("the pass adopts the file: {e:?}"));

        let ledger = applied_migrations::list_for_block_via_service(&db, ADMIN_BLOCK_ID)
            .await
            .expect("read the ledger");
        let mut rows: Vec<(String, Origin, String)> = ledger
            .into_iter()
            .map(|row| (row.file_name, row.origin, row.adopted_from))
            .collect();
        rows.sort();
        let expected: Vec<(String, Origin, String)> = MIGRATIONS
            .sqlite
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                if i < at_009 {
                    (name.to_string(), Origin::Adopted, state.to_string())
                } else {
                    (name.to_string(), Origin::Ran, String::new())
                }
            })
            .collect();
        assert_eq!(rows, expected);
        let columns = db
            .schema_columns(block_settings::TABLE)
            .await
            .expect("introspect block_settings");
        assert!(!columns.iter().any(|c| c == "blessed_hash"), "{columns:?}");
        db.get(
            impresspress_core::platform_state::user_roles::TABLE,
            "ur_kept",
        )
        .await
        .expect("the grant survives");
    }

    /// **A database file from before 2026-07-13 is refused by name, and
    /// nothing is erased.** Its admin record is a list the history table
    /// marks unsupported (its tables were `solobase__*`), so the pass rejects
    /// with an `Error` named [`MIGRATION_REFUSED`] — the name `sw.js` keys its
    /// non-erasing `migration` stage on — and runs and records nothing.
    #[wasm_bindgen_test]
    async fn a_database_file_from_before_2026_07_13_is_refused_by_name() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        // Admin's tables, so the record has a row to live in; the refusal
        // depends on the record alone.
        legacy_runner::apply(&db, &MIGRATIONS.sqlite[..1])
            .await
            .expect("admin's 001");
        let state = admin_state("f5f73c25");
        record(&db, ADMIN_BLOCK_ID, state).await;

        let error = apply_block_migrations(&db)
            .await
            .expect_err("the pass refuses the record");
        assert_eq!(
            name_of(&error).as_deref(),
            Some(MIGRATION_REFUSED),
            "{error:?}"
        );
        let message = js_sys::Reflect::get(&error, &"message".into())
            .ok()
            .and_then(|m| m.as_string())
            .unwrap_or_default();
        assert!(message.contains("cannot be upgraded"), "{message}");
        assert!(message.contains(&state[..8]), "{message}");
        assert!(
            applied_migrations::list_for_block_via_service(&db, ADMIN_BLOCK_ID)
                .await
                .unwrap_or_default()
                .is_empty(),
            "nothing recorded"
        );
        let settings = block_settings::load(&db).await.expect("read the record");
        assert_eq!(
            settings.state(ADMIN_BLOCK_ID).migration.current_hash,
            state,
            "the record stayed"
        );
    }

    /// **The password-reset columns are declared.** After the boot's
    /// pre-build pass over every block's list (auth's 017 included), storing
    /// a reset token, finding the account by it and spending it all succeed
    /// on real sql.js. Without 017 the first write is sql.js's `no such
    /// column`.
    #[wasm_bindgen_test]
    async fn a_reset_token_is_stored_found_and_spent_on_the_migrated_schema() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        apply_block_migrations(&db)
            .await
            .unwrap_or_else(|e| panic!("every block's list applies: {e:?}"));
        use impresspress_core::blocks::auth::repo::users;
        let table = users::TABLE;
        // Test-fixture setup: an account, naming its NOT NULL columns.
        db.exec_raw(
            &format!(
                "INSERT INTO {table} (id, email, display_name, created_at, updated_at) \
                 VALUES ('u1', 'u1@example.com', 'u1', '2026-10-01T00:00:00Z', \
                 '2026-10-01T00:00:00Z')"
            ),
            &[],
        )
        .await
        .expect("seed an account");

        let mut stored = std::collections::HashMap::new();
        stored.insert(users::RESET_TOKEN.to_string(), serde_json::json!("digest"));
        stored.insert(
            users::RESET_TOKEN_EXPIRES.to_string(),
            serde_json::json!("2026-10-01T01:00:00Z"),
        );
        db.update(table, "u1", stored)
            .await
            .expect("a reset token is stored");
        let by_token = |value: &str| {
            vec![wafer_block::db::Filter {
                field: users::RESET_TOKEN.into(),
                operator: wafer_block::db::FilterOp::Equal,
                value: serde_json::json!(value),
            }]
        };
        let found = db
            .list(
                table,
                &wafer_block::db::ListOptions {
                    filters: by_token("digest"),
                    ..Default::default()
                },
            )
            .await
            .expect("the account is found by its token");
        assert_eq!(found.records.len(), 1);
        let mut spent = std::collections::HashMap::new();
        spent.insert(users::RESET_TOKEN.to_string(), serde_json::json!(""));
        spent.insert(
            users::RESET_TOKEN_EXPIRES.to_string(),
            serde_json::json!(""),
        );
        assert_eq!(
            db.update_where_count(table, &by_token("digest"), spent)
                .await
                .expect("the token is spent"),
            1
        );
    }

    /// **A file that fails on the data is not a refusal.** The pass rejects
    /// with a plain error — `sw.js`'s `initialize` stage, the one stage a
    /// build rendered to erase on recovery may erase for — and the failed
    /// file is not recorded. Here admin's 001 meets a `variables` table some
    /// other code created without the column its index names.
    #[wasm_bindgen_test]
    async fn a_file_that_fails_on_the_data_is_an_ordinary_error() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        // Test-fixture setup: a table admin's 001 cannot index.
        db.exec_raw(
            "CREATE TABLE impresspress__admin__variables (other TEXT)",
            &[],
        )
        .await
        .expect("a conflicting table");

        let error = apply_block_migrations(&db)
            .await
            .expect_err("admin's 001 fails");
        assert_ne!(
            name_of(&error).as_deref(),
            Some(MIGRATION_REFUSED),
            "{error:?}"
        );
        let message = error.as_string().unwrap_or_default();
        assert!(message.contains("001_admin_schema"), "{message}");
        assert!(
            applied_migrations::list_for_block_via_service(&db, ADMIN_BLOCK_ID)
                .await
                .unwrap_or_default()
                .is_empty(),
            "the failed file is not recorded"
        );
    }
}

/// The database of a visitor who comes back: the version they had recorded the
/// earlier text of a migration whose statements changed since
/// (`impresspress_core::migration_helper::earlier_texts`).
mod earlier_texts {
    use std::{collections::BTreeMap, sync::Arc};

    use impresspress_core::{
        blocks::all_block_migrations,
        migration_helper::{
            apply_pending_via_service, content_hash, migration_set_hash, MigrationFile,
        },
        platform_state::{
            applied_migrations::{self, AppliedMigration},
            block_settings,
        },
    };
    use wafer_core::interfaces::database::service::DatabaseService;
    use wafer_sql_utils::Backend;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::runtime_over_this_database;
    use crate::database::test_support::fresh_db;

    /// Each changed file as the version before shipped it.
    const EARLIER: [(&str, &str, &str); 2] = [
        (
            "wafer-run/auth",
            "015_api_key_expiry_canonical",
            include_str!(
                "../../../impresspress-core/src/blocks/auth/migrations/history/015_api_key_expiry_canonical.537b64cc.sqlite.sql"
            ),
        ),
        (
            "impresspress/files",
            "006_share_object_id",
            include_str!(
                "../../../impresspress-core/src/blocks/files/migrations/history/006_share_object_id.57ec0ccd.sqlite.sql"
            ),
        ),
    ];

    const TABLES: [&str; 4] = [
        "wafer_run__auth__users",
        "wafer_run__auth__api_keys",
        "impresspress__files__objects",
        "impresspress__files__cloud_shares",
    ];

    /// Every row of [`TABLES`], every column as stored.
    async fn visitors_rows(
        db: &Arc<dyn DatabaseService>,
    ) -> Vec<(&'static str, String, BTreeMap<String, serde_json::Value>)> {
        let mut rows = Vec::new();
        for table in TABLES {
            for record in db
                .query_raw(&format!("SELECT * FROM {table} ORDER BY id"), &[])
                .await
                .unwrap_or_else(|e| panic!("read {table}: {e}"))
            {
                rows.push((table, record.id, record.data.into_iter().collect()));
            }
        }
        rows
    }

    /// The ledger rows of the two blocks.
    async fn ledger(db: &Arc<dyn DatabaseService>) -> Vec<AppliedMigration> {
        let mut rows = Vec::new();
        for (block, _, _) in EARLIER {
            rows.extend(
                applied_migrations::list_for_block_via_service(db, block)
                    .await
                    .expect("read the ledger"),
            );
        }
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows
    }

    /// **A visitor who comes back finds their API key and their share.** The
    /// version they had ran every block's list, two files of it with the
    /// earlier text. This one starts over that database, twice, runs neither
    /// file again and leaves their rows and the record as they were.
    #[wasm_bindgen_test]
    async fn a_database_that_recorded_the_earlier_texts_starts_and_keeps_its_rows() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        for migrations in all_block_migrations() {
            let files: Vec<MigrationFile<'static>> = migrations
                .sqlite
                .iter()
                .map(|&(name, sql)| {
                    let earlier = EARLIER
                        .iter()
                        .find(|(block, file, _)| *block == migrations.block && *file == name);
                    (name, earlier.map_or(sql, |(_, _, text)| *text))
                })
                .collect();
            apply_pending_via_service(&db, Backend::Sqlite, migrations.block, &files, &[])
                .await
                .unwrap_or_else(|e| panic!("the version before applies its lists: {e}"));
        }
        // Test-fixture setup: what the visitor made with that version.
        for statement in [
            "INSERT INTO wafer_run__auth__users (id, email, display_name, created_at, updated_at) \
             VALUES ('visitor', 'visitor@example.com', 'Visitor', '2026-12-23T00:00:00Z', \
             '2026-12-23T00:00:00Z')",
            "INSERT INTO wafer_run__auth__api_keys \
             (id, user_id, name, key_hash, key_prefix, created_at, updated_at, expires_at) \
             VALUES ('key', 'visitor', 'My key', 'digest', 'sb_1', '2026-12-23T00:00:00Z', \
             '2026-12-23T00:00:00Z', '2099-01-01T00:00:00Z')",
            "INSERT INTO impresspress__files__objects (id, bucket, key, created_at, updated_at) \
             VALUES ('object', 'photos', 'a.png', '2026-12-23T00:00:00Z', '2026-12-23T00:00:00Z')",
            "INSERT INTO impresspress__files__cloud_shares \
             (id, token, bucket, key, object_id, created_at, updated_at) \
             VALUES ('share', 'token', 'photos', 'a.png', 'object', '2026-12-23T00:00:00Z', \
             '2026-12-23T00:00:00Z')",
        ] {
            db.exec_raw(statement, &[]).await.expect("a visitor's row");
        }
        let recorded = ledger(&db).await;
        for (block, file, text) in EARLIER {
            assert!(
                recorded.iter().any(|row| row.block_name == block
                    && row.file_name == file
                    && row.content_sha256 == content_hash(text)),
                "{file} is recorded with its earlier text"
            );
        }
        let rows = visitors_rows(&db).await;
        assert_eq!(rows.len(), 4);

        for start in ["first", "second"] {
            runtime_over_this_database().await;
            assert_eq!(visitors_rows(&db).await, rows, "after the {start} start");
            assert_eq!(ledger(&db).await, recorded, "after the {start} start");
        }
        let settings = block_settings::load(&db).await.expect("read the records");
        for migrations in all_block_migrations() {
            assert_eq!(
                settings.state(migrations.block).migration.current_hash,
                migration_set_hash(migrations.sqlite),
                "{} is up to date",
                migrations.block
            );
        }
    }
}

/// Admin's `010_default_roles` on real sql.js, through the browser's
/// pre-build pass ([`super::apply_block_migrations`]), as a browser install
/// runs it. The rest of its proof (a table with any role gets nothing, the
/// stamps' ordering) is `impresspress-core`'s
/// `test_support::admin_default_roles`, on SQLite and PostgreSQL.
mod admin_default_roles {
    use std::sync::Arc;

    use wafer_core::interfaces::database::service::DatabaseService;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::super::apply_block_migrations;
    use crate::database::test_support::fresh_db;

    const TABLE: &str = "impresspress__admin__roles";

    /// Every role as `(id, name, description, permissions, is_system,
    /// updated_at)`, by id.
    async fn roles(
        db: &Arc<dyn DatabaseService>,
    ) -> Vec<(String, String, String, String, i64, String)> {
        let text = |row: &wafer_core::interfaces::database::service::Record, column: &str| {
            row.data
                .get(column)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("{column} is text: {row:?}"))
                .to_string()
        };
        let mut rows: Vec<_> = db
            .list(TABLE, &wafer_block::db::ListOptions::default())
            .await
            .expect("list roles")
            .records
            .iter()
            .map(|row| {
                (
                    text(row, "id"),
                    text(row, "name"),
                    text(row, "description"),
                    text(row, "permissions"),
                    row.data
                        .get("is_system")
                        .and_then(serde_json::Value::as_i64)
                        .expect("is_system is an integer"),
                    text(row, "updated_at"),
                )
            })
            .collect();
        rows.sort();
        rows
    }

    /// **A fresh browser install holds the two system roles, once.** Both
    /// are `is_system` with no permissions, stamped in the executor's
    /// `+00:00` form; a second pass runs nothing, and once every role is
    /// deleted a further pass seeds nothing.
    #[wasm_bindgen_test]
    async fn a_fresh_install_seeds_the_system_roles_once() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        apply_block_migrations(&db)
            .await
            .unwrap_or_else(|e| panic!("every block's list applies: {e:?}"));

        let seeded = roles(&db).await;
        let shape: Vec<_> = seeded
            .iter()
            .map(|(id, name, description, permissions, is_system, _)| {
                (
                    id.as_str(),
                    name.as_str(),
                    description.as_str(),
                    permissions.as_str(),
                    *is_system,
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (
                    "seed-admin",
                    "admin",
                    "Full access to all resources",
                    "[]",
                    1
                ),
                ("seed-user", "user", "Standard user access", "[]", 1),
            ]
        );
        for (id, .., stamp) in &seeded {
            assert!(
                stamp.len() == 25 && stamp.ends_with("+00:00"),
                "{id} is stamped {stamp:?}, not `YYYY-MM-DDTHH:MM:SS+00:00`"
            );
        }

        apply_block_migrations(&db).await.expect("the second pass");
        assert_eq!(roles(&db).await, seeded, "a second pass runs nothing");

        for id in ["seed-admin", "seed-user"] {
            db.delete(TABLE, id).await.expect("delete a system role");
        }
        apply_block_migrations(&db).await.expect("the third pass");
        assert!(
            roles(&db).await.is_empty(),
            "deleting every role is final once 010 has run"
        );
    }
}

/// Legalpages' `003_default_documents` and `004_remove_placeholder_documents`
/// on real sql.js, through the browser's pre-build pass
/// ([`super::apply_block_migrations`]), as a browser install runs it. The rest
/// of their proof (which rows an upgrade removes and which it keeps) is
/// `impresspress-core`'s `test_support::legalpages_default_documents`, on
/// SQLite and PostgreSQL.
mod legalpages_default_documents {
    use std::sync::Arc;

    use impresspress_core::platform_state::applied_migrations;
    use wafer_core::interfaces::database::service::DatabaseService;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::super::apply_block_migrations;
    use crate::database::test_support::fresh_db;

    /// **A fresh browser install holds no legal document**, after the first
    /// pass and after a second, which runs nothing. The ledger records both
    /// files, so the table is empty because 004 removed what 003 seeded.
    #[wasm_bindgen_test]
    async fn a_fresh_install_holds_no_document() {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        for pass in ["first", "second"] {
            apply_block_migrations(&db)
                .await
                .unwrap_or_else(|e| panic!("the {pass} pass applies: {e:?}"));
            let held = db
                .list(
                    "impresspress__legalpages__documents",
                    &wafer_block::db::ListOptions::default(),
                )
                .await
                .expect("list documents")
                .records;
            assert!(held.is_empty(), "after the {pass} pass: {held:?}");
        }
        let recorded: Vec<String> =
            applied_migrations::list_for_block_via_service(&db, "impresspress/legalpages")
                .await
                .expect("read the ledger")
                .into_iter()
                .map(|row| row.file_name)
                .collect();
        for file in ["003_default_documents", "004_remove_placeholder_documents"] {
            assert!(
                recorded.iter().any(|name| name == file),
                "{file} is not recorded: {recorded:?}"
            );
        }
    }
}
