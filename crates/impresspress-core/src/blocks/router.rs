//! Impresspress router block — delegates to the shared `impresspress_core` pipeline.
//!
//! This block replaces the individual per-feature flow definitions (auth, admin,
//! files, etc.) by routing all API requests through `crate::handle_request()`.
//! The WAFER flow engine still provides middleware (CORS, security headers) via
//! `wafer-run/infra`, but routing, feature gates, admin checks, and JWT validation
//! are handled by the shared pipeline.

use std::sync::{Arc, OnceLock};

use wafer_run::{
    context::Context, Block, BlockInfo, InputStream, InstanceMode, LifecycleEvent, Message,
    OutputStream, WaferError,
};

use crate::{
    crypto::JwtSecret,
    features::FeatureConfig,
    http::err_unavailable,
    routing::{ExtraRoute, NamedBlocks},
};

/// The name the router block registers and reports under.
pub const ROUTER_BLOCK_ID: &str = "impresspress/router";

/// Whom a runtime can recognise.
pub(crate) enum Callers {
    /// The holder of an account, by the token secret every request's
    /// credential is checked with.
    ///
    /// Filled when the runtime is built, except in the browser: there the
    /// secret is a row the boot seeds, so the cell is empty until the seeding
    /// hook fills it ([`ImpresspressBuilder::jwt_secret_from_seeding`]).
    /// While it is empty no request reaches the pipeline.
    ///
    /// [`ImpresspressBuilder::jwt_secret_from_seeding`]: crate::builder::ImpresspressBuilder::jwt_secret_from_seeding
    Accounts(Arc<OnceLock<JwtSecret>>),
    /// Nobody: the runtime has no accounts and only these blocks. Made by
    /// [`ImpresspressBuilder::only_blocks`] alone.
    ///
    /// [`ImpresspressBuilder::only_blocks`]: crate::builder::ImpresspressBuilder::only_blocks
    Nobody(NamedBlocks),
}

/// The impresspress router block — dispatches all API requests via the shared
/// `crate::handle_request()` pipeline.
pub struct ImpresspressRouterBlock {
    callers: Callers,
    features: Arc<dyn FeatureConfig>,
    /// BlockInfo for all registered impresspress blocks — used by the discovery
    /// endpoints (`/openapi.json`, `/.well-known/agent.json`). Populated from
    /// `Wafer::block_infos()` after all blocks are registered — the runtime's
    /// own declarations, shared with `impresspress/body-limit`, never copied.
    block_infos: Arc<[Arc<BlockInfo>]>,
    /// Runtime-added routes from downstream projects (see `ImpresspressBuilder::add_route`).
    /// Built-in `ROUTES` take priority — see `routing::route_to_block`.
    extra_routes: Arc<Vec<ExtraRoute>>,
}

impl ImpresspressRouterBlock {
    /// Construct a router with no extra routes (backward-compatible).
    pub fn new(
        jwt_secret: Arc<OnceLock<JwtSecret>>,
        features: Arc<dyn FeatureConfig>,
        block_infos: impl Into<Arc<[Arc<BlockInfo>]>>,
    ) -> Self {
        Self::with_extra_routes(jwt_secret, features, block_infos, Vec::new())
    }

    /// Construct a router with project-registered extra routes appended after
    /// the built-in `ROUTES` table.
    pub fn with_extra_routes(
        jwt_secret: Arc<OnceLock<JwtSecret>>,
        features: Arc<dyn FeatureConfig>,
        block_infos: impl Into<Arc<[Arc<BlockInfo>]>>,
        extra_routes: Vec<ExtraRoute>,
    ) -> Self {
        Self::for_callers(
            Callers::Accounts(jwt_secret),
            features,
            block_infos,
            Arc::new(extra_routes),
        )
    }

    /// Construct a router that recognises `callers`, sharing an
    /// already-`Arc`'d route list.
    ///
    /// `impresspress/body-limit` is built from the same list and the same
    /// declarations — it judges the path on its audit rows the way this block
    /// routes — so the builder shares one allocation of each rather than
    /// cloning them per block.
    pub(crate) fn for_callers(
        callers: Callers,
        features: Arc<dyn FeatureConfig>,
        block_infos: impl Into<Arc<[Arc<BlockInfo>]>>,
        extra_routes: Arc<Vec<ExtraRoute>>,
    ) -> Self {
        Self {
            callers,
            features,
            block_infos: block_infos.into(),
            extra_routes,
        }
    }
}

#[wafer_block::wafer_async_trait]
impl Block for ImpresspressRouterBlock {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(
            ROUTER_BLOCK_ID,
            "0.0.1",
            "http-handler@v1",
            "Impresspress shared router — delegates to impresspress-core pipeline",
        )
        .instance_mode(InstanceMode::Singleton)
        .category(wafer_run::BlockCategory::Infrastructure)
    }

    async fn lifecycle(
        &self,
        _ctx: &dyn Context,
        _event: LifecycleEvent,
    ) -> Result<(), WaferError> {
        Ok(()) // No-op — individual blocks handle their own lifecycle
    }

    async fn handle(&self, ctx: &dyn Context, msg: Message, input: InputStream) -> OutputStream {
        let jwt_secret = match &self.callers {
            Callers::Accounts(jwt_secret) => jwt_secret,
            Callers::Nobody(named) => {
                return crate::pipeline::handle_request_from_nobody(
                    ctx,
                    msg,
                    input,
                    named,
                    self.features.as_ref(),
                    &self.block_infos,
                    &self.extra_routes,
                )
                .await;
            }
        };

        // Without the secret no credential can be checked, and answering as
        // anonymous would tell a signed-in caller they are signed out.
        let Some(jwt_secret) = jwt_secret.get() else {
            return err_unavailable("The server is starting. Try again in a moment.");
        };

        // Resolve auth token from Authorization header or auth_token cookie.
        // `cookie_authenticated` records WHICH source resolved it — this is
        // the one place in the pipeline that knows the difference, so it's
        // forwarded to `handle_request` for the CSRF origin policy
        // (`crate::csrf::enforce_origin_policy`): a credential that came from
        // the cookie fallback is exactly the case a cross-site page can ride
        // ambiently; a real `Authorization: Bearer` header is not.
        let auth_header = msg.header("authorization");
        let (auth_value, cookie_authenticated) = if !auth_header.is_empty() {
            (Some(auth_header.to_string()), false)
        } else {
            let cookie_token = msg.cookie("auth_token");
            if !cookie_token.is_empty() {
                (Some(format!("Bearer {cookie_token}")), true)
            } else {
                (None, false)
            }
        };

        crate::handle_request(
            ctx,
            msg,
            input,
            auth_value.as_deref(),
            jwt_secret,
            cookie_authenticated,
            self.features.as_ref(),
            &self.block_infos,
            &self.extra_routes,
        )
        .await
    }
}
