//! Integration tests for `impresspress_core::builder::boot` over a real,
//! file-backed SQLite `DatabaseService`, built through the same
//! `impresspress_server::build_native_runtime` the binary uses.
//!
//! `boot` is the one post-`build()` lifecycle for every target; these tests
//! drive it under [`InitPolicy::Reported`], the policy `/_deploy/init` uses,
//! because that is the one that captures per-block outcomes into a
//! [`BootReport`] a test can read. The ordering it exercises end to end is the
//! invariant one: grants → seal → `init_block(admin)` → seed hook (a no-op on
//! native, which seeds pre-wafer) → every other registered block → the WRAP
//! grants into the storage block.
//!
//! The first test then rebuilds a second runtime over the *same* sqlite file
//! (matching a redeploy) and asserts the block-settings hash-gate makes the
//! second `boot` an all-ok no-op.

use std::{collections::HashMap, path::Path, sync::Arc};

use impresspress_core::{
    builder::{boot, BootHooks, GrantSource, InitPolicy, SeedError},
    config_vars::{
        ALLOW_SIGNUP_KEY, APP_NAME_KEY, DEFAULT_APP_NAME, FRONTEND_URL_KEY, HAS_LANDING_PAGE_KEY,
    },
    crypto::JwtSecret,
    platform_state::variables,
    test_support::{
        migration_history::build_admin_before_edit_tracking, CapturedEvent, CapturedEvents,
    },
};
use impresspress_native::InfraConfig;
use impresspress_server::{build_native_runtime, AppHooks, NativeBootHooks};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_run::{InputStream, Message, Wafer};

/// The reason native passes [`GrantSource::PreInstalled`]: `build_native_runtime`
/// reads the admin-created rows out of the platform database and hands them to
/// `ImpresspressBuilder::wrap_grants` before `build()`, because native seeds and
/// reads everything pre-wafer. Spelled once here so every call below states the
/// same thing the binary states.
const NATIVE_GRANTS: GrantSource<'static> = GrantSource::PreInstalled(
    "build_native_runtime loads them from the platform database into \
     ImpresspressBuilder::wrap_grants before build()",
);

/// The infra config `run()` would read from the environment, pointed at
/// the test's temp paths. `listen` is unused here: `boot` never binds.
fn infra_for(db_path: &Path, storage_root: &Path) -> InfraConfig {
    InfraConfig {
        listen: "127.0.0.1:0".to_string(),
        db_type: wafer_sql_utils::Backend::Sqlite,
        db_path: db_path
            .to_str()
            .expect("db path is valid utf-8")
            .to_string(),
        db_url: None,
        storage_type: "local".to_string(),
        storage_root: storage_root
            .to_str()
            .expect("storage root is valid utf-8")
            .to_string(),
        model_cache_dir: "data/models".to_string(),
        listener: Default::default(),
    }
}

/// Build one WAFER runtime over the sqlite file at `db_path` through the
/// binary's own `build_native_runtime` (no process-env vars to seed in this
/// harness; auto-generated secrets, including the JWT secret, are still
/// seeded). Returns the built-but-not-yet-inited `Wafer` and the
/// `DatabaseService` handle so the test can inspect `block_settings` rows
/// directly afterwards.
async fn build_runtime(db_path: &Path, storage_root: &Path) -> (Wafer, Arc<dyn DatabaseService>) {
    build_runtime_with_env(db_path, storage_root, &HashMap::new()).await
}

/// [`build_runtime`] with an explicit app environment, the map `run()` builds
/// with `collect_app_env_vars()`. Passed as an argument rather than exported
/// into the process environment: env mutation is `unsafe` in Rust 2024 and
/// races every other test in the binary.
async fn build_runtime_with_env(
    db_path: &Path,
    storage_root: &Path,
    app_env: &HashMap<String, String>,
) -> (Wafer, Arc<dyn DatabaseService>) {
    let infra = infra_for(db_path, storage_root);
    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");

    let wafer = build_native_runtime(
        &infra,
        database.clone(),
        app_env,
        Default::default(),
        AppHooks::none(),
    )
    .await
    .expect("build impresspress runtime");

    (wafer, database)
}

#[tokio::test]
async fn boot_first_run_ok_and_second_run_idempotent() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("boot_lifecycle_test.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    // --- First run: fresh DB, everything must init ok. ---
    let (mut wafer, db) = build_runtime(&db_path, &storage_root).await;
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("seal");

    assert!(report.ok, "first boot must succeed: {report:?}");
    assert!(report.sealed);
    assert!(
        report
            .blocks
            .iter()
            .any(|b| b.block == impresspress_core::blocks::admin::ADMIN_BLOCK_ID && b.ok),
        "admin block must be present and ok: {:?}",
        report.blocks
    );
    // More than just admin got initialized (the default feature set
    // registers several other feature blocks).
    assert!(
        report.blocks.len() > 1,
        "expected more than admin to be initialized: {:?}",
        report.blocks
    );

    // --- Stamp format: block_settings rows carry a 64-hex current_hash, and no blessed_hash. ---
    let opts = wafer_block::db::ListOptions {
        limit: Some(10_000),
        skip_count: true,
        ..Default::default()
    };
    let rows = db
        .list(
            impresspress_core::platform_state::block_settings::TABLE,
            &opts,
        )
        .await
        .expect("list block_settings")
        .records;
    let admin_row = rows
        .iter()
        .find(|r| {
            r.data["block_name"]
                == serde_json::json!(impresspress_core::blocks::admin::ADMIN_BLOCK_ID)
        })
        .expect("admin row stamped");
    let cur = admin_row.data["current_hash"]
        .as_str()
        .expect("current_hash is a string");
    assert_eq!(cur.len(), 64, "raw sha256 hex, got: {cur}");
    assert!(
        cur.chars().all(|c| c.is_ascii_hexdigit()),
        "current_hash must be hex: {cur}"
    );
    // Admin's 009 retires `blessed_hash`: whichever 001 built the table, no
    // database keeps the column (the 009 note in admin's `migrations/mod.rs`).
    assert!(
        admin_row.data.get("blessed_hash").is_none(),
        "block_settings has no blessed_hash column: {:?}",
        admin_row.data
    );

    // --- Idempotency: second run over the same DB, via a REBUILT runtime, is all-ok. ---
    let (mut wafer2, _db2) = build_runtime(&db_path, &storage_root).await;
    let report2 = boot(
        &mut wafer2,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("seal 2");

    assert!(report2.ok, "second boot must be a clean no-op: {report2:?}");
    assert!(
        report2
            .blocks
            .iter()
            .any(|b| b.block == impresspress_core::blocks::admin::ADMIN_BLOCK_ID && b.ok),
        "admin block must be ok on second run too: {:?}",
        report2.blocks
    );
}

/// `BootHooks` whose seed step always fails, to exercise
/// [`InitPolicy::Reported`]'s capture-and-continue contract: a failing hook
/// must NOT abort the funnel (still `Ok(report)`), and every other block must
/// still get initialized.
struct FailingBootHooks;

#[wafer_block::wafer_async_trait]
impl BootHooks for FailingBootHooks {
    async fn seed_after_admin_init(&self, _wafer: &mut Wafer) -> Result<(), SeedError> {
        Err(SeedError::Fault("boom".to_string()))
    }
}

#[tokio::test]
async fn reported_boot_captures_a_seed_failure_without_aborting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("boot_seed_failure_test.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let (mut wafer, _db) = build_runtime(&db_path, &storage_root).await;
    let report = boot(
        &mut wafer,
        &FailingBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("a Reported boot must still return Ok when the seed hook errors");

    assert!(
        !report.ok,
        "overall report must be not-ok when the seed hook fails: {report:?}"
    );
    assert!(
        !report.seed.ok,
        "seed step outcome must be not-ok: {:?}",
        report.seed
    );
    assert_eq!(report.seed.error.as_deref(), Some("boom"));

    // Seed failure must not prevent the rest of the funnel: blocks still
    // get initialized.
    assert!(
        !report.blocks.is_empty(),
        "blocks must still be initialized after a seed failure: {:?}",
        report.blocks
    );
    assert!(
        report.blocks.iter().all(|b| b.ok),
        "every block must still init ok despite the seed failure: {:?}",
        report.blocks
    );
}

/// The same seed failure under the browser's `Tolerant` policy is fatal
/// instead: only `/_deploy/init`, whose product is the report, keeps going.
/// (`Serving`, the request path's, needs an `InitWait::Refuse` runtime, which
/// a native build is not; its seed-failure case is
/// `builder::boot::tests::seed_failure_is_fatal_except_under_reported`.)
#[tokio::test]
async fn a_seed_failure_aborts_a_tolerant_boot() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("boot_seed_fatal_test.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let (mut wafer, _db) = build_runtime(&db_path, &storage_root).await;
    let error = boot(
        &mut wafer,
        &FailingBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Tolerant,
    )
    .await
    .expect_err("a seed failure must abort a Tolerant boot");
    assert!(error.to_string().contains("boom"), "{error}");
}

/// The real SQLite service, refusing one typed write: the `variables` row
/// for [`REFUSED_SEED_KEY`]. Every other operation is the inner service's.
struct RefusesOneSeedWrite {
    inner: Arc<dyn DatabaseService>,
}

/// A shared variable with a non-empty default, so admin's settings seed
/// inserts its row on a fresh database, and a native boot with no process
/// environment stores nothing for it before `Init`.
const REFUSED_SEED_KEY: &str = impresspress_core::config_vars::APP_NAME_KEY;

impl RefusesOneSeedWrite {
    fn inner_service(&self) -> &dyn DatabaseService {
        self.inner.as_ref()
    }
}

wafer_core::forward_database_service! {
    impl DatabaseService for RefusesOneSeedWrite {
        forward_to inner_service();

        ops {
            get: forward,
            list: forward,
            create: custom,
            create_many: forward,
            update: forward,
            delete: forward,
            count: forward,
            sum: forward,
            query_raw: forward,
            exec_raw: forward,
            exec_raw_transaction: forward,
            delete_where: forward,
            delete_where_count: forward,
            take_where: forward,
            update_where: forward,
            update_where_count: forward,
            increment_field_where: forward,
            upsert: forward,
            aggregate: forward,
            batch: forward,
            insert_guarded: forward,
            update_guarded: forward,
            ensure_schema_table: forward,
            ensure_schema_tables: forward,
            schema_table_exists: forward,
            schema_columns: forward,
            schema_drop_table: forward,
            schema_add_column: forward,
            catalog_tables: forward,
            catalog_columns: forward,
            catalog_row_count: forward,
        }

        async fn create(
            &self,
            collection: &str,
            data: HashMap<String, serde_json::Value>,
        ) -> Result<
            wafer_core::interfaces::database::service::Record,
            wafer_core::interfaces::database::service::DatabaseError,
        > {
            if collection == impresspress_core::platform_state::variables::TABLE
                && data.get("key").and_then(serde_json::Value::as_str) == Some(REFUSED_SEED_KEY)
            {
                return Err(
                    wafer_core::interfaces::database::service::DatabaseError::Internal(
                        "injected seed write failure".to_string(),
                    ),
                );
            }
            self.inner.create(collection, data).await
        }
    }
}

/// A shared-variable seed write that fails fails admin's `Init`, so a
/// `Reported` boot — the deploy funnel's report, and the native boot that
/// refuses to start on a not-ok report — names it, so a deploy is never
/// promoted with a shared-variable row missing.
#[tokio::test]
async fn a_failed_shared_variable_seed_fails_a_reported_boot() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("boot_seed_write_failure.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let infra = infra_for(&db_path, &storage_root);
    let sqlite = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    let database: Arc<dyn DatabaseService> = Arc::new(RefusesOneSeedWrite { inner: sqlite });
    let mut wafer = build_native_runtime(
        &infra,
        database,
        &HashMap::new(),
        Default::default(),
        AppHooks::none(),
    )
    .await
    .expect("build impresspress runtime");
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("a Reported boot returns its report");

    assert!(!report.ok, "a failed seed write fails the boot: {report:?}");
    let admin = report
        .blocks
        .iter()
        .find(|b| b.block == impresspress_core::blocks::admin::ADMIN_BLOCK_ID)
        .expect("admin is reported");
    assert!(!admin.ok, "admin's Init carries the failure: {admin:?}");
    let error = admin.error.as_deref().unwrap_or_default();
    assert!(
        error.contains(REFUSED_SEED_KEY),
        "the failure names the key whose write failed: {error}"
    );
}

/// A builder carrying the six services `build()` requires, over the sqlite
/// file at `db_path` and the local storage at `storage_root`: what the
/// prepared-plan tests build both the runtime that exports a plan and the one
/// that hydrates it from, and what the deployment-grant test builds with.
async fn serviced_builder(
    db_path: &Path,
    storage_root: &Path,
) -> impresspress_core::builder::ImpresspressBuilder {
    let infra = infra_for(db_path, storage_root);
    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    let storage = impresspress_native::make_storage_service("local", &infra.storage_root)
        .await
        .expect("construct local storage service");

    let (builder, ()) = impresspress_core::builder::RuntimeConfig::new()
        .install(
            impresspress_core::builder::ImpresspressBuilder::new()
                .database(database, wafer_sql_utils::Backend::Sqlite)
                .storage(storage),
            |map| {
                (
                    impresspress_core::builder::fill_config_service(
                        Arc::new(wafer_core::service_blocks::config::EnvConfigService::new()),
                        map,
                    ),
                    (),
                )
            },
        )
        .expect("install the config surfaces");
    let jwt_secret = JwtSecret::new("serviced-builder-test-jwt-secret-value".to_string())
        .expect("the secret is long enough");
    builder
        .crypto(
            impresspress_native::make_jwt_crypto_service(
                jwt_secret.expose().to_string(),
                Default::default(),
            )
            .expect("jwt crypto service"),
        )
        .jwt_secret(jwt_secret)
        .network(impresspress_native::make_fetch_network_service())
        .logger(impresspress_native::make_tracing_logger())
}

/// The Cloudflare prepared-hydration path passes `GrantSource::PreInstalled`
/// because `ImpresspressBuilder::apply_prepared_plan` has already installed the
/// plan's grants — this pins that the claim is true through `build()` and
/// `seal()`, on the only runtime a host test can actually build.
///
/// `boot` cannot check this for the caller: after `seal()` a grant cannot be
/// added at all, so a prepared path that dropped its grants would seal a
/// runtime whose storage block enforces nothing across blocks, and every
/// cross-block read would start refusing. The `PreInstalled` variant is a
/// claim; this is the test that the claim holds.
#[tokio::test]
async fn a_prepared_plans_grants_reach_the_sealed_runtime() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("prepared_grants_test.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let grant = wafer_run::ResourceGrant::read_write(
        "impresspress/files",
        "impresspress__admin__variables",
    );

    // Export a plan carrying one deployment grant, exactly the way
    // `/_deploy/init` does after seeding (`publish_wrap_grants`).
    let (_source, exporter) = serviced_builder(&tmp.path().join("source.sqlite3"), &storage_root)
        .await
        .build_with_plan_exporter()
        .expect("prepared plan exporter");
    exporter
        .publish_wrap_grants(std::slice::from_ref(&grant))
        .expect("publish wrap grants");
    let build_sha = format!("sha256:{}", "b".repeat(64));
    let lock = impresspress_core::prepared_plan::WaferLockIdentity::absent();
    let assets = impresspress_core::prepared_plan::PreparedReleaseAssets::absent();
    let plan = exporter
        .prepare_runtime_plan("app", build_sha.clone(), lock.clone(), assets.clone())
        .expect("prepare runtime plan");
    assert_eq!(plan.structure.deployment_wrap_grants.len(), 1);

    // Hydrate a real runtime from it, then boot it the way the prepared
    // Cloudflare path does.
    let builder = serviced_builder(&db_path, &storage_root)
        .await
        .apply_prepared_plan(&plan, "app", &build_sha, &lock, &assets)
        .expect("apply prepared plan");

    let mut wafer = builder.build().expect("build impresspress runtime");
    boot(
        &mut wafer,
        &NativeBootHooks,
        GrantSource::PreInstalled(
            "ImpresspressBuilder::apply_prepared_plan installs the verified \
             plan's wrap_grants and deployment_wrap_grants before build()",
        ),
        InitPolicy::Reported,
    )
    .await
    .expect("boot the hydrated runtime");

    let rendered = format!("{:?}", wafer.wrap_grants());
    assert!(
        rendered.contains("impresspress__admin__variables"),
        "the plan's grant must be registered before seal: {rendered}"
    );
}

/// A deployment grant the runtime refuses to install fails the build, loudly.
/// `Wafer::add_wrap_grants` rejects the whole set when one grant fails
/// `ResourceGrant::check_shape` and installs none of it, so a build that
/// carried on would seal a runtime missing every deployment grant.
#[tokio::test]
async fn a_malformed_deployment_grant_fails_the_build() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("malformed_grant_test.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let builder = serviced_builder(&db_path, &storage_root)
        .await
        // An append-only grant is a database-collection grant; typed
        // Storage it is one the runtime will not install.
        .wrap_grants(vec![
            wafer_run::ResourceGrant::read("impresspress/files", "impresspress__admin__variables"),
            wafer_run::ResourceGrant::append("impresspress/files", "impresspress/admin/exports")
                .typed(wafer_run::ResourceType::Storage),
        ]);

    let Err(error) = builder.build() else {
        panic!("a build carrying a malformed deployment grant must fail");
    };
    assert!(error.to_string().contains("append"), "{error}");
}

/// Native fills both config surfaces from one `RuntimeConfig`, so anything the
/// async `ConfigService` carries is readable synchronously through
/// `ctx.config_get` as well. Before `RuntimeConfig` these were two literals in
/// `build_native_runtime` held together by a comment.
#[tokio::test]
async fn the_native_build_fills_the_synchronous_config_surface() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("native_config_surfaces.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    let (wafer, _db) = build_runtime(&db_path, &storage_root).await;
    let snapshot: &HashMap<String, String> = wafer.config_snapshot();

    assert!(
        snapshot.contains_key(impresspress_core::features::BLOCK_SETTINGS_CONFIG_KEY),
        "block settings must reach the synchronous surface: {:?}",
        snapshot.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        snapshot
            .get(impresspress_core::migration_helper::RUN_MIGRATIONS_KEY)
            .map(String::as_str),
        Some("1"),
        "a native runtime applies pending migrations at every boot",
    );
    // The JWT secret is seeded pre-wafer by `build_native_runtime` and is one
    // of the variables it fans into both surfaces.
    assert!(
        snapshot.contains_key(impresspress_core::blocks::auth::JWT_SECRET_KEY),
        "seeded variables must reach the synchronous surface: {:?}",
        snapshot.keys().collect::<Vec<_>>()
    );
    // The marker that says this target boots from a process environment.
    //
    // Native is the ONLY publisher — the key fails closed, so nothing catches a
    // build that stops publishing it except an assertion here. Without it the
    // admin Variables page renders no "Reset to environment" control, and the
    // boot WARN that names that control is pointing at nothing: exactly the
    // defect this branch shipped the markup to fix, reintroduced silently.
    assert_eq!(
        snapshot
            .get(impresspress_core::platform_state::variables::HAS_PROCESS_ENV_CONFIG_KEY)
            .map(String::as_str),
        Some("1"),
        "the native build must declare that it has a process environment: {:?}",
        snapshot.keys().collect::<Vec<_>>()
    );
}

/// The server takes its token secret from the `variables` table and checks it
/// before it builds anything: a stored value that is too short stops the
/// start, and the error names the key and what it needs.
#[tokio::test]
async fn a_short_jwt_secret_stops_the_native_build() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("short_jwt_secret.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    // The first build seeds a secret; the row is then given a short one.
    let (first, db) = build_runtime(&db_path, &storage_root).await;
    drop(first);
    impresspress_core::platform_state::variables::set(
        &db,
        impresspress_core::blocks::auth::JWT_SECRET_KEY,
        "0123456789",
        "JWT signing secret",
        "",
        None,
    )
    .await
    .expect("store the short secret");

    let Err(error) = build_native_runtime(
        &infra_for(&db_path, &storage_root),
        db,
        &HashMap::new(),
        Default::default(),
        AppHooks::none(),
    )
    .await
    else {
        panic!("a server with a short token secret must not start");
    };
    assert_eq!(
        error.to_string(),
        "WAFER_RUN__AUTH__JWT_SECRET is missing or too short (10 bytes, need at least 32)"
    );
}

/// The 2026-09-10 live-server finding, end to end over the binary's own boot
/// path: an operator sets `WAFER_RUN_SHARED__APP_NAME` on a deployment whose
/// database already exists, and the value they set must be the one that boots.
///
/// It used to be discarded from the second boot on — env vars were seeded with
/// `INSERT OR IGNORE`, so they only ever landed on a virgin database. This
/// drives two boots over the *same* sqlite file with two different values to
/// cover exactly that, and hands the environment to `build_native_runtime`,
/// which shapes the seed batch with `filter_to_declared_keys` as it does in
/// production.
///
/// Both boots here have a setting. A first start without any, an
/// administrator's edit in between and a database from before edit tracking are
/// the tests after this one.
///
/// The `IMPRESSPRESS_DEPLOY_TOKEN` assertion below pins that FILTER, not
/// `seed_and_load`'s own `is_runtime_owned_key` guard: an infrastructure key
/// carries no `__`, so `collect_app_env_vars` and `filter_to_declared_keys`
/// both drop it long before the seeder runs, and this assertion would pass
/// with that guard deleted. The guard's own coverage is a unit test in
/// `platform_state::variables`, which is the only place able to reach it.
#[tokio::test]
async fn a_process_env_var_wins_over_the_row_a_previous_boot_stored() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("env_precedence.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    const KEY: &str = "WAFER_RUN_SHARED__APP_NAME";

    // The operator's environment, as `build_native_runtime` receives it.
    let environment = |app_name: &str| {
        HashMap::from([
            (KEY.to_string(), app_name.to_string()),
            // Infrastructure: never a variables-table row.
            (
                impresspress_core::config_vars::DEPLOY_TOKEN_KEY.to_string(),
                "deploy-token".to_string(),
            ),
        ])
    };

    // --- First boot: fresh database, the operator's value lands. ---
    let (mut wafer, db) =
        build_runtime_with_env(&db_path, &storage_root, &environment("First")).await;
    boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("first boot");
    assert_eq!(stored(&db, KEY).await.as_deref(), Some("First"));

    // --- Second boot over the same file with a changed environment. ---
    let (mut wafer2, db2) =
        build_runtime_with_env(&db_path, &storage_root, &environment("Second")).await;
    boot(
        &mut wafer2,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("second boot");

    assert_eq!(
        stored(&db2, KEY).await.as_deref(),
        Some("Second"),
        "the environment an operator set for THIS boot has to be the one in effect"
    );
    assert_eq!(
        stored(&db2, impresspress_core::config_vars::DEPLOY_TOKEN_KEY).await,
        None,
        "`filter_to_declared_keys` must keep an infrastructure key out of the batch"
    );
}

/// The database among the files of a site that is started more than once.
fn database_of(files: &tempfile::TempDir) -> std::path::PathBuf {
    files.path().join("site.sqlite3")
}

/// Start the site whose files are in `files`, with `settings` as its app
/// environment: the runtime, its database, and what the start logged.
async fn start(
    files: &tempfile::TempDir,
    settings: &[(&str, &str)],
) -> (Wafer, Arc<dyn DatabaseService>, Vec<CapturedEvent>) {
    let storage_root = files.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let environment = settings
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    let log = CapturedEvents::install();
    let (mut wafer, db) =
        build_runtime_with_env(&database_of(files), &storage_root, &environment).await;
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("seal");
    assert!(report.ok, "{report:?}");
    (wafer, db, log.events())
}

/// The lines of `log` about any of `settings`, as level, setting and message.
fn about<'a>(
    log: &'a [CapturedEvent],
    settings: &[(&str, &str)],
) -> Vec<(tracing::Level, &'a str, &'a str)> {
    log.iter()
        .filter_map(|line| {
            let key = line.fields.get("key")?.as_str();
            let ours = settings.iter().any(|(setting, _)| *setting == key);
            ours.then(|| (line.level, key, line.fields["message"].as_str()))
        })
        .collect()
}

/// Whoever tries the program starts it without a setting first. What they set
/// afterwards counts at the next start, and another value at the one after
/// that. The log says that a setting no longer has its default, and warns once
/// it is a value of theirs that is replaced.
#[tokio::test]
async fn a_setting_given_after_the_first_start_counts() {
    let files = tempfile::tempdir().expect("tempdir");
    let (_, db, _) = start(&files, &[]).await;
    for (key, default) in [
        (APP_NAME_KEY, Some(DEFAULT_APP_NAME)),
        (HAS_LANDING_PAGE_KEY, Some("false")),
        // Has no default, so nothing is stored for it.
        (FRONTEND_URL_KEY, None),
    ] {
        assert_eq!(stored(&db, key).await.as_deref(), default, "{key}");
    }

    for (settings, level, said, times) in [
        (
            [
                (APP_NAME_KEY, "Shop"),
                (HAS_LANDING_PAGE_KEY, "true"),
                (FRONTEND_URL_KEY, "https://shop.example"),
            ],
            tracing::Level::INFO,
            "instead of its default",
            2,
        ),
        (
            [
                (APP_NAME_KEY, "Another shop"),
                (HAS_LANDING_PAGE_KEY, "false"),
                (FRONTEND_URL_KEY, "https://another.example"),
            ],
            tracing::Level::WARN,
            "replaced a previously seeded value",
            3,
        ),
    ] {
        let (_, db, log) = start(&files, &settings).await;
        for (key, value) in settings {
            assert_eq!(stored(&db, key).await.as_deref(), Some(value), "{key}");
        }
        let lines = about(&log, &settings);
        assert_eq!(lines.len(), times, "{lines:#?}");
        for (logged_at, _, message) in &lines {
            assert_eq!(*logged_at, level, "{lines:#?}");
            assert!(message.contains(said), "{lines:#?}");
        }
        let record = stored(&db, variables::ENV_PRECEDENCE_TRANSITION_KEY).await;
        assert_eq!(record, None, "a new database needs no transition");
    }
}

/// The password for the first administrator is used once and not kept: the
/// start that has it creates the administrator, and no start stores it, also
/// with the line still there. The value an earlier version stored still sets
/// one up, and goes at the next start.
#[tokio::test]
async fn the_first_administrator_s_password_is_used_once_and_not_kept() {
    use impresspress_core::{
        blocks::auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        platform_state::user_roles::admin_exists_via_service,
    };

    const PASSWORD: &str = "correct-horse-battery";
    let environment = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "root@example.com"),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD),
    ];

    let files = tempfile::tempdir().expect("tempdir");
    for _ in 0..2 {
        let (_, db, _) = start(&files, &environment).await;
        assert!(admin_exists_via_service(&db).await.expect("grants"));
        assert_eq!(stored(&db, BOOTSTRAP_ADMIN_PASSWORD_KEY).await, None);
    }

    let files = tempfile::tempdir().expect("tempdir");
    let (_, db, _) = start(&files, &[]).await;
    assert!(!admin_exists_via_service(&db).await.expect("grants"));
    for (key, value) in environment {
        variables::set(&db, key, value, "", "", None)
            .await
            .expect("store what an earlier version did");
    }
    for kept in [Some(PASSWORD), None] {
        let (_, db, _) = start(&files, &[]).await;
        assert!(admin_exists_via_service(&db).await.expect("grants"));
        assert_eq!(
            stored(&db, BOOTSTRAP_ADMIN_PASSWORD_KEY).await.as_deref(),
            kept
        );
    }
}

/// What an administrator changes between two starts stays, and the log says
/// that the environment does not set it. What they left alone is the
/// environment's.
#[tokio::test]
async fn an_administrators_edit_outranks_a_setting_given_afterwards() {
    let files = tempfile::tempdir().expect("tempdir");
    let (wafer, _, _) = start(&files, &[]).await;
    let mut edit = Message::new("http.request");
    edit.set_meta("req.action", "update");
    edit.set_meta(
        "req.resource",
        format!("/b/admin/api/settings/{APP_NAME_KEY}"),
    );
    edit.set_meta("auth.user_id", "admin_1");
    edit.set_meta("auth.user_roles", "admin");
    let name = br#"{"value": "Edited"}"#.to_vec();
    let out = wafer
        .run_block("impresspress/admin", edit, InputStream::from_bytes(name))
        .await;
    let answer = wafer_block::http_codec::collect_http_response(out).await;
    let body = String::from_utf8_lossy(&answer.body);
    assert_eq!(answer.status, 200, "{body}");
    drop(wafer);

    let settings = [(APP_NAME_KEY, "Shop"), (HAS_LANDING_PAGE_KEY, "true")];
    let (_, db, log) = start(&files, &settings).await;
    assert_eq!(stored(&db, APP_NAME_KEY).await.as_deref(), Some("Edited"));
    assert_eq!(
        stored(&db, HAS_LANDING_PAGE_KEY).await.as_deref(),
        Some("true")
    );
    let lines = about(&log, &settings);
    let inert: Vec<_> = lines
        .iter()
        .filter(|(_, _, message)| message.contains("NO EFFECT"))
        .collect();
    let [(tracing::Level::WARN, APP_NAME_KEY, message)] = inert.as_slice() else {
        panic!("one line, about the edited setting: {lines:#?}");
    };
    assert!(
        message.contains("an admin edited this setting"),
        "{message}"
    );
}

/// A site from before edit tracking does not say who chose a stored value. Its
/// first start that has settings keeps every one that differs and says so,
/// whether or not it has started without settings since the upgrade.
#[tokio::test]
async fn a_site_from_before_edit_tracking_keeps_what_differs() {
    const SETTINGS: &[(&str, &str)] = &[(ALLOW_SIGNUP_KEY, "true")];
    for starts_without_settings in [0, 1] {
        let files = tempfile::tempdir().expect("tempdir");
        let infra = infra_for(&database_of(&files), files.path());
        let db = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
            .await
            .expect("construct sqlite database service");
        build_admin_before_edit_tracking(&db, infra.db_type)
            .await
            .expect("build the older database");
        // Sign-up closed in the settings form, as that release stored it.
        variables::set(&db, ALLOW_SIGNUP_KEY, "false", "Allow signup", "", None)
            .await
            .expect("store the edit");
        drop(db);

        for _ in 0..starts_without_settings {
            let (_, db, _) = start(&files, &[]).await;
            let record = stored(&db, variables::ENV_PRECEDENCE_TRANSITION_KEY).await;
            assert_eq!(record, None, "nothing to compare with, nothing decided");
        }

        let (_, db, log) = start(&files, SETTINGS).await;
        let case = format!("{starts_without_settings} starts without settings");
        assert_eq!(
            stored(&db, ALLOW_SIGNUP_KEY).await.as_deref(),
            Some("false"),
            "{case}"
        );
        let lines = about(&log, SETTINGS);
        let [(tracing::Level::WARN, _, message)] = lines.as_slice() else {
            panic!("{case}: one warning: {lines:#?}");
        };
        assert!(
            message.contains("NO EFFECT from now on"),
            "{case}: {message}"
        );
        let record = stored(&db, variables::ENV_PRECEDENCE_TRANSITION_KEY).await;
        assert!(record.is_some(), "{case}: decided once");
    }
}

/// `WAFER_RUN_SHARED__SITE_URL` is no longer declared, but every deployment
/// that booted an older release holds a row for it: `seed_defaults` wrote the
/// declared default into the `variables` table on first boot. That leftover
/// row must not stop a boot, must not break the admin Variables page, and must
/// be removable by an operator — and an exported `SITE_URL` must stop reaching
/// the table, since nothing declares it any more.
#[tokio::test]
async fn a_leftover_row_for_a_retired_var_boots_lists_and_deletes() {
    const RETIRED: &str = "WAFER_RUN_SHARED__SITE_URL";
    const OLD_DEFAULT: &str = "https://impresspress.org";

    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("retired_var.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");

    // --- A deployment that booted before the var was retired. ---
    let (mut wafer, db) = build_runtime(&db_path, &storage_root).await;
    boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("first boot");
    // The row exactly as an older `seed_defaults` wrote it.
    assert!(
        impresspress_core::platform_state::variables::seed_if_absent(
            &db,
            RETIRED,
            OLD_DEFAULT,
            "Site URL",
            "Marketing site URL for docs and pricing links",
            false,
        )
        .await
        .expect("stage the leftover row"),
        "the fresh boot must not have seeded the retired var itself"
    );

    // --- Upgrade boot, with the retired var still exported. ---
    let environment = HashMap::from([(RETIRED.to_string(), "https://env.example".to_string())]);
    let (mut wafer, db) = build_runtime_with_env(&db_path, &storage_root, &environment).await;
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("a leftover row for a retired var must not fail the boot");
    assert!(
        report.ok,
        "no step may fail over the leftover row: {report:?}"
    );
    assert_eq!(
        stored(&db, RETIRED).await.as_deref(),
        Some(OLD_DEFAULT),
        "an undeclared key never reaches the table from the environment"
    );

    // --- The admin Variables page still renders, and lists the row. ---
    let admin = |action: &str, resource: &str| {
        let mut msg = Message::new("http.request");
        msg.set_meta("req.action", action);
        msg.set_meta("req.resource", resource);
        msg.set_meta("http.header.accept", "text/html");
        msg.set_meta("auth.user_id", "admin_1");
        msg.set_meta("auth.user_roles", "admin");
        msg
    };
    let out = wafer
        .run_block(
            "impresspress/admin",
            admin("retrieve", "/b/admin/settings/variables"),
            InputStream::empty(),
        )
        .await;
    let parts = wafer_block::http_codec::collect_http_response(out).await;
    let html = String::from_utf8(parts.body).expect("UTF-8 body");
    assert_eq!(parts.status, 200, "{html}");
    assert!(html.contains(RETIRED), "the leftover row is listed: {html}");

    // --- And an operator can delete it. ---
    let out = wafer
        .run_block(
            "impresspress/admin",
            admin("delete", &format!("/b/admin/api/settings/{RETIRED}")),
            InputStream::empty(),
        )
        .await;
    let parts = wafer_block::http_codec::collect_http_response(out).await;
    assert!(
        (200..300).contains(&parts.status),
        "deleting the leftover row: {} {}",
        parts.status,
        String::from_utf8_lossy(&parts.body)
    );
    assert_eq!(stored(&db, RETIRED).await, None);
}

/// The value stored in the variables table for `key`, if any.
async fn stored(db: &Arc<dyn DatabaseService>, key: &str) -> Option<String> {
    impresspress_core::platform_state::variables::find_by_key(db, key)
        .await
        .expect("read the variables table")
        .map(|row| row.value)
}

/// Boot a fresh runtime over `app_env` and hand back its report and database.
async fn boot_fresh_with_env(
    name: &str,
    app_env: HashMap<String, String>,
) -> (
    impresspress_core::builder::BootReport,
    Arc<dyn DatabaseService>,
    tempfile::TempDir,
) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join(format!("{name}.sqlite3"));
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let (mut wafer, db) = build_runtime_with_env(&db_path, &storage_root, &app_env).await;
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("seal");
    (report, db, tmp)
}

/// A row of the variables table, carrying `extra` as a further column.
fn variable_row(extra: Option<&str>) -> HashMap<String, serde_json::Value> {
    let mut data = HashMap::new();
    data.insert("key".to_string(), serde_json::json!("P4_SCHEMA_PROBE"));
    data.insert("value".to_string(), serde_json::json!("x"));
    if let Some(column) = extra {
        data.insert(column.to_string(), serde_json::json!("x"));
    }
    data
}

/// A native boot trusts its migrated schema, with nothing exported: a typed
/// write naming a column no migration declared fails in the backend rather
/// than adding the column, and adds nothing. The control, the same row
/// without that column, is written: the refusal is the column's.
#[tokio::test]
async fn a_native_boot_refuses_a_write_naming_an_undeclared_column() {
    let (report, db, _tmp) = boot_fresh_with_env("undeclared_column", HashMap::new()).await;
    assert!(report.ok, "{report:?}");
    let table = impresspress_core::platform_state::variables::TABLE;
    let before = db.schema_columns(table).await.expect("columns");

    db.create(table, variable_row(Some("column_no_migration_declares")))
        .await
        .expect_err("a write naming an undeclared column is refused");
    assert_eq!(
        db.schema_columns(table).await.expect("columns"),
        before,
        "the refused write added no column"
    );

    db.create(table, variable_row(None))
        .await
        .expect("the same row without the undeclared column is written");
}

/// A native boot declares what the password-reset flow writes: auth's 017
/// adds `reset_token` and `reset_token_expires` to `users`, so storing a
/// reset token, finding the account by it and spending it all succeed.
/// Without 017 the first of those writes is the backend's `no such column`.
#[tokio::test]
async fn a_native_boot_stores_finds_and_spends_a_reset_token() {
    let (report, db, _tmp) = boot_fresh_with_env("reset_token", HashMap::new()).await;
    assert!(report.ok, "{report:?}");
    use impresspress_core::blocks::auth::repo::users;
    let table = users::TABLE;
    // Test-fixture setup: an account, by raw SQL naming its NOT NULL columns.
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

    // What `repo::users::set_reset_token` writes.
    let mut stored = HashMap::new();
    stored.insert(users::RESET_TOKEN.to_string(), serde_json::json!("digest"));
    stored.insert(
        users::RESET_TOKEN_EXPIRES.to_string(),
        serde_json::json!("2026-10-01T01:00:00Z"),
    );
    db.update(table, "u1", stored)
        .await
        .expect("a reset token is stored");
    // What `find_by_reset_token` reads, and `take_reset_token` writes.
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
        .expect("an account is found by its reset token");
    assert_eq!(found.records.len(), 1);
    let mut spent = HashMap::new();
    spent.insert(users::RESET_TOKEN.to_string(), serde_json::json!(""));
    spent.insert(
        users::RESET_TOKEN_EXPIRES.to_string(),
        serde_json::json!(""),
    );
    assert_eq!(
        db.update_where_count(table, &by_token("digest"), spent)
            .await
            .expect("a reset token is spent"),
        1
    );
}

/// The `wafer-run/network` limits are the block's declared config, read at
/// its `lifecycle(Init)`: an operator's process-env value must reach it, and
/// an invalid one must fail that block's Init naming the key rather than be
/// replaced by the default.
#[tokio::test]
async fn a_network_limit_env_var_reaches_the_network_blocks_init() {
    const KEY: &str = wafer_core::interfaces::network::service::MAX_RESPONSE_BYTES_KEY;
    let (report, _db, _tmp) = boot_fresh_with_env(
        "network_limit_env",
        HashMap::from([(KEY.to_string(), "not-a-number".to_string())]),
    )
    .await;
    let network = report
        .blocks
        .iter()
        .find(|b| b.block == "wafer-run/network")
        .unwrap_or_else(|| panic!("wafer-run/network must be initialised: {report:?}"));
    assert!(
        !network.ok,
        "an invalid exported limit must fail the network block's Init: {network:?}"
    );
    assert!(
        network.error.as_deref().is_some_and(|e| e.contains(KEY)),
        "the Init error must name the key: {network:?}"
    );
}

/// The key [`InitConfigProbe`] declares, under its registration name's
/// prefix (`BlockInfo::validate` refuses any other).
const PROBE_KEY: &str = "TEST__INIT_CONFIG_PROBE__MODE";

/// [`PROBE_KEY`]'s declared default.
const PROBE_DEFAULT: &str = "declared-default";

/// A block declaring [`PROBE_KEY`] that records what its `lifecycle(Init)`
/// config carried for it.
struct InitConfigProbe(Arc<std::sync::Mutex<Option<String>>>);

#[wafer_block::wafer_async_trait]
impl wafer_run::Block for InitConfigProbe {
    fn info(&self) -> wafer_run::BlockInfo {
        wafer_run::BlockInfo::new(
            "test/init-config-probe",
            "0.0.1",
            "http-handler@v1",
            "records the Init config it is handed",
        )
        .config_keys(vec![wafer_run::ConfigVar::new(
            PROBE_KEY,
            "the key under test",
            PROBE_DEFAULT,
        )])
    }

    async fn lifecycle(
        &self,
        _ctx: &dyn wafer_run::context::Context,
        event: wafer_run::LifecycleEvent,
    ) -> Result<(), wafer_run::WaferError> {
        if event.event_type == wafer_run::LifecycleType::Init {
            let config = wafer_block::BlockConfig::from_event(&event);
            *self.0.lock().expect("probe lock") = Some(config.str(PROBE_KEY).to_string());
        }
        Ok(())
    }

    async fn handle(
        &self,
        _ctx: &dyn wafer_run::context::Context,
        _msg: Message,
        _input: InputStream,
    ) -> wafer_run::OutputStream {
        wafer_run::OutputStream::respond(Vec::new())
    }
}

/// Boot a fresh native runtime whose process environment exports
/// [`PROBE_KEY`]` = value`, with an [`InitConfigProbe`] registered, and return
/// what the probe's Init config carried for the key.
async fn what_a_blocks_init_sees_for(name: &str, value: &str) -> String {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join(format!("{name}.sqlite3"));
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let app_env = HashMap::from([(PROBE_KEY.to_string(), value.to_string())]);
    let (mut wafer, _db) = build_runtime_with_env(&db_path, &storage_root, &app_env).await;
    let seen = Arc::new(std::sync::Mutex::new(None));
    wafer
        .register_block(
            "test/init-config-probe",
            Arc::new(InitConfigProbe(seen.clone())),
        )
        .expect("register the probe");
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        NATIVE_GRANTS,
        InitPolicy::Reported,
    )
    .await
    .expect("seal");
    assert!(report.ok, "{report:?}");
    let seen = seen.lock().expect("probe lock").clone();
    seen.expect("the probe's Init must have run")
}

/// The environment beneath the variables table reaches a block's Init only
/// through the checks the variables seeder applies to the same export
/// (`variables::usable_env_exports`). An empty export is the one a
/// test-registered block can observe: blank means unset to the seeder, so it
/// must not beat the key's declared default at Init either — the
/// `ConfigSource` would otherwise hand the block the empty string, which
/// `resolve_declared` takes as a value. The declared value rules the same
/// check applies are covered in `platform_state::variables`' unit tests; every
/// rule today is on a `WAFER_RUN_SHARED__*` key, which no block may declare.
#[tokio::test]
async fn an_env_export_the_seeder_refuses_does_not_reach_a_blocks_init() {
    assert_eq!(
        what_a_blocks_init_sees_for("empty_env_export", "").await,
        PROBE_DEFAULT,
        "an empty export must leave the declared default in place"
    );

    // The control: an export the checks accept does reach Init, so the
    // default above is the refusal's and not the probe's.
    assert_eq!(
        what_a_blocks_init_sees_for("accepted_env_export", "from-env").await,
        "from-env",
    );
}

/// Settings that create no administrator, an address alone and a token that is
/// too short, do not stop a new site: it starts, and one error names what to
/// set.
///
/// The seeder keeps such a token out of the variables table, and the start
/// reads it all the same: with no stored row, `config.get` answers from the
/// process environment. Only a server's own process has that, so this runs
/// the binary.
#[tokio::test]
async fn a_new_site_starts_without_an_administrator_and_says_what_to_set() {
    use impresspress_core::{
        blocks::auth::config::{
            BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY, BOOTSTRAP_ADMIN_TOKEN_KEY,
        },
        test_support::bootstrap_token,
    };

    let token = bootstrap_token("short");
    let short = &token[1..];
    for (key, value, names) in [
        (
            BOOTSTRAP_ADMIN_EMAIL_KEY,
            "root@example.com",
            BOOTSTRAP_ADMIN_PASSWORD_KEY,
        ),
        (BOOTSTRAP_ADMIN_TOKEN_KEY, short, "must be at least"),
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (_server, log, address) = start_the_binary(tmp.path(), &[(key, value)]).await;
        let said: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("ERROR") && line.contains("no administrator"))
            .collect();
        assert_eq!(said.len(), 1, "{log}");
        assert!(said[0].contains(key) && said[0].contains(names), "{log}");
        assert!(!log.contains(short), "never the token itself: {log}");
        let page = reqwest::get(format!("http://{address}/b/auth/login"))
            .await
            .expect("the site answers");
        assert_eq!(page.status(), 200);
    }
}

/// The program in `folder`, with `settings` in its environment, once it
/// listens: the process, which ends when it is dropped, what it logged so far,
/// and its address.
async fn start_the_binary(
    folder: &std::path::Path,
    settings: &[(&str, &str)],
) -> (tokio::process::Child, String, String) {
    let log = folder.join("server.log");
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .current_dir(folder)
        .env("NO_COLOR", "1")
        .env("IMPRESSPRESS_LISTEN", "127.0.0.1:0")
        .env("IMPRESSPRESS_DB_PATH", folder.join("site.sqlite3"))
        .env("IMPRESSPRESS_STORAGE_ROOT", folder.join("storage"))
        .env("IMPRESSPRESS_MODEL_CACHE_DIR", folder.join("models"))
        .envs(settings.iter().copied())
        .stdout(std::fs::File::create(&log).expect("create the log"))
        .kill_on_drop(true)
        .spawn()
        .expect("start the server");
    // The last line of a start names the address that is open.
    let (log, address) =
        tokio::time::timeout(impresspress_core::test_support::SERVER_PATIENCE, async {
            loop {
                let log = std::fs::read_to_string(&log).expect("read the log");
                let listening = log
                    .lines()
                    .find(|line| line.contains("event=\"listening\""));
                if let Some((_, address)) = listening.and_then(|line| line.split_once("addr=")) {
                    let address = address.to_string();
                    return (log, address);
                }
                if let Some(status) = server.try_wait().expect("ask for the server's status") {
                    panic!("the server stopped, {status}: {log}");
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the server listens");
    (server, log, address)
}

/// An address no link can start with does not stop a site. The start says once
/// which setting is wrong and why, and the site goes on as one that has no
/// address: people sign in on the server's own machine, and elsewhere over
/// http they are told to use https.
///
/// The refused value is in the process environment alone, which `config.get`
/// answers from when there is no stored row, so this runs the binary.
#[tokio::test]
async fn a_start_names_an_address_the_site_cannot_use_and_goes_on_without_it() {
    use impresspress_core::{
        blocks::auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        config_vars::FRONTEND_URL_KEY,
    };
    const EMAIL: &str = "admin@example.com";
    const PASSWORD: &str = "correct-horse-battery-staple";

    let tmp = tempfile::tempdir().expect("tempdir");
    let settings = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD),
        (FRONTEND_URL_KEY, "http://app.example"),
    ];
    let (_server, log, address) = start_the_binary(tmp.path(), &settings).await;

    let named: Vec<&str> = log
        .lines()
        .filter(|line| line.contains(FRONTEND_URL_KEY))
        .collect();
    assert_eq!(named.len(), 1, "{log}");
    assert!(
        named[0].contains("ERROR") && named[0].contains("https"),
        "{}",
        named[0]
    );

    let client = reqwest::Client::new();
    let sign_in = |host: &str| {
        client
            .post(format!("http://{address}/b/auth/api/login"))
            .header("origin", format!("http://{host}"))
            .header("host", host)
            .json(&serde_json::json!({ "email": EMAIL, "password": PASSWORD }))
            .send()
    };
    let here = sign_in(&address).await.expect("sign in");
    assert_eq!(here.status(), 200);
    let cookie = here.headers()["set-cookie"].to_str().expect("a cookie");
    assert!(!cookie.contains("Secure"), "{cookie}");

    let away = sign_in("app.example").await.expect("sign in");
    assert_eq!(away.status(), 400);
    assert!(!away.headers().contains_key("set-cookie"));
    let answer = away.text().await.expect("read the answer");
    assert!(
        answer.contains("Open this site over https to sign in."),
        "{answer}"
    );
}

/// The test discovery documents are built from the build's block manifest
/// (`impresspress_core::test_support::real_block_infos`, which is
/// `blocks::all_block_infos()` plus the dev sandbox where its feature is on),
/// while production builds them from the runtime it registered,
/// `wafer.block_infos()`. That substitution is sound only while the two
/// publish the same endpoints: the runtime may add blocks the manifest lacks
/// (the service and middleware blocks), but none of them may declare an
/// endpoint, and every manifest block must be registered exactly as declared.
#[tokio::test]
async fn the_block_manifest_declares_every_endpoint_the_native_runtime_publishes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("block_manifest_parity.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let (wafer, _db) = build_runtime(&db_path, &storage_root).await;

    let registered: HashMap<String, serde_json::Value> = wafer
        .block_infos()
        .into_iter()
        .map(|info| {
            let json = serde_json::to_value(&*info).expect("BlockInfo serializes");
            (info.name.clone(), json)
        })
        .collect();
    let manifest = impresspress_core::blocks::all_block_infos();

    for info in &manifest {
        let declared = serde_json::to_value(info).expect("BlockInfo serializes");
        assert_eq!(
            registered.get(&info.name),
            Some(&declared),
            "{} is in the block manifest but the native runtime registers it differently \
             (or not at all)",
            info.name
        );
    }
    for info in wafer.block_infos() {
        if manifest.iter().any(|m| m.name == info.name) {
            continue;
        }
        assert!(
            info.endpoints.is_empty(),
            "{} is registered by the native runtime but not in the block manifest, and it \
             declares endpoints the test discovery documents would never see: {:?}",
            info.name,
            info.endpoints
                .iter()
                .map(|e| format!("{:?} {}", e.method, e.path))
                .collect::<Vec<_>>()
        );
    }
}
