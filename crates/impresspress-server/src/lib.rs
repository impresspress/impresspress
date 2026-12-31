//! The native impresspress server: the boot body the `impresspress` binary
//! runs, as a library a downstream native site runs too.
//!
//! [`run`] constructs the database service, applies admin's pending
//! migrations and seeds the variables / block_settings tables pre-wafer
//! through the shared `impresspress_core` seeders, builds the WAFER runtime,
//! boots it — which applies every other block's pending migrations — and,
//! once all of that succeeded, opens the HTTP listener's port and runs the
//! `serve_until_shutdown` loop. A consumer adds its own blocks, config
//! and flows through [`AppHooks`] — the same two hooks
//! `impresspress_cloudflare::run` takes — and names the flow the listener
//! dispatches to.
//!
//! The runtime construction itself lives in [`build_native_runtime`], shared
//! with the integration tests so the runtime they exercise is the one the
//! binary builds.

use std::{
    collections::HashMap,
    error::Error,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{anyhow, Context};
use impresspress_core::{
    builder::{self, ImpresspressBuilder},
    config_vars::StartSettings,
    crypto::JwtSecret,
};
use impresspress_native::{
    collect_app_env_vars, env_text, env_value, init_tracing_with_default, load_dotenv,
    migration_lock::MigrationLock, register_http_listener, register_observability_hooks,
    serve_until_shutdown, InfraConfig,
};
use impresspress_password::pepper::{self as password_pepper, PasswordPeppers};
use wafer_core::interfaces::{
    database::service::DatabaseService, storage::service::StorageService,
};
use wafer_run::Wafer;

/// The hook that configures the [`ImpresspressBuilder`] before `build()`:
/// the consumer's blocks, routes and block settings.
pub type RegisterBlocks =
    Box<dyn FnOnce(ImpresspressBuilder) -> Result<ImpresspressBuilder, Box<dyn Error>>>;

/// The hook that runs on the built runtime before boot: the consumer's
/// post-build blocks, block configs and flows. It is handed the platform
/// storage service.
pub type RegisterPostBuild =
    Box<dyn FnOnce(&mut Wafer, Arc<dyn StorageService>) -> Result<(), Box<dyn Error>>>;

/// What a consumer adds to the native runtime, in the shape
/// `impresspress_cloudflare::run` takes: `register_blocks` runs on the
/// builder after the platform services, config and block settings are
/// installed, and `register_post_build` on the built runtime.
pub struct AppHooks {
    /// Runs on the builder, just before `build()`.
    pub register_blocks: RegisterBlocks,
    /// Runs on the built runtime, before the listener is registered and the
    /// runtime boots.
    pub register_post_build: RegisterPostBuild,
    /// Run only these blocks, and no accounts
    /// ([`ImpresspressBuilder::only_blocks`]). `None` runs every block of the
    /// build. A block that `register_blocks` adds is named here too.
    ///
    /// Such a start makes no token secret, reads no password pepper and
    /// nothing for a first administrator, and takes from the environment only
    /// the settings of these blocks and the shared ones. What an earlier start
    /// with every block stored for the others stays as it is.
    pub only_blocks: Option<&'static [&'static str]>,
    /// Settings that this start decides itself, by key. Each is stored in the
    /// place of what the database holds before the settings are read, also an
    /// empty one, which the environment cannot say. A value that the
    /// environment has for the same key still counts more.
    pub decided_settings: Vec<(&'static str, String)>,
}

impl AppHooks {
    /// No consumer additions: the runtime impresspress itself serves.
    pub fn none() -> Self {
        Self {
            register_blocks: Box::new(Ok),
            register_post_build: Box::new(|_, _| Ok(())),
            only_blocks: None,
            decided_settings: Vec::new(),
        }
    }
}

/// The flow impresspress dispatches all HTTP traffic through
/// (`crates/impresspress-core/src/flows/site_main.rs`).
pub const IMPRESSPRESS_LISTENER_FLOW: &str = "site-main";

mod declared_keys;
pub use declared_keys::filter_to_declared_keys;
mod pages;
use pages::Pages;
pub use pages::{page_folder, PAGE_FOLDERS};
#[cfg(feature = "site")]
pub mod site;

/// Boot the native server end-to-end and serve until shutdown.
///
/// `repo_root` is the project's folder, which can be empty. Its `.env` is
/// loaded, and `IMPRESSPRESS_DB_PATH`, `IMPRESSPRESS_STORAGE_ROOT` and
/// `IMPRESSPRESS_MODEL_CACHE_DIR` start there when they are relative, as their
/// defaults are, whatever folder the process was started in. A relative
/// `IMPRESSPRESS_ENV_FILE`, which names another env file, starts at the
/// process's current directory.
///
/// The project's own pages are served from `frontend/build`, or else `public`,
/// whichever is there at the start. They are read where they are.
///
/// `listener_flow` is the flow the HTTP listener dispatches every request to
/// ([`IMPRESSPRESS_LISTENER_FLOW`] for impresspress itself); `hooks` add the
/// consumer's blocks and flows. `port`, when given, replaces the port of the
/// `IMPRESSPRESS_LISTEN` address (process environment first, then the env
/// file, then the `0.0.0.0:8090` default) and keeps its host: it is the
/// `impresspress serve --port` flag.
///
/// Every boot applies the database's pending block migrations before it
/// serves a request, and refuses to start if one fails (see
/// [`start_native`]). It also refuses to start when its env file cannot
/// be loaded (see [`load_dotenv`]): a malformed line would otherwise drop
/// every setting on and after it. The same goes for a setting it cannot read
/// (see [`env_value`]), and for a process that already has a `tracing`
/// subscriber (see [`init_tracing_with_default`]).
///
/// The last line that a start logs is the address to open
/// ([`InfraConfig::address_to_open`]), unless its port is 0.
pub async fn run(
    repo_root: &Path,
    listener_flow: &str,
    hooks: AppHooks,
    port: Option<u16>,
) -> anyhow::Result<()> {
    run_with_overlays(repo_root, listener_flow, hooks, port, Vec::new()).await
}

/// The settings, beside the server's own, that name a file which a library of
/// the server reads: wafer-run's lock file, what the AWS SDK of the S3 storage
/// takes its credentials from, and the PostgreSQL client's passwords.
///
/// The check of the pages does not know the key and certificate files of a
/// PostgreSQL connection: `sslkey`, `sslcert` and `sslrootcert` in
/// `IMPRESSPRESS_DB_URL`, which only the client takes apart, and `PGSSLKEY`,
/// `PGSSLCERT` and `PGSSLROOTCERT`, which can hold the key itself.
const FILES_NAMED_BY_A_SETTING: &[&str] = &[
    "WAFER_LOCKFILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CONFIG_FILE",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "PGPASSFILE",
];

/// [`run`] with `overlays`: files and folders laid over the project's pages,
/// each at a path from the site's root. A later one lies over an earlier one.
pub async fn run_with_overlays(
    repo_root: &Path,
    listener_flow: &str,
    hooks: AppHooks,
    port: Option<u16>,
    overlays: Vec<(PathBuf, String)>,
) -> anyhow::Result<()> {
    // 1. Load .env file (before reading any env vars). Anchored to
    // `repo_root` so the boot path doesn't depend on the process cwd —
    // mutating cwd globally would leak into anything else this binary
    // (or a future caller) spawns.
    let env_file =
        load_dotenv(repo_root).context("refusing to start: the env file cannot be loaded")?;

    // 2. Initialize tracing / logging
    start_logging("info")?;

    // 3. Read infrastructure config from IMPRESSPRESS_* env vars
    let mut infra = InfraConfig::from_env(repo_root)
        .context("read the IMPRESSPRESS_* infrastructure config")?;
    if let Some(port) = port {
        infra
            .override_port(port)
            .context("apply the --port override")?;
    }
    log_infrastructure(&infra);

    // 3b. The project's pages. Before anything is opened or made: a setting
    // that puts a file of the server among them has to leave none there.
    let serves = || "refusing to start: the project's pages cannot be served";
    let pages =
        Pages::new(page_folder(repo_root).with_context(serves)?, overlays).with_context(serves)?;
    let mut private = vec![
        env_file,
        PathBuf::from(&infra.db_path),
        PathBuf::from(&infra.storage_root),
        PathBuf::from(&infra.model_cache_dir),
    ];
    private.extend(FILES_NAMED_BY_A_SETTING.iter().filter_map(|setting| {
        let path = std::env::var_os(setting).filter(|path| !path.is_empty())?;
        Some(PathBuf::from(path))
    }));
    pages.refuse(repo_root, &private).with_context(serves)?;
    pages.log();

    serve(infra, listener_flow, hooks, pages).await
}

/// Set up the process's log, as `IMPRESSPRESS_LOG_FORMAT` says, with
/// `default_filter` where `RUST_LOG` is not set.
fn start_logging(default_filter: &str) -> anyhow::Result<()> {
    let log_format = env_value("IMPRESSPRESS_LOG_FORMAT")?.unwrap_or_else(|| "text".into());
    init_tracing_with_default(&log_format, default_filter)
        .context("initialize tracing subscriber")?;
    tracing::info!("impresspress starting (Rust/WAFER runtime)");
    Ok(())
}

fn log_infrastructure(infra: &InfraConfig) {
    tracing::info!(
        listen = %infra.listen,
        db = impresspress_core::migration_helper::backend_name(infra.db_type),
        db_path = %infra.db_path,
        storage = %infra.storage_type,
        "infrastructure config loaded"
    );
}

/// The part of a start after its `infra` and `pages` are known: take the
/// blocks' settings from the process environment, open the database, start the
/// runtime and serve until shutdown.
async fn serve(
    infra: InfraConfig,
    listener_flow: &str,
    hooks: AppHooks,
    pages: Pages,
) -> anyhow::Result<()> {
    // 4. Collect app config vars from env (every key carrying `__`; the
    // declared ones are seeded into the variables table below).
    let app_env = collect_app_env_vars()?;

    // 4b. The password pepper, straight from the process environment into the
    // crypto service and nowhere else — see `password_peppers_from_env`.
    // Without accounts there is no password, and it is not read.
    let password_peppers = match hooks.only_blocks {
        None => password_peppers_from_env(env_text)?,
        Some(_) => PasswordPeppers::default(),
    };

    // 5. Construct the platform database service up front. Native seeds the
    //    variables / block_settings tables BEFORE the wafer exists because its
    //    immutable crypto service + config snapshot need the JWT secret and the
    //    seeded values at `build()` time — exactly like the Cloudflare target
    //    reads its config pre-build. Boot then runs through the shared
    //    `impresspress_core::builder::boot` funnel (below), so the post-admin-init
    //    seed hook is a no-op. The same `Arc` is handed to the builder, so
    //    seeding and the runtime share one connection/pool.
    let database = impresspress_native::make_database_service(
        infra.db_type,
        &infra.db_path,
        infra.db_url.as_deref(),
    )
    .await
    .context("construct database service")?;

    // 5b-7b. Seed, load, and build the runtime (shared with the tests).
    let wafer = start_with_pages(
        &infra,
        database,
        &app_env,
        password_peppers,
        listener_flow,
        hooks,
        pages,
    )
    .await?;

    // 13. Wait for shutdown signal, then graceful shutdown
    serve_until_shutdown(&wafer, || {
        // For port 0 the listener's own line names the port it got.
        if let Some(address) = infra.address_to_open() {
            tracing::info!("open {address}");
        }
    })
    .await
    .context("await shutdown signal")?;
    tracing::info!("impresspress shutdown complete");

    Ok(())
}

/// Build the runtime ([`build_native_runtime`]), point the HTTP listener at
/// `listener_flow`, boot it and open its port: everything [`run`] does
/// between reading its environment and serving until shutdown. The runtime
/// it returns is serving on `infra.listen`.
///
/// Building and booting is where the database's pending migrations are
/// applied — admin's pre-build, every other block's at its `Init` — so this
/// process holds the database's [`MigrationLock`] from before the first of
/// them until the boot has run, and a second process booting against the
/// same database waits for it. A boot that loses the lock part-way stops
/// there and refuses to start. Nothing opens the port
/// until [`boot_native`] has succeeded: a failed migration is a refused
/// start, never a server answering requests on a half-migrated schema.
///
/// The listener opens its port in the blocks' `Start`, which comes last. When
/// a block's `Start` fails, every block is stopped again and the error names
/// each one that failed and why: the listener on an address it cannot open, a
/// WASM guest the operator built, a block `hooks` added.
pub async fn start_native(
    infra: &InfraConfig,
    database: Arc<dyn DatabaseService>,
    app_env: &HashMap<String, String>,
    password_peppers: PasswordPeppers,
    listener_flow: &str,
    hooks: AppHooks,
) -> anyhow::Result<Arc<Wafer>> {
    let pages = Pages::default();
    start_with_pages(
        infra,
        database,
        app_env,
        password_peppers,
        listener_flow,
        hooks,
        pages,
    )
    .await
}

/// [`start_native`] with the project's pages in front of the storage.
async fn start_with_pages(
    infra: &InfraConfig,
    database: Arc<dyn DatabaseService>,
    app_env: &HashMap<String, String>,
    password_peppers: PasswordPeppers,
    listener_flow: &str,
    hooks: AppHooks,
    pages: Pages,
) -> anyhow::Result<Arc<Wafer>> {
    let lock = MigrationLock::acquire(infra)
        .await
        .context("take the database's migration lock")?;
    let booted = tokio::select! {
        booted = build_and_boot(
            infra,
            database,
            app_env,
            password_peppers,
            listener_flow,
            hooks,
            pages,
        ) => booted,
        () = lock.lost() => Err(anyhow!(
            "refusing to start: this process lost the database's migration lock while \
             applying migrations, so another process may be applying them too"
        )),
    };
    // Released whether or not the boot succeeded; a boot that failed reports
    // its own error first.
    let released = lock.release().await;
    let wafer = booted?;
    released?;
    if let Err(error) = wafer.run_start_lifecycle().await {
        wafer.shutdown().await;
        return Err(error).context("start the server's blocks");
    }
    let wafer = wafer.bind_all();
    tracing::info!("WAFER runtime started — all blocks resolved");
    Ok(wafer)
}

/// The part of [`start_native`] that runs under the migration lock: build
/// the runtime, register the listener and the observability hooks, and boot
/// it through the shared funnel.
async fn build_and_boot(
    infra: &InfraConfig,
    database: Arc<dyn DatabaseService>,
    app_env: &HashMap<String, String>,
    password_peppers: PasswordPeppers,
    listener_flow: &str,
    hooks: AppHooks,
    pages: Pages,
) -> anyhow::Result<Wafer> {
    let mut wafer = build_with_pages(
        infra,
        database.clone(),
        app_env,
        password_peppers,
        hooks,
        pages,
    )
    .await?;

    // 8. Native-only: register http-listener on the consumer's flow.
    register_http_listener(&mut wafer, &infra.listen, listener_flow, &infra.listener);

    // 9. Register observability hooks
    register_observability_hooks(&mut wafer);

    // 11. Boot through the shared funnel. `builder::boot` owns the invariant
    //     grants → seal → init_block(admin) → seed-hook → the rest
    //     ordering shared with the Cloudflare/browser targets, replacing the
    //     bespoke `start_with_priority(&[admin])`. Admin-first init guarantees
    //     admin's migrations (which create impresspress__admin__block_settings +
    //     the variables table) run before any other block's Init writes to
    //     block_settings via migration_helper. Without it, HashMap key-
    //     iteration order could put another block first, hit a hard
    //     'no such table' error (impresspress #182 made the record's write
    //     propagate strictly), skip auth's bootstrap, and surface as a login
    //     401 on the freshly-booted server in CI E2E.
    //
    //     `start_native` then runs the Start lifecycle, in which the HTTP
    //     listener opens its port, and hands the blocks the runtime they
    //     serve from — the steps `boot` deliberately omits because the
    //     stateless targets dispatch per-request instead of listening
    //     (wafer-run #239 exposed them as `run_start_lifecycle` +
    //     `bind_all`).
    boot_native(&mut wafer).await?;
    Ok(wafer)
}

/// Build the native runtime over an already-constructed platform database
/// service: admin's pending migrations, variable seeding, the block-settings
/// load, admin-created WRAP grants, and `ImpresspressBuilder::build()`.
///
/// The runtime it builds applies pending migrations: its config snapshot
/// carries `IMPRESSPRESS_RUN_MIGRATIONS`, so every block's `Init` applies its
/// own pending list when [`boot_native`] runs it.
///
/// `app_env` is the process environment's app config — every key carrying
/// `__` (`collect_app_env_vars`). Its declared keys seed the variables table;
/// every export the seeder's checks accept is also the fallback the blocks'
/// `ConfigSource` resolves from, beneath the table (see the `config_source`
/// call below).
///
/// `password_peppers` go to the crypto service and nowhere else: neither
/// config surface carries them, so no block can read them
/// ([`password_peppers_from_env`] says why). With
/// [`AppHooks::only_blocks`] there is no crypto service, and they are unused.
///
/// `hooks.register_blocks` runs on the builder once the platform services,
/// config and block settings are installed, and `hooks.register_post_build`
/// on the built runtime, with the platform storage service. [`run`] has the
/// project's pages in front of that service.
///
/// `run()` calls this with the service it built from `infra`; the integration
/// tests call it with a service they seeded first, so what they exercise is
/// the runtime the binary builds rather than a copy of these steps.
pub async fn build_native_runtime(
    infra: &InfraConfig,
    database: Arc<dyn DatabaseService>,
    app_env: &HashMap<String, String>,
    password_peppers: PasswordPeppers,
    hooks: AppHooks,
) -> anyhow::Result<Wafer> {
    let pages = Pages::default();
    build_with_pages(infra, database, app_env, password_peppers, hooks, pages).await
}

/// [`build_native_runtime`] with `pages` in front of the storage.
async fn build_with_pages(
    infra: &InfraConfig,
    database: Arc<dyn DatabaseService>,
    app_env: &HashMap<String, String>,
    password_peppers: PasswordPeppers,
    hooks: AppHooks,
    pages: Pages,
) -> anyhow::Result<Wafer> {
    // Apply admin's pending migrations pre-wafer: the variables /
    // block_settings tables they create are read below to build the runtime.
    // The same list, history, ledger, hash and `block_settings` row admin's
    // `Init` uses, so `Init` finds it applied — and no applied file runs
    // again.
    let admin_migrations = &impresspress_core::blocks::admin::migrations::MIGRATIONS;
    let backend = infra.db_type;
    let (files, history) = admin_migrations.for_backend(backend);
    impresspress_core::migration_helper::apply_pending_via_service(
        &database,
        backend,
        admin_migrations.block,
        files,
        history,
    )
    .await
    .map_err(|e| anyhow!("apply the admin migrations: {e}"))?;

    for (key, value) in &hooks.decided_settings {
        impresspress_core::platform_state::variables::set(&database, key, value, "", "", None)
            .await
            .map_err(|e| anyhow!("store the setting {key}: {e}"))?;
    }

    // Seed env/auto-gen/JWT variables + run the #222 block-settings hash-gate,
    // all through the shared `impresspress_core` seeders over the service.
    let settings = match hooks.only_blocks {
        None => StartSettings::of_every_block(),
        Some(names) => StartSettings::of_named_blocks(names),
    };
    let env_vars = filter_to_declared_keys(app_env.clone(), &settings);
    let vars = impresspress_core::platform_state::variables::seed_and_load(
        &database, &env_vars, &settings,
    )
    .await
    .map_err(|e| anyhow!("seed and load variables: {e}"))?;
    tracing::info!(vars = vars.len(), "variables loaded from database");

    // 6. The token secret and the feature config, from the variables. The
    // seeding above generates a secret when the table has none; a server that
    // still has no usable one stops here, and its error names the key. A
    // server without accounts has none, whatever an earlier start stored.
    let jwt_secret = match hooks.only_blocks {
        None => Some(JwtSecret::from_config_value(
            vars.get(impresspress_core::blocks::auth::JWT_SECRET_KEY)
                .map(String::as_str),
        )?),
        Some(_) => None,
    };
    // A read error here is always a genuine operational failure (backend
    // outage/corruption) — `block_settings::load_and_seed` never fabricates
    // "every block enabled" out of one. Bail rather than boot with a
    // security-relevant setting silently defaulted open.
    //
    // Without accounts nobody can switch a block, so no switch is stored for
    // one. The rows are read for the migration state they hold.
    let features = match hooks.only_blocks {
        None => {
            impresspress_core::platform_state::block_settings::load_and_seed(
                &database,
                &impresspress_core::blocks::block_enabled_defaults(),
            )
            .await
        }
        Some(_) => impresspress_core::platform_state::block_settings::load(&database).await,
    }
    .map_err(|e| anyhow!("load block settings: {e}"))?;

    // `IMPRESSPRESS_REQUEST_LOG`: an operational flag read straight from the
    // process env. It is an infrastructure key
    // (`config_vars::is_infrastructure_key`), so `blocks::config` answers it
    // from the boot map whatever the `variables` table holds and `CONFIG_SET`
    // refuses to write it — the process environment is the only channel it
    // has. `collect_app_env_vars` drops it (no `__`), and
    // `filter_to_declared_keys` would too: it is nobody's declared
    // `ConfigVar`, deliberately, because it is an operator deploy decision
    // rather than an admin-editable runtime toggle.
    // `pipeline::write_request_log` reads it per request via `config_get`.
    let request_log = env_value(impresspress_core::config_vars::REQUEST_LOG_CONFIG_KEY)?;

    // 7. Assemble both config surfaces once. `EnvConfigService` is the async
    // (`wafer-run/config`) read surface; the snapshot the builder installs is
    // the synchronous `ctx.config_get` surface. They must carry the same data
    // so `migration_helper::apply_pending` (which reads
    // `BLOCK_SETTINGS_CONFIG_KEY` + `IMPRESSPRESS_RUN_MIGRATIONS` via
    // `config_get`) sees the boot values without a per-call DB hop.
    // Native has no divergence: every key below is `both`.
    let mut runtime_config = builder::RuntimeConfig::new();
    runtime_config
        // Exactly the three keys something must read SYNCHRONOUSLY, not a copy
        // of the variables table. `builder::registration` reads the CORS and
        // CSP ones during `build()`, before a runtime exists to await anything,
        // and `csrf`/`auth::service` read the secret per request off the
        // snapshot.
        //
        // Copying the whole table here is what step 1 made redundant — and
        // worse than redundant: every admin-editable key sitting on a
        // boot-frozen surface is a stale read waiting for its first caller,
        // which is how the branding and OAuth defects happened. With only
        // these three present, a future `ctx.config_get` of an admin key finds
        // nothing rather than something out of date. `blocks::config` serves
        // the rest from the table.
        .both(
            impresspress_core::config_vars::CORS_ALLOWED_ORIGINS_KEY,
            vars.get(impresspress_core::config_vars::CORS_ALLOWED_ORIGINS_KEY)
                .cloned()
                .unwrap_or_default(),
        )
        .both(
            impresspress_core::config_vars::CSP_DIRECTIVES_KEY,
            vars.get(impresspress_core::config_vars::CSP_DIRECTIVES_KEY)
                .cloned()
                .unwrap_or_else(|| {
                    impresspress_core::config_vars::DEFAULT_CSP_DIRECTIVES.to_string()
                }),
        )
        // Fan-out block_settings so consumer blocks (e.g. userportal) can read
        // enablement state via `ctx.config_get` without re-querying the
        // `block_settings` table per request.
        .both(
            impresspress_core::features::BLOCK_SETTINGS_CONFIG_KEY,
            features.to_config_json(),
        )
        // Not a config value — a fact about the target. This is the one build
        // that hands `variables::seed_and_load` a real process environment
        // (Cloudflare never calls it, the browser calls it with `&[]`), so it
        // is the one that publishes the marker the admin Variables page reads
        // before offering to hand a key back to that environment. Absent means
        // "no", so no other target has to remember to say anything — and
        // `tests/boot_lifecycle.rs` asserts this line, because a fail-closed
        // marker has no other way of noticing it went missing.
        .both(
            impresspress_core::platform_state::variables::HAS_PROCESS_ENV_CONFIG_KEY,
            "1",
        )
        // A native boot is a build that applies pending migrations, as a
        // Cloudflare deploy and a browser boot are: every block's `Init`
        // applies its own pending list (`migration_helper`).
        .both(impresspress_core::migration_helper::RUN_MIGRATIONS_KEY, "1");
    if let Some(jwt_secret) = &jwt_secret {
        runtime_config.both(
            impresspress_core::blocks::auth::JWT_SECRET_KEY,
            jwt_secret.expose(),
        );
    }
    // The secrets for the first administrator, which the seeding above does not
    // store: auth's `Init` reads them from here.
    let usable_env = impresspress_core::platform_state::variables::usable_env_exports(app_env);
    for (key, value) in &usable_env {
        if jwt_secret.is_some() && impresspress_core::config_vars::is_first_admin_secret(key) {
            runtime_config.service_only(
                key.as_str(),
                value.as_str(),
                "used once by auth's Init, through the config client; nothing reads it \
                 synchronously",
            );
        }
    }
    if let Some(v) = request_log {
        runtime_config.both(impresspress_core::config_vars::REQUEST_LOG_CONFIG_KEY, v);
    }

    // Dispatch on the infra config: `IMPRESSPRESS_STORAGE_TYPE` (local|s3) selects
    // the platform storage service. An unsupported value, or a type whose
    // cargo feature is off, is a hard boot error — the boot path no longer
    // logs `storage = s3` while silently running local disk. (The database
    // service was already constructed above and reused here.)
    let storage =
        impresspress_native::make_storage_service(&infra.storage_type, &infra.storage_root)
            .await
            .context("construct storage service")?;
    let storage = pages.in_front_of(storage);

    // 10. Load admin-created WRAP grants through the platform database
    //     service — the same reader the Cloudflare target uses — so every
    //     backend is covered. (Reading `infra.db_path` as a SQLite file
    //     found nothing on Postgres, where that path is just the unused
    //     default.) The builder installs them before the runtime is sealed.
    //     A read that failed refuses the boot: a server without its
    //     admin-created grants would deny every access they allow.
    //
    //     Without accounts nobody could take one back, so the blocks have only
    //     the grants they declare.
    let db_grants = match hooks.only_blocks {
        None => impresspress_core::platform_state::wrap_grants::load(&database)
            .await
            .context("load the admin-created WRAP grants")?,
        Some(_) => Vec::new(),
    };
    if !db_grants.is_empty() {
        tracing::info!(
            count = db_grants.len(),
            "loaded custom WRAP grants from database"
        );
    }

    let (with_config, ()) = runtime_config.install(
        ImpresspressBuilder::new()
            .database(database, infra.db_type)
            .storage(storage.clone()),
        |map| {
            let svc = wafer_core::service_blocks::config::EnvConfigService::new();
            (builder::fill_config_service(Arc::new(svc), map), ())
        },
    )?;

    // The blocks' declared keys resolve from the variables table, then from the
    // process environment. The table wins where it holds a row: the env loop in
    // `seed_and_load` has already applied the precedence for every key
    // impresspress declares. The environment answers the keys only wafer-run's
    // own service blocks declare — the `WAFER_RUN__NETWORK__*` limits — which
    // `filter_to_declared_keys` keeps out of the table (they are operator
    // deploy decisions, not admin-editable rows) and which the network block
    // reads from its `lifecycle(Init)` config alone: it consults neither
    // `config_get` nor the process environment itself. Only the exports the
    // seeder would accept take part (`usable_env_exports`), so one it refuses —
    // a blank value, a runtime-owned key, a value its key's declared rule
    // refuses — cannot reach a block's Init this way instead.
    let mut block_config = usable_env;
    block_config.extend(vars.iter().map(|(k, v)| (k.clone(), v.clone())));
    let builder = with_config
        .config_source(Arc::new(wafer_run::StaticConfigSource::new(block_config)))
        .network(impresspress_native::make_fetch_network_service())
        .logger(impresspress_native::make_tracing_logger())
        .block_settings(features)
        .wrap_grants(db_grants)
        // Hand the SQLite path to the builder so the `native-embedding`
        // feature can open a dedicated connection for `SqliteVecService`.
        // Ignored when the feature is off.
        .sqlite_db_path(&infra.db_path)
        // Where `impresspress/fastembed`'s ONNX model is cached (the
        // `block-fastembed` feature, which `native-embedding` implies).
        // Ignored when the feature is off.
        .model_cache_dir(&infra.model_cache_dir);
    let builder = match jwt_secret {
        // The crypto service, with the password pepper `run()` read from the
        // process environment: the one place the pepper goes.
        Some(jwt_secret) => {
            tracing::info!("{}", password_pepper::describe(&password_peppers));
            let crypto = impresspress_native::make_jwt_crypto_service(
                jwt_secret.expose().to_string(),
                password_peppers,
            )
            .context("construct crypto service")?;
            builder.crypto(crypto).jwt_secret(jwt_secret)
        }
        None => builder,
    };
    let builder = match hooks.only_blocks {
        Some(names) => builder.only_blocks(names),
        None => builder,
    };
    let builder = (hooks.register_blocks)(builder)
        .map_err(|e| anyhow!("register the application's blocks: {e}"))?;
    let mut wafer = builder.build().context("build impresspress runtime")?;
    (hooks.register_post_build)(&mut wafer, storage)
        .map_err(|e| anyhow!("register the application's post-build blocks: {e}"))?;

    Ok(wafer)
}

/// Read the password pepper from the process environment through `var`,
/// which answers `None` for an unset variable; `run` passes [`env_text`],
/// because `password_pepper::password_peppers` has its own rules for an empty
/// one: a key is unset then, and the requirement is refused. A variable `var`
/// cannot read fails the boot: it is never taken for "no pepper".
///
/// The three `IMPRESSPRESS_PASSWORD_PEPPER_*` variables are infrastructure
/// keys, and the process environment — or the `.env` file `load_dotenv` reads
/// into it — is the only place they come from. `collect_app_env_vars` never
/// collects them (they carry no `__`), so they are never seeded into the
/// variables table, and they are never put on either config surface:
/// `blocks::config` serves an infrastructure key from the boot map only, so a
/// block asking for one through the config client finds nothing. A value that
/// does not parse fails the boot, naming the variable and never echoing a
/// key; see `impresspress_password::pepper` for the rules and for how to
/// generate, rotate and require a key.
pub fn password_peppers_from_env(
    var: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<PasswordPeppers> {
    password_pepper::password_peppers(
        var(password_pepper::PASSWORD_PEPPER_KEY_VAR)?.as_deref(),
        var(password_pepper::PASSWORD_PEPPER_PREVIOUS_KEYS_VAR)?.as_deref(),
        var(password_pepper::PASSWORD_PEPPER_REQUIRED_VAR)?.as_deref(),
    )
    .map_err(|e| anyhow!("{e}"))
}

/// Boot the native runtime through the shared funnel, and refuse a boot in
/// which any block failed to initialize.
///
/// The rule a Cloudflare deploy applies to its `/_deploy/prepare` report:
/// every block's `Init` — where it applies its pending migrations — has to
/// succeed before the server takes a request. A failed migration leaves its
/// block's schema half-applied and unrecorded, so a server that went on would
/// answer requests against tables that do not match its code; a listener that
/// failed its `Init` binds nothing; any other block that failed is unusable
/// until the process restarts, because a failed `Init` stays failed. The error
/// lists every block that failed with its own error, which for a migration
/// names the file and the statement the database refused; the failed file
/// rolled back and stays unrecorded, so the next boot runs it again.
///
/// `build_native_runtime` reads the admin-created grants from the platform
/// database and hands them to `ImpresspressBuilder::wrap_grants` before
/// `build()`, because native seeds and reads everything pre-wafer: the grants
/// are `PreInstalled`.
pub async fn boot_native(wafer: &mut Wafer) -> anyhow::Result<builder::BootReport> {
    let report = builder::boot(
        wafer,
        &NativeBootHooks,
        builder::GrantSource::PreInstalled(
            "build_native_runtime loads them from the platform database into \
             ImpresspressBuilder::wrap_grants before build()",
        ),
        builder::InitPolicy::Reported,
    )
    .await
    .context("boot WAFER runtime")?;
    if report.ok {
        return Ok(report);
    }
    let mut failures: Vec<String> = report
        .blocks
        .iter()
        .filter(|outcome| !outcome.ok)
        .map(|outcome| {
            format!(
                "`{}`: {}",
                outcome.block,
                outcome.error.as_deref().unwrap_or("its Init failed")
            )
        })
        .collect();
    if let Some(error) = report.seed.error.as_deref() {
        failures.push(format!("seed: {error}"));
    }
    Err(anyhow!(
        "refusing to start: the server would serve blocks that did not initialize. \
         Failed:\n  {}",
        failures.join("\n  ")
    ))
}

/// Native [`BootHooks`](builder::BootHooks). Native seeds the variables /
/// block_settings tables pre-wafer (its immutable crypto service and config
/// snapshot need the values at `build()` time), so — like the Cloudflare hook
/// after its eager pre-build config reads — there is nothing left to seed once
/// admin's `Init` has run. The shared `boot` funnel still owns the admin-first
/// ordering; native only needs an
/// empty hook — [`builder::BootHooks`] is deliberately not an `Option`, so a
/// target with nothing to seed says so here rather than by omission — plus the
/// native-only `run_start_lifecycle` + `bind_all` steps it runs after `boot`
/// returns.
pub struct NativeBootHooks;

#[wafer_block::wafer_async_trait]
impl builder::BootHooks for NativeBootHooks {
    async fn seed_after_admin_init(&self, _wafer: &mut Wafer) -> Result<(), builder::SeedError> {
        Ok(())
    }
}
