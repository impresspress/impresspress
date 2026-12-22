//! `ProviderAdmin` — the provider-management seam the LLM feature block holds.
//!
//! The block's chat / model-listing / status traffic goes through the
//! `wafer-run/llm` service block via `ctx.call_block` (the
//! `MultiBackendLlmService` router), so `LlmBlock` does NOT need a concrete
//! `LlmService` handle. What it does need directly is the *provider-admin*
//! surface — `configure`, `providers_snapshot`, `discover_models` — used by
//! the provider CRUD endpoints and `lifecycle(Init)` to keep the in-memory
//! router in sync with the DB.
//!
//! Splitting this surface into its own trait lets `LlmBlock` hold
//! `Arc<dyn ProviderAdmin>` instead of the concrete, `reqwest`/`tokio`-backed
//! `ProviderLlmService`. That shrinks the `llm` cargo feature to "native
//! provider backend" and lets the block (`block-llm`) compile on wasm32,
//! where [`NoopProviderAdmin`] stands in — browser targets configure their
//! providers entirely in `BrowserLlmService`, so the admin surface is a no-op
//! there.

use async_trait::async_trait;
use wafer_core::interfaces::llm::service::{LlmError, ModelInfo};

use super::providers::config::ProviderConfig;

/// Provider-management operations the LLM feature block drives directly.
///
/// `MaybeSend + MaybeSync` mirrors the `LlmService` bound: `Send + Sync` on
/// native, unbounded on wasm32 (where the block is single-threaded and the
/// futures need not be `Send`).
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ProviderAdmin: wafer_run::MaybeSend + wafer_run::MaybeSync {
    /// Whether this runtime holds a provider router that can be configured
    /// at all.
    ///
    /// This is the *capability* question, and the provider CRUD handlers ask
    /// it before they touch the database: a runtime that answers `false`
    /// refuses create / update / delete / discover with `Unimplemented`
    /// (501) rather than persisting a row that nothing will ever load.
    /// [`configure`](ProviderAdmin::configure) answering `Err` is the same
    /// fact discovered one step later, on the reload — the two must not
    /// disagree, which is what `routes::providers`'s `inert_router_tests`
    /// pins for both implementations.
    fn manages_providers(&self) -> bool;

    /// Replace the live provider set in the in-memory router. Called on the
    /// block's `lifecycle(Init)` and after every provider CRUD write so the
    /// next chat request routes against the current configuration.
    ///
    /// `Err(LlmError::NotSupported)` when there is no router to configure.
    /// This used to return `()`, so [`NoopProviderAdmin`] silently accepted
    /// every configuration and the CRUD handlers answered a green 200 over a
    /// router that had done nothing with it.
    fn configure(&self, providers: Vec<ProviderConfig>) -> Result<(), LlmError>;

    /// Read-only snapshot of the configured providers. Used to resolve the
    /// legacy default-provider alias into a concrete enabled backend_id
    /// without re-reading the DB on every request.
    fn providers_snapshot(&self) -> Vec<ProviderConfig>;

    /// Whether `backend_id` is one of the remote HTTP providers this router
    /// is configured with. The provider hosts the models: neither
    /// `load_model` nor `unload_model` is implemented for them, so the models
    /// page offers neither and the routes refuse both.
    fn hosts_remotely(&self, backend_id: &str) -> bool {
        self.providers_snapshot()
            .iter()
            .any(|provider| provider.name == backend_id)
    }

    /// Ask `provider`'s `/models` endpoint which models it serves. Always a
    /// request to the provider, whatever `provider.models` holds, and the
    /// provider need not be part of the live set (a disabled one can be
    /// asked). `provider.api_key` is the resolved key to send, if any.
    ///
    /// The live set is not touched: the caller stores the list and reloads.
    async fn discover_models(
        &self,
        provider: &ProviderConfig,
    ) -> Result<Vec<ModelInfo>, DiscoveryError>;
}

/// Why a provider did not yield a model list.
///
/// Each variant is a different thing for the operator to put right, which is
/// why this is not an `LlmError`: that type has one `BackendError` for every
/// status a provider answers. The strings are for the log: a transport error or
/// a provider's error body can name hosts and accounts, and must not be
/// returned to a client.
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    /// The protocol has no model listing this router can read, or there is no
    /// router at all.
    #[error("model discovery is not supported")]
    NotSupported,
    /// The endpoint may not be called ([`crate::util::validate_url_value`]).
    #[error("endpoint refused: {0}")]
    EndpointRefused(String),
    /// No answer: the connection failed, timed out or broke off.
    #[error("provider unreachable: {0}")]
    Unreachable(String),
    /// The provider answered with an HTTP error status.
    #[error("provider answered {status}: {body}")]
    Status { status: u16, body: String },
    /// The provider answered 2xx with something that is not a model list.
    #[error("unreadable model list: {0}")]
    NotAModelList(String),
}

/// No-op `ProviderAdmin` for targets without the native HTTP provider backend
/// (`feature = "llm"` off, e.g. wasm32 / browser). The browser path configures
/// its providers inside `BrowserLlmService`; the feature block's provider CRUD
/// and discovery endpoints are admin-only and have no browser surface.
///
/// It is inert, and it says so: `manages_providers` is `false`, `configure`
/// and `discover_models` report `NotSupported`, and `providers_snapshot` is
/// empty. Saying so is the whole point — an inert handle whose `configure`
/// returned `()` let the CRUD handlers persist a provider row and answer 200
/// while nothing downstream had been told about it.
///
/// The routes stay **declared** on every target regardless: which handle a
/// deployment holds is a runtime fact, and `blocks::all_block_infos` builds
/// the published surface from a `NoopProviderAdmin` block, so deriving the
/// endpoint set from the handle would delete the provider rows from
/// `llm.openapi.json` and `llm.endpoints.json` in every snapshot build and
/// leave the published contract describing the snapshot's build rather than
/// any real deployment.
pub struct NoopProviderAdmin;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ProviderAdmin for NoopProviderAdmin {
    fn manages_providers(&self) -> bool {
        false
    }

    fn configure(&self, _providers: Vec<ProviderConfig>) -> Result<(), LlmError> {
        Err(LlmError::NotSupported)
    }

    fn providers_snapshot(&self) -> Vec<ProviderConfig> {
        Vec::new()
    }

    async fn discover_models(
        &self,
        _provider: &ProviderConfig,
    ) -> Result<Vec<ModelInfo>, DiscoveryError> {
        Err(DiscoveryError::NotSupported)
    }
}
