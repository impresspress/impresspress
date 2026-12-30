//! ImpresspressBuilder — unified WAFER runtime setup for all platforms.
//!
//! Each platform (native, browser WASM, Cloudflare Workers) provides its own
//! service implementations and calls the builder. The builder handles all
//! common registration: service blocks, middleware, feature blocks, router, flow.
//!
//! Split by concern across the `builder/` submodules:
//! - this module — the [`ImpresspressBuilder`] struct, its `Default` impl, and
//!   the fluent config/setter methods.
//! - [`registration`] — the `build()` block-registration method (a second
//!   `impl ImpresspressBuilder` block).
//! - [`boot`] — the one post-build lifecycle: [`boot`], [`InitPolicy`],
//!   [`GrantSource`], [`BootHooks`], and the native-embedding
//!   `register_vector_block` helper.
//! - [`config`] — [`RuntimeConfig`], the one owner of both config surfaces.
//! - [`request_path`] — the hosted target's funnels over [`boot`]: the deploy
//!   funnel, the two request-path builds, the prepare closing sequence, and
//!   the structural config and config source every hosted build uses.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use wafer_core::interfaces::{
    config::service::ConfigService, crypto::service::CryptoService,
    database::service::DatabaseService, image::service::ImageService, llm::service::LlmService,
    logger::service::LoggerService, network::service::NetworkService,
    storage::service::StorageService,
};
use wafer_run::Block;
use wafer_sql_utils::Backend;

use crate::{
    crypto::JwtSecret, features::BlockSettings, routing::OwnAnswer, ExtraRoute, RouteAccess,
};

mod boot;
mod config;
mod prepared;
mod registration;
mod request_path;

pub use boot::{
    boot, BlockInitOutcome, BootError, BootHooks, BootReport, DegradedBlock, GrantSource,
    InitPolicy, SeedError, StepOutcome, DEPLOY_RESPONSE_SCHEMA_VERSION, PREPARE_RUNTIME_PLAN_KEY,
};
pub use config::{fill_config_service, RuntimeConfig, ServiceOnlyKey};
pub use prepared::{AppliedPlanBuilder, PreparedBuildError, PreparedPlanExporter};
/// Re-exported so `impresspress-cloudflare`'s wasm test lane can assert what
/// this crate's own test code cannot: that a runtime built for wasm32 really
/// does carry all six middleware blocks. See
/// [`registration::register_middleware_blocks`].
#[cfg(feature = "wasm")]
pub use registration::register_discovered_blocks;
#[cfg(all(test, feature = "block-fastembed"))]
pub(crate) use registration::required_model_cache_dir;
/// The alias list the builder installs, for `test_support::TestContext` to
/// resolve calls through.
#[cfg(any(test, feature = "test-support"))]
pub(crate) use registration::{granted_llm_router, SERVICE_ALIASES};
pub use registration::{register_middleware_blocks, MIDDLEWARE_BLOCKS};
pub use request_path::{
    add_request_config, boot_deploy_runtime, boot_request_runtime, environment_owns_config_key,
    request_config_source, seal_prepared_plan, structural_runtime_config, warm_config_surfaces,
    DeployBootHooks, PreparedPlanBootHooks, RequestBootHooks, RequestBuild, SealError,
    StructuralConfigInputs, BUILDER_WORKER_VAR_KEYS, PROTECTED_ENV_KEYS,
};

pub struct ImpresspressBuilder {
    database: Option<Arc<dyn DatabaseService>>,
    /// The SQL dialect of [`Self::database`]; set with it, never alone.
    database_backend: Option<Backend>,
    storage: Option<Arc<dyn StorageService>>,
    config: Option<Arc<dyn ConfigService>>,
    /// The synchronous `ctx.config_get` surface, installed on the `Wafer` at
    /// the end of `build()`. Set together with `config` by
    /// [`RuntimeConfig::install`] — never separately.
    config_snapshot: HashMap<String, String>,
    crypto: Option<Arc<dyn CryptoService>>,
    network: Option<Arc<dyn NetworkService>>,
    logger: Option<Arc<dyn LoggerService>>,
    block_settings: Arc<std::sync::RwLock<BlockSettings>>,
    /// The token secret's cell, shared with the router. `build()` refuses a
    /// builder without one. The cell is full from the start
    /// ([`Self::jwt_secret`]) except on a target whose boot seeds the secret
    /// ([`Self::jwt_secret_from_seeding`]).
    jwt_secret: Option<Arc<OnceLock<JwtSecret>>>,
    block_configs: Vec<(String, serde_json::Value)>,
    /// Overrides applied after built-in flow registration. Needed when an
    /// application intentionally replaces a config that `register_site_main`
    /// installs near the end of `build()`.
    final_block_configs: Vec<(String, serde_json::Value)>,
    /// Deployment-owned external WRAP grants. Block-declared grants remain
    /// sourced from `BlockInfo`; these are applied before `Wafer::seal()`.
    wrap_grants: Vec<wafer_run::ResourceGrant>,
    /// Deployment-owned grants imported from a prepared plan (for example
    /// admin-created grants captured from D1 during candidate preparation).
    deployment_wrap_grants: Vec<wafer_run::ResourceGrant>,
    extra_blocks: Vec<(String, Arc<dyn Block>)>,
    /// Additional LLM backends to register on the `MultiBackendLlmService`
    /// router backing `wafer-run/llm`. Each entry is `(label, service)` and
    /// follows the same order semantics as `MultiBackendLlmService::register`:
    /// first match on `claims_backend` wins. On native builds with the `llm`
    /// feature enabled, `"provider"` is auto-registered first, so HTTP
    /// providers (OpenAI/Anthropic/etc.) take precedence over any backend
    /// added here for overlapping `backend_id`s.
    extra_llm_services: Vec<(String, Arc<dyn LlmService>)>,
    /// Additional `ImageService` backends to register on the
    /// `MultiBackendImageService` router backing `wafer-run/image`. Same
    /// shape and order semantics as `extra_llm_services`. No built-in
    /// provider on native — the prototype's only backend is
    /// `BrowserImageService` from `impresspress-web`.
    extra_image_services: Vec<(String, Arc<dyn ImageService>)>,
    /// Routes registered by downstream projects via `add_route`. Checked
    /// after built-in `ROUTES` — built-ins always win on prefix collision.
    extra_routes: Vec<ExtraRoute>,
    /// Filesystem path to the SQLite database.
    ///
    /// Only used by the `native-embedding` feature to open a dedicated
    /// `rusqlite::Connection` for `SqliteVecService`. Kept as `Option<String>`
    /// (rather than feature-gated) so platforms can always pass it; the
    /// field is simply ignored when the feature is off.
    sqlite_db_path: Option<String>,
    /// Directory the native ONNX embedding model's weights are cached in
    /// (downloaded there on first use).
    ///
    /// Only used by the `block-fastembed` feature (`impresspress/fastembed`,
    /// which `native-embedding` implies). Kept as `Option` (rather than
    /// feature-gated) so platforms can always pass it; a build with the
    /// feature on and no directory is refused.
    model_cache_dir: Option<std::path::PathBuf>,
    /// Browser-side `VectorService` and `EmbeddingService`, each registered on
    /// its own: `build()` registers `wafer-run/vector` over the vector
    /// service and `impresspress/transformers-embed` over the embedding
    /// service. The native `register_vector_block` path is gated behind the
    /// `native-embedding` feature.
    extra_vector_service: Option<Arc<dyn wafer_core::interfaces::vector::service::VectorService>>,
    extra_embedding_service:
        Option<Arc<dyn wafer_core::interfaces::vector::service::EmbeddingService>>,
    /// Per-block env-config source consulted on first init. Defaults to an
    /// empty [`wafer_run::StaticConfigSource`] if unset — sufficient for
    /// blocks that declare no required config or that read their config from
    /// `RuntimeContext::block_configs` (composite/uses). Native consumers
    /// should pass `EnvConfigSource`; cloudflare consumers pass
    /// `DatabaseConfigSource`.
    config_source: Option<Arc<dyn wafer_run::ConfigSource>>,
    /// The runtime's read of the `variables` table, handed to the config
    /// block at registration. A fresh one unless the caller supplies its own
    /// ([`Self::variables_snapshot`]) — which a target whose config source
    /// reads the same table must do, so the two share one read.
    variables_snapshot: Arc<crate::config_source::VariablesSnapshot>,
    /// See [`Self::init_wait`].
    init_wait: wafer_run::InitWait,
    /// See [`Self::only_blocks`].
    only_blocks: Option<&'static [&'static str]>,
    /// See [`Self::own_answers`].
    own_answers: Option<&'static [OwnAnswer]>,
}

impl Default for ImpresspressBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ImpresspressBuilder {
    pub fn new() -> Self {
        Self {
            database: None,
            database_backend: None,
            storage: None,
            config: None,
            config_snapshot: HashMap::new(),
            crypto: None,
            network: None,
            logger: None,
            block_settings: Arc::new(std::sync::RwLock::new(BlockSettings::from_map(
                HashMap::new(),
            ))),
            jwt_secret: None,
            block_configs: Vec::new(),
            final_block_configs: Vec::new(),
            wrap_grants: Vec::new(),
            deployment_wrap_grants: Vec::new(),
            extra_blocks: Vec::new(),
            extra_llm_services: Vec::new(),
            extra_image_services: Vec::new(),
            extra_routes: Vec::new(),
            sqlite_db_path: None,
            model_cache_dir: None,
            extra_vector_service: None,
            extra_embedding_service: None,
            config_source: None,
            variables_snapshot: Arc::default(),
            init_wait: wafer_run::InitWait::Await,
            only_blocks: None,
            own_answers: None,
        }
    }

    /// Run only these blocks, and no accounts. Without this call a runtime has
    /// every block of its build.
    ///
    /// Each name is an application block of this build
    /// ([`crate::blocks::application_blocks`]) or one given with
    /// [`Self::extra_block`]; `build()` refuses a name nothing has, and an
    /// added block that is not named. The platform's tables keep an owner
    /// ([`PlatformTables`](crate::platform_state::block::PlatformTables)).
    /// A `wafer.lock`, and blocks and flows in the working directory, are not
    /// looked for. `/health` and the styles and scripts of every page belong to
    /// `impresspress/system`: a block of this build with public pages requires
    /// it, and `seal` says so when it is not named.
    ///
    /// Nobody can sign in: no token, cookie or API key is read, and the only
    /// addresses are the public ones of the named blocks and
    /// [`Self::own_answers`]. So a token secret is refused, as is a route that
    /// is not public, is not an [`ExtraRoute::refined`] one, or goes to a block
    /// that is not named: an address exists when a named block declares it. A block registered
    /// on the built runtime can be called by other blocks, but no route can
    /// lead to it. No crypto service is asked for: a named block that needs one
    /// requires it, and `seal` says so. A named block runs even if a stored
    /// setting switched it off.
    pub fn only_blocks(mut self, names: &'static [&'static str]) -> Self {
        self.only_blocks = Some(names);
        self
    }

    /// Which answers of its own a runtime of [`Self::only_blocks`] has. All but
    /// [`OwnAnswer::AgentCard`] without this call, and `build()` refuses that
    /// one: no agent answers there.
    pub fn own_answers(mut self, answers: &'static [OwnAnswer]) -> Self {
        self.own_answers = Some(answers);
        self
    }

    /// The runtime's database service and the SQL dialect it speaks, given
    /// together so a target cannot name one without the other.
    ///
    /// The dialect is what [`RuntimeConfig::install`] publishes as
    /// [`crate::migration_helper::DATABASE_TYPE_KEY`] on both config
    /// surfaces, so this is called **once, before** `install`; `build()`
    /// refuses a builder whose database's dialect is not the published one
    /// (a database given after `install`, or swapped for another).
    pub fn database(mut self, svc: Arc<dyn DatabaseService>, backend: Backend) -> Self {
        self.database = Some(svc);
        self.database_backend = Some(backend);
        self
    }

    /// The dialect given with [`Self::database`], if it has been called.
    pub(super) fn database_backend(&self) -> Option<Backend> {
        self.database_backend
    }

    pub fn storage(mut self, svc: Arc<dyn StorageService>) -> Self {
        self.storage = Some(svc);
        self
    }

    /// Both config surfaces at once. Private on purpose: the only way in is
    /// [`RuntimeConfig::install`], which cannot hand over one surface without
    /// the other.
    fn with_config_surfaces(
        mut self,
        svc: Arc<dyn ConfigService>,
        snapshot: HashMap<String, String>,
    ) -> Self {
        self.config = Some(svc);
        self.config_snapshot = snapshot;
        self
    }

    pub fn crypto(mut self, svc: Arc<dyn CryptoService>) -> Self {
        self.crypto = Some(svc);
        self
    }

    pub fn network(mut self, svc: Arc<dyn NetworkService>) -> Self {
        self.network = Some(svc);
        self
    }

    pub fn logger(mut self, svc: Arc<dyn LoggerService>) -> Self {
        self.logger = Some(svc);
        self
    }

    /// Set the initial [`BlockSettings`] for the runtime.
    ///
    /// The settings are stored behind an `Arc<RwLock<…>>` so that consumers
    /// who can't fully populate them at `build()` time can update the snapshot
    /// later via [`Self::block_settings_handle`] (e.g. the browser/OPFS build
    /// reads block_settings rows from the DB only AFTER `init_block(admin)`
    /// has created the table). Builds that have the final settings up-front
    /// can just call this once and ignore the handle.
    pub fn block_settings(self, settings: BlockSettings) -> Self {
        *self
            .block_settings
            .write()
            .expect("BlockSettings RwLock poisoned during build configuration") = settings;
        self
    }

    /// Return a shared handle to the runtime's [`BlockSettings`] snapshot.
    ///
    /// Use this when block_settings can only be loaded *after* the wafer is
    /// built and `init_block(admin)` has created the backing table. Writes
    /// through the handle are visible to the router's `FeatureConfig`
    /// (which holds the same `Arc<RwLock<BlockSettings>>`), so the blocks
    /// [`boot`] initializes after the seed hook see enablement state that
    /// matches the loaded rows. The handle remains valid for the lifetime of
    /// the wafer.
    pub fn block_settings_handle(&self) -> Arc<std::sync::RwLock<BlockSettings>> {
        self.block_settings.clone()
    }

    /// The deployment's token secret, which the router checks every
    /// request's credential with. Required: `build()` refuses a builder that
    /// has neither this nor [`Self::jwt_secret_from_seeding`], unless it runs
    /// without accounts ([`Self::only_blocks`]).
    ///
    /// The crypto service signs with the same secret, and both config
    /// surfaces publish it ([`RuntimeConfig`]) for the code that reads it
    /// from a request's context ([`JwtSecret::from_ctx`]).
    pub fn jwt_secret(mut self, secret: JwtSecret) -> Self {
        self.jwt_secret = Some(Arc::new(OnceLock::from(secret)));
        self
    }

    /// [`Self::jwt_secret`] for a target that has no secret to give yet: in
    /// the browser it is a row that [`boot`] seeds, after `build()`.
    ///
    /// The seeding hook fills the returned cell, and until it does the router
    /// answers every request `Unavailable`. The cell belongs to this
    /// builder's runtime and takes one value.
    pub fn jwt_secret_from_seeding(mut self) -> (Self, Arc<OnceLock<JwtSecret>>) {
        let cell = Arc::new(OnceLock::new());
        self.jwt_secret = Some(Arc::clone(&cell));
        (self, cell)
    }

    pub fn extra_block(mut self, name: impl Into<String>, block: Arc<dyn Block>) -> Self {
        self.extra_blocks.push((name.into(), block));
        self
    }

    /// Register an additional `LlmService` backend on the router backing
    /// `wafer-run/llm`. The `label` is used in log/tracing output and must be
    /// unique across registrations (collision is not enforced — later
    /// registrations simply lose to earlier ones on overlapping
    /// `backend_id`s). The backend itself decides which `backend_id`s it
    /// claims via `claims_backend`.
    ///
    /// On native builds with the `llm` feature enabled, the built-in
    /// `"provider"` backend is registered first (in `build()`) and therefore
    /// takes precedence over services added via this method for overlapping
    /// `backend_id`s. This is the expected ordering: HTTP providers win over
    /// browser-only backends on native.
    ///
    /// On wasm32 builds (where the `llm` feature is off), the router is still
    /// created and the `wafer-run/llm` service block is still registered —
    /// it just contains only the backends passed in via this setter.
    pub fn llm_service(mut self, label: impl Into<String>, service: Arc<dyn LlmService>) -> Self {
        self.extra_llm_services.push((label.into(), service));
        self
    }

    /// Register an additional `ImageService` backend on the router backing
    /// `wafer-run/image`. Mirrors `llm_service` — `label` is for tracing,
    /// dispatch is by `claims_backend`. Order semantics: first
    /// `claims_backend` match wins.
    pub fn image_service(
        mut self,
        label: impl Into<String>,
        service: Arc<dyn ImageService>,
    ) -> Self {
        self.extra_image_services.push((label.into(), service));
        self
    }

    /// Inject a browser-side `VectorService` (e.g. `BrowserVectorService` from
    /// `impresspress-browser`). `build()` registers `wafer-run/vector` over it.
    /// Mutually exclusive with the `native-embedding` feature path — both
    /// produce `wafer-run/vector`, and `build()` fails on the second register.
    pub fn vector_service(
        mut self,
        svc: Arc<dyn wafer_core::interfaces::vector::service::VectorService>,
    ) -> Self {
        self.extra_vector_service = Some(svc);
        self
    }

    /// Inject a browser-side `EmbeddingService` (e.g. `BrowserEmbeddingService`
    /// from `impresspress-browser`). `build()` registers
    /// `impresspress/transformers-embed` over it. Refused in a build with the
    /// `block-fastembed` feature, whose `impresspress/fastembed` already serves
    /// `embedding@v1`.
    pub fn embedding_service(
        mut self,
        svc: Arc<dyn wafer_core::interfaces::vector::service::EmbeddingService>,
    ) -> Self {
        self.extra_embedding_service = Some(svc);
        self
    }

    /// Supply the runtime's [`wafer_run::ConfigSource`] for lazy per-block
    /// env-config loading. If not provided, defaults to an empty
    /// [`wafer_run::StaticConfigSource`] — sufficient for blocks that declare
    /// no required config or that read their config from
    /// `RuntimeContext::block_configs` (composite/uses). Native consumers
    /// should pass `EnvConfigSource`; cloudflare consumers pass
    /// `DatabaseConfigSource`.
    pub fn config_source(mut self, source: Arc<dyn wafer_run::ConfigSource>) -> Self {
        self.config_source = Some(source);
        self
    }

    /// Supply the runtime's [`VariablesSnapshot`](crate::config_source::VariablesSnapshot):
    /// the one memoized read of the `variables` table the config block serves
    /// `CONFIG_GET` from. A target whose [`Self::config_source`] reads that
    /// table too (Cloudflare's `DatabaseConfigSource`) creates the snapshot
    /// first and passes it to both, so a build reads the table once and a
    /// warm request not at all. Without this call the builder creates one,
    /// which is right for a target whose config source does not read the
    /// table (native's static map, the browser's shared one).
    pub fn variables_snapshot(
        mut self,
        snapshot: Arc<crate::config_source::VariablesSnapshot>,
    ) -> Self {
        self.variables_snapshot = snapshot;
        self
    }

    /// What a dispatch does on reaching a block whose `Init` has not
    /// succeeded ([`wafer_run::InitWait`]). [`wafer_run::InitWait::Await`]
    /// unless set: run the `Init` in the dispatch, which is right for a host
    /// that never stops a request part-way (native, the browser).
    /// [`wafer_run::InitWait::Refuse`] for a host that may (Cloudflare
    /// Workers): only `boot` initializes, and a dispatch to an unsettled
    /// block answers `Unavailable`. [`super::InitPolicy::Serving`] requires
    /// it.
    pub fn init_wait(mut self, mode: wafer_run::InitWait) -> Self {
        self.init_wait = mode;
        self
    }

    /// The mode [`Self::init_wait`] set: what the runtime `build()` makes will
    /// do on reaching a block whose `Init` has not succeeded.
    pub fn configured_init_wait(&self) -> wafer_run::InitWait {
        self.init_wait
    }

    pub fn block_config(mut self, name: impl Into<String>, config: serde_json::Value) -> Self {
        self.block_configs.push((name.into(), config));
        self
    }

    /// Apply a block config after built-in flow registration has completed.
    ///
    /// Use this for deliberate final overrides such as an application's
    /// top-level router catch-all. Unlike post-build mutation, this declaration
    /// is visible to prepared-plan export/import and target parity checks.
    pub fn final_block_config(
        mut self,
        name: impl Into<String>,
        config: serde_json::Value,
    ) -> Self {
        self.final_block_configs.push((name.into(), config));
        self
    }

    /// Supply deployment-owned external WRAP grants without a runtime DB read.
    pub fn wrap_grants(mut self, grants: Vec<wafer_run::ResourceGrant>) -> Self {
        self.wrap_grants = grants;
        self
    }

    /// Register a downstream-project route that dispatches to a custom block.
    ///
    /// Built-in impresspress routes take priority — an extra route with the same
    /// prefix as a built-in (e.g. `/b/auth/`) is ignored. To disable a
    /// built-in route, turn off its feature flag.
    ///
    /// `access` declares the auth tier:
    /// - [`RouteAccess::Public`] — no auth check.
    /// - [`RouteAccess::Authenticated`] — a request with no identity is sent
    ///   to login (a browser page) or refused `401` (an API call).
    /// - [`RouteAccess::Admin`] — as `Authenticated`, and an identity without
    ///   the `admin` role is refused `403`.
    pub fn add_route(
        mut self,
        prefix: impl Into<String>,
        block_name: impl Into<String>,
        access: RouteAccess,
    ) -> Self {
        self.extra_routes
            .push(ExtraRoute::new(prefix, block_name, access));
        self
    }

    /// Register a route that was made elsewhere: a block that knows its own
    /// routes hands them over whole.
    pub fn add_extra_route(mut self, route: ExtraRoute) -> Self {
        self.extra_routes.push(route);
        self
    }

    /// Register a route whose block's endpoint declarations ARE its
    /// authorization model: `access` is a floor, and any path under `prefix`
    /// that the block has not declared a `BlockEndpoint` for requires a
    /// logged-in caller.
    ///
    /// [`Self::add_route`] is the right call for a catch-all block that
    /// serves paths it never declares. This one is for a block whose code the
    /// host did not write — the dev sandbox's compiled guests — where an
    /// undeclared path must not inherit a permissive prefix tier. See
    /// [`ExtraRoute`]'s doc comment.
    pub fn add_refined_route(
        mut self,
        prefix: impl Into<String>,
        block_name: impl Into<String>,
        access: RouteAccess,
    ) -> Self {
        self.extra_routes
            .push(ExtraRoute::refined(prefix, block_name, access));
        self
    }

    /// Set the filesystem path to the SQLite database file.
    ///
    /// Only consumed by the `native-embedding` feature to open a second
    /// `rusqlite::Connection` for the `SqliteVecService` backing
    /// `wafer-run/vector`. SQLite supports multi-connection access in WAL
    /// mode, so sharing the underlying file is safe. Without this path,
    /// `native-embedding` cannot register the vector runtime block — the
    /// `build()` call will return an error.
    pub fn sqlite_db_path(mut self, path: impl Into<String>) -> Self {
        self.sqlite_db_path = Some(path.into());
        self
    }

    /// Set the directory the native ONNX embedding model is cached in.
    ///
    /// Consumed by the `block-fastembed` feature (which `native-embedding`
    /// implies), whose `FastembedService` downloads the model there on first
    /// use. Without it, a build with the feature on returns an error: the
    /// directory is the embedder's to choose, and `wafer-block-fastembed`
    /// reads none of its own.
    pub fn model_cache_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.model_cache_dir = Some(dir.into());
        self
    }
}
