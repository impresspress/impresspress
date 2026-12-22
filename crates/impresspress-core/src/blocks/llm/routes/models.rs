//! Models endpoints (aggregated via wafer-run/llm service block).
//!
//! The service block aggregates `list_models` across every registered
//! `LlmService` impl in its router. `status` / `load` / `unload` are
//! per-(backend_id, model_id) ops forwarded verbatim. These handlers only
//! marshal HTTP ⇄ service-block JSON — no business logic here.

use futures::StreamExt;
use wafer_core::clients::llm::{
    self as llm_client, LoadModelRequest, StatusRequest, UnloadModelRequest,
};
use wafer_run::{context::Context, ErrorCode, Message, OutputStream, WaferError};

use super::streaming::sse_json_response;
use crate::{
    blocks::{
        crud,
        llm::{
            contracts::{
                ModelInfoView, ModelListResponse, ModelStateView, ModelStatusResponse,
                ModelStatusView, ModelUnloadResponse,
            },
            provider_admin::ProviderAdmin,
            LlmBlock,
        },
    },
    http::{err_bad_request, ok_json, ResponseBuilder},
    ui::components::{self, BadgeVariant},
};

/// `(backend_id, model_id)` as bound by the block's route table for
/// `/b/llm/api/models/{backend_id}/{model_id}/...`. Either is empty when the
/// request matched no row.
fn extract_model_path(msg: &Message) -> (String, String) {
    (
        msg.var("backend_id").to_string(),
        msg.var("model_id").to_string(),
    )
}

/// `GET /b/llm/api/models` — aggregated list across all registered LLM
/// backends. Authenticated (any logged-in user).
pub(in crate::blocks::llm) async fn list_models(
    _block: &LlmBlock,
    ctx: &dyn Context,
    _msg: &Message,
) -> OutputStream {
    match llm_client::list_models(ctx).await {
        Ok(models) => ok_json(&ModelListResponse {
            models: models.into_iter().map(ModelInfoView::from).collect(),
        }),
        Err(e) => crud::db_error_internal(e, "llm list_models failed"),
    }
}

/// Answer a service refusal with the classification it already carries.
///
/// `wafer-core`'s llm handler maps each `LlmError` onto a code before it
/// crosses the block boundary: `InvalidRequest` → `InvalidArgument` (what
/// `providers::service::status` answers for an unknown backend),
/// `ModelNotFound` → `NotFound`, `NotSupported` → `Unimplemented`. All three
/// handlers below used to discard that with a blanket `err_internal`, so a
/// caller naming a backend that does not exist was told the site had failed —
/// what the 2026-09-10 live run recorded as 500s on non-existent ids.
///
/// Everything except the caller-actionable `InvalidArgument` and
/// `Unimplemented` goes through `crud::db_error`, which is the only place in
/// `blocks/` allowed to map an error by hand (`tests/error_door.rs` enforces
/// that). It is also what makes the rest correct rather than merely
/// classified:
///
/// - a `NotFound` answers with OUR label, so the runtime's
///   `"block not found: wafer-run/llm"` — what a deployment missing the llm
///   service block produces — is never echoed to a caller;
/// - a `PermissionDenied` is sanitized to `"Access denied"` and logged, rather
///   than publishing which `ResourceGrant` and table were refused;
/// - a `BackendError`, a network fault, or a provider-credential failure stays
///   an internal error: sanitized, logged, with a correlation id. A wrong
///   provider API key is an operator's problem, and answering the caller 401
///   would read as their own session expiring.
///
/// `Unimplemented` is the backend saying it has no such operation: a 501
/// naming that, since retrying or looking for a fault here is no use.
fn llm_service_error(context: &str, error: WaferError) -> OutputStream {
    match error.code {
        ErrorCode::Unimplemented => operation_unsupported(),
        ErrorCode::InvalidArgument | ErrorCode::FailedPrecondition => {
            err_bad_request(&error.message)
        }
        _ => crud::db_error(error, "Model not found", context),
    }
}

/// The refusal of a load or unload the model's backend does not implement.
fn operation_unsupported() -> OutputStream {
    OutputStream::error(WaferError::new(
        ErrorCode::Unimplemented,
        "This model's backend does not support that operation",
    ))
}

/// Refuse to load or unload a model a remote provider hosts, before the
/// service is called. The service would refuse too, but a load refuses inside
/// its stream, after the response has started as a 200.
fn require_local_model(admin: &dyn ProviderAdmin, backend_id: &str) -> Result<(), OutputStream> {
    if !admin.hosts_remotely(backend_id) {
        return Ok(());
    }
    Err(OutputStream::error(WaferError::new(
        ErrorCode::Unimplemented,
        format!("\"{backend_id}\" hosts its own models: there is nothing to load or unload here"),
    )))
}

pub(in crate::blocks::llm) async fn model_status(
    _block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let (backend_id, model_id) = extract_model_path(msg);
    if backend_id.is_empty() || model_id.is_empty() {
        return err_bad_request("Missing backend_id or model_id");
    }
    let req = StatusRequest {
        backend_id,
        model_id,
    };
    // One URL, two representations chosen by `HX-Request`: a cache must key
    // on it, or the page's badge and an API caller's JSON could be served to
    // each other.
    let response = ResponseBuilder::new().set_header("Vary", "HX-Request");
    if crate::ui::is_htmx(msg) {
        return response.body(
            status_cell(ctx, &req).await.into_string().into_bytes(),
            "text/html; charset=utf-8",
        );
    }
    match llm_client::status(ctx, &req).await {
        Ok(status) => response.json(&ModelStatusResponse {
            status: ModelStatusView::from(status),
        }),
        Err(e) => llm_service_error("llm status failed", e),
    }
}

/// The content of the models page's status cell. A status that cannot be read
/// is a badge saying so, with the cause in the log: htmx swaps only a 2xx, and
/// the cell must not read "Checking…" for good.
async fn status_cell(ctx: &dyn Context, req: &StatusRequest) -> maud::Markup {
    match llm_client::status(ctx, req).await {
        Ok(status) => status_badge(&ModelStatusView::from(status)),
        Err(e) => {
            tracing::warn!(error = %e, "llm status failed");
            components::badge(BadgeVariant::Danger, "Unavailable")
        }
    }
}

/// One model state as a badge, for [`status_cell`].
fn status_badge(status: &ModelStatusView) -> maud::Markup {
    match &status.state {
        ModelStateView::Ready => components::badge(BadgeVariant::Success, "Ready"),
        ModelStateView::Loading => {
            let label = match status.progress {
                Some(p) => format!("Loading {}%", (p.clamp(0.0, 1.0) * 100.0).round()),
                None => "Loading".to_string(),
            };
            components::badge(BadgeVariant::Warning, &label)
        }
        ModelStateView::Unloaded => components::badge(BadgeVariant::Secondary, "Unloaded"),
        ModelStateView::Error { message } => components::Badge::new(BadgeVariant::Danger)
            .title(message)
            .render(maud::html! { "Error" }),
    }
}

/// `POST /b/llm/api/models/:backend_id/:model_id/load` — start a model
/// load, streaming `LoadProgress` events as SSE. Admin-only.
///
/// The models page's Load button cannot read an event stream, so an htmx
/// request is answered once the load has ended: with the model's status for
/// its cell and a toast, or with the error the load ended in.
pub(in crate::blocks::llm) async fn load_model(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let (backend_id, model_id) = extract_model_path(msg);
    if backend_id.is_empty() || model_id.is_empty() {
        return err_bad_request("Missing backend_id or model_id");
    }
    if let Err(refusal) = require_local_model(block.provider_admin.as_ref(), &backend_id) {
        return refusal;
    }
    let req = LoadModelRequest {
        backend_id,
        model_id,
    };
    let mut stream = match llm_client::load_model_stream(ctx, &req).await {
        Ok(s) => s,
        Err(e) => return llm_service_error("llm load_model failed", e),
    };

    if crate::ui::is_htmx(msg) {
        while let Some(progress) = stream.next().await {
            if let Err(e) = progress {
                return llm_service_error("llm load_model failed", e);
            }
        }
        let done = format!("Model \"{}\" loaded", req.model_id);
        return action_done(ctx, req.backend_id, req.model_id, &done).await;
    }

    sse_json_response(stream)
}

/// `POST /b/llm/api/models/:backend_id/:model_id/unload` — buffered unload.
/// Admin-only. An htmx request (the models page's Unload button) is answered
/// with the model's status for its cell and a toast.
pub(in crate::blocks::llm) async fn unload_model(
    block: &LlmBlock,
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let (backend_id, model_id) = extract_model_path(msg);
    if backend_id.is_empty() || model_id.is_empty() {
        return err_bad_request("Missing backend_id or model_id");
    }
    if let Err(refusal) = require_local_model(block.provider_admin.as_ref(), &backend_id) {
        return refusal;
    }
    let req = UnloadModelRequest {
        backend_id,
        model_id,
    };
    match llm_client::unload_model(ctx, &req).await {
        Ok(()) if crate::ui::is_htmx(msg) => {
            let done = format!("Model \"{}\" unloaded", req.model_id);
            action_done(ctx, req.backend_id, req.model_id, &done).await
        }
        Ok(()) => ok_json(&ModelUnloadResponse { unloaded: true }),
        Err(e) => llm_service_error("llm unload_model failed", e),
    }
}

/// What a finished Load or Unload answers the models page: the model's status
/// as it is now, for the button's target (the row's status cell), and a `done`
/// toast.
async fn action_done(
    ctx: &dyn Context,
    backend_id: String,
    model_id: String,
    done: &str,
) -> OutputStream {
    let status = status_cell(
        ctx,
        &StatusRequest {
            backend_id,
            model_id,
        },
    )
    .await;
    crate::ui::html_response_with_toast(status, done, "success")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use wafer_core::clients::llm::{ModelCapabilities, ModelInfo, ModelStatus};
    use wafer_run::{streams::output::TerminalNotResponse, ErrorCode};

    use super::*;
    use crate::{
        blocks::llm::routes::test_support::{
            admin_msg, routed, stub_block, user_msg, PanicCtx, StubLlmServiceBlock,
        },
        test_support::{output_is_error, output_json, TestContext},
    };

    async fn ctx_with(stub: StubLlmServiceBlock) -> TestContext {
        let mut ctx = TestContext::new()
            .await
            .running_as(crate::blocks::llm::LlmBlock::BLOCK_NAME);
        ctx.register_block("wafer-run/llm", Arc::new(stub));
        ctx
    }

    /// The list is the service block's `ModelInfo` rows projected through the
    /// block's own view, field for field — nullable capability limits
    /// included, which the wire carries as explicit `null`s.
    #[tokio::test]
    async fn list_models_publishes_the_model_view() {
        let ctx = ctx_with(StubLlmServiceBlock {
            models: vec![
                ModelInfo::new("openai-main", "gpt-4o", "GPT-4o").with_capabilities(
                    ModelCapabilities {
                        streaming: true,
                        tools: true,
                        vision: false,
                        json_mode: true,
                        max_context_tokens: Some(128_000),
                        max_output_tokens: None,
                    },
                ),
            ],
            ..Default::default()
        })
        .await;

        let body = output_json(
            list_models(
                &stub_block(),
                &ctx,
                &user_msg("retrieve", "/b/llm/api/models"),
            )
            .await,
        )
        .await;

        assert_eq!(
            body,
            serde_json::json!({
                "models": [{
                    "backend_id": "openai-main",
                    "model_id": "gpt-4o",
                    "display_name": "GPT-4o",
                    "capabilities": {
                        "streaming": true,
                        "tools": true,
                        "vision": false,
                        "json_mode": true,
                        "max_context_tokens": 128000,
                        "max_output_tokens": null,
                    },
                }],
            })
        );
    }

    /// `progress` is present only while loading; the error state carries its
    /// message under the variant name. Both are what the schema promises.
    #[tokio::test]
    async fn model_status_publishes_the_status_view() {
        for (status, expected) in [
            (
                ModelStatus::ready(),
                serde_json::json!({ "status": { "state": "Ready" } }),
            ),
            (
                ModelStatus::loading(0.5),
                serde_json::json!({ "status": { "state": "Loading", "progress": 0.5 } }),
            ),
            (
                ModelStatus::error("provider disabled"),
                serde_json::json!({
                    "status": { "state": { "Error": { "message": "provider disabled" } } }
                }),
            ),
        ] {
            let ctx = ctx_with(StubLlmServiceBlock {
                status,
                ..Default::default()
            })
            .await;

            let body = output_json(
                model_status(
                    &stub_block(),
                    &ctx,
                    &routed(user_msg(
                        "retrieve",
                        "/b/llm/api/models/openai-main/gpt-4o/status",
                    )),
                )
                .await,
            )
            .await;

            assert_eq!(body, expected);
        }
    }

    /// The models page's status cell: an htmx request for the status, as
    /// the cell's `hx-get` sends it.
    fn htmx_status_msg() -> Message {
        let mut msg = routed(user_msg(
            "retrieve",
            "/b/llm/api/models/openai-main/gpt-4o/status",
        ));
        msg.set_meta("http.header.hx-request", "true");
        msg
    }

    /// The status the cell is answered with, and the `Vary` it carries.
    async fn htmx_status(stub: StubLlmServiceBlock) -> (String, Option<String>) {
        let ctx = ctx_with(stub).await;
        let buf = model_status(&stub_block(), &ctx, &htmx_status_msg())
            .await
            .collect_buffered()
            .await
            .expect("the cell is answered with a body");
        let vary = wafer_run::MetaGet::get(&buf.meta, "resp.header.Vary").map(str::to_string);
        (String::from_utf8(buf.body).expect("utf-8"), vary)
    }

    /// Each state is a badge the cell swaps in — never the JSON
    /// body as text — and every answer says it varies on `HX-Request`.
    #[tokio::test]
    async fn an_htmx_status_request_is_answered_with_a_badge_per_state() {
        for (status, badge) in [
            (
                ModelStatus::ready(),
                r#"<span class="badge badge-success">Ready</span>"#,
            ),
            (
                ModelStatus::loading(0.42),
                r#"<span class="badge badge-warning">Loading 42%</span>"#,
            ),
            (
                ModelStatus::error("provider disabled"),
                r#"<span class="badge badge-danger" title="provider disabled">Error</span>"#,
            ),
        ] {
            let (body, vary) = htmx_status(StubLlmServiceBlock {
                status,
                ..Default::default()
            })
            .await;
            assert_eq!(body, badge);
            assert_eq!(vary.as_deref(), Some("HX-Request"));
        }
    }

    /// A status the service refuses still answers the cell, with a badge
    /// that says so: htmx swaps only a 2xx, and a refusal would leave it
    /// reading "Checking…". The cause is logged, not put on the page.
    #[tokio::test]
    async fn a_refused_htmx_status_request_is_an_unavailable_badge() {
        let (body, vary) = htmx_status(StubLlmServiceBlock {
            error: Some((ErrorCode::InvalidArgument, "unknown backend: nope".into())),
            ..Default::default()
        })
        .await;
        assert_eq!(
            body,
            r#"<span class="badge badge-danger">Unavailable</span>"#
        );
        assert!(!body.contains("unknown backend"), "{body}");
        assert_eq!(vary.as_deref(), Some("HX-Request"));
    }

    /// The JSON answer on the same URL varies on the same header.
    #[tokio::test]
    async fn the_json_status_answer_also_varies_on_hx_request() {
        let ctx = ctx_with(StubLlmServiceBlock::default()).await;
        let buf = model_status(
            &stub_block(),
            &ctx,
            &routed(user_msg(
                "retrieve",
                "/b/llm/api/models/openai-main/gpt-4o/status",
            )),
        )
        .await
        .collect_buffered()
        .await
        .expect("a JSON body");
        assert_eq!(
            wafer_run::MetaGet::get(&buf.meta, "resp.header.Vary"),
            Some("HX-Request")
        );
    }

    #[tokio::test]
    async fn unload_model_acknowledges() {
        let ctx = ctx_with(StubLlmServiceBlock::default()).await;

        let body = output_json(
            unload_model(
                &stub_block(),
                &ctx,
                &routed(admin_msg(
                    "create",
                    "/b/llm/api/models/openai-main/gpt-4o/unload",
                )),
            )
            .await,
        )
        .await;

        assert_eq!(body, serde_json::json!({ "unloaded": true }));
    }

    #[tokio::test]
    async fn load_model_requires_path_vars() {
        let block = stub_block();
        let ctx = PanicCtx;
        // Admin but missing segments after the prefix.
        let msg = admin_msg("create", "/b/llm/api/models//load");

        let out = load_model(&block, &ctx, &msg).await;
        match out.collect_buffered().await {
            Err(TerminalNotResponse::Error(e)) => {
                assert_eq!(e.code, ErrorCode::InvalidArgument);
                assert!(
                    e.message.contains("backend_id") || e.message.contains("model_id"),
                    "got: {}",
                    e.message
                );
            }
            other => panic!("expected InvalidArgument, got {other:?}"),
        }
    }

    /// Drive the load route against the stub service and return its SSE body,
    /// or the terminal the stream ended on instead of completing.
    async fn load_body(stub: StubLlmServiceBlock) -> Result<String, TerminalNotResponse> {
        let ctx = ctx_with(stub).await;
        let out = load_model(
            &stub_block(),
            &ctx,
            &routed(admin_msg(
                "create",
                "/b/llm/api/models/openai-main/gpt-4o/load",
            )),
        )
        .await;
        let buf = out.collect_buffered().await?;
        Ok(String::from_utf8(buf.body).expect("SSE body is utf8"))
    }

    /// A load that finishes is a whole SSE response: the open frame, `[DONE]`, then a
    /// completed stream. The producer has to end it itself; a stream it lets
    /// go of without a terminal is an error to every consumer, which a
    /// buffering transport answers with a 500.
    #[tokio::test]
    async fn a_finished_model_load_ends_in_done_and_completes() {
        let body = load_body(StubLlmServiceBlock::default())
            .await
            .expect("a finished load completes");
        assert_eq!(body, ": open\n\ndata: [DONE]\n\n");
    }

    /// A load the service refuses ends in the in-band error frame, and the
    /// stream still completes: the frame is the failure signal, and the body
    /// that carries it is whole.
    #[tokio::test]
    async fn a_refused_model_load_ends_in_an_error_frame_and_completes() {
        let body = load_body(StubLlmServiceBlock {
            error: Some((ErrorCode::NotFound, "no such model".to_string())),
            ..Default::default()
        })
        .await
        .expect("an SSE body ending in the error frame completes");
        assert_eq!(body, ": open\n\nevent: error\ndata: {}\n\n");
    }

    #[tokio::test]
    async fn unload_model_requires_path_vars() {
        let block = stub_block();
        let ctx = PanicCtx;
        let msg = admin_msg("create", "/b/llm/api/models/openai/");

        let out = unload_model(&block, &ctx, &msg).await;
        match out.collect_buffered().await {
            Err(TerminalNotResponse::Error(e)) => {
                assert_eq!(e.code, ErrorCode::InvalidArgument);
            }
            other => panic!("expected InvalidArgument, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn model_status_requires_path_vars() {
        let block = stub_block();
        let ctx = PanicCtx;
        let msg = user_msg("retrieve", "/b/llm/api/models//status");

        let out = model_status(&block, &ctx, &msg).await;
        match out.collect_buffered().await {
            Err(TerminalNotResponse::Error(e)) => {
                assert_eq!(e.code, ErrorCode::InvalidArgument);
            }
            other => panic!("expected InvalidArgument, got {other:?}"),
        }
    }

    /// Model handlers read the ids the table bound, nothing else.
    #[test]
    fn model_path_is_bound_by_the_table() {
        let m = routed(user_msg(
            "retrieve",
            "/b/llm/api/models/openai/gpt-4o/status",
        ));
        assert_eq!(
            extract_model_path(&m),
            ("openai".to_string(), "gpt-4o".to_string())
        );

        // A model id with dots and dashes is one segment.
        let m2 = routed(admin_msg(
            "create",
            "/b/llm/api/models/webllm/llama-3.1-8b/load",
        ));
        assert_eq!(
            extract_model_path(&m2),
            ("webllm".to_string(), "llama-3.1-8b".to_string())
        );

        // Missing model id: no row matches, nothing is bound, the handler
        // answers InvalidArgument (see `unload_model_requires_path_vars`).
        let mut m3 = admin_msg("create", "/b/llm/api/models/openai/");
        assert!(crate::endpoint_match::dispatch(&mut m3, crate::blocks::llm::ROUTES).is_none());
        assert_eq!(extract_model_path(&m3), (String::new(), String::new()));
    }

    /// A classified service refusal keeps its classification.
    ///
    /// `wafer-core`'s llm handler maps every `LlmError` onto a code before it
    /// crosses the block boundary — `InvalidRequest` → `InvalidArgument`
    /// (which is what `providers::service::status` answers for an unknown
    /// backend), `ModelNotFound` → `NotFound`, `NotSupported` →
    /// `Unimplemented`. This handler then discarded all of it with a blanket
    /// `err_internal`, so a caller naming a backend that does not exist was
    /// told the site had failed. The 2026-09-10 live run recorded these as
    /// 500s on a non-existent id; the cause is the flattening, not a missing
    /// 404.
    #[tokio::test]
    async fn model_status_keeps_a_classified_refusal() {
        let ctx = ctx_with(StubLlmServiceBlock {
            error: Some((ErrorCode::InvalidArgument, "unknown backend: nope".into())),
            ..Default::default()
        })
        .await;

        let out = model_status(
            &stub_block(),
            &ctx,
            &routed(user_msg("retrieve", "/b/llm/api/models/nope/gpt-4o/status")),
        )
        .await;

        assert!(
            output_is_error(out, "InvalidArgument").await,
            "an unknown backend must keep the InvalidArgument the service assigned"
        );
    }

    /// A `NotFound` from the service reaches the caller as `NotFound`, on the
    /// unload surface too.
    #[tokio::test]
    async fn unload_model_keeps_a_classified_refusal() {
        let ctx = ctx_with(StubLlmServiceBlock {
            error: Some((ErrorCode::NotFound, "model not found: ghost".into())),
            ..Default::default()
        })
        .await;

        let out = unload_model(
            &stub_block(),
            &ctx,
            // `POST .../{backend_id}/{model_id}/unload` — "create" is this
            // codebase's POST action, and the route is admin-level.
            &routed(admin_msg(
                "create",
                "/b/llm/api/models/openai-main/ghost/unload",
            )),
        )
        .await;

        assert!(
            output_is_error(out, "NotFound").await,
            "a missing model must answer NotFound, not an internal error"
        );
    }

    /// An unclassified backend failure is still an internal error.
    ///
    /// The mapping must not turn every refusal into a client error: a
    /// `BackendError` (the service's own `Internal`) is a real fault and has
    /// to stay a 500, sanitized, the way `err_internal` reports it.
    #[tokio::test]
    async fn a_backend_failure_is_still_internal() {
        let ctx = ctx_with(StubLlmServiceBlock {
            error: Some((ErrorCode::Internal, "upstream exploded".into())),
            ..Default::default()
        })
        .await;

        let out = model_status(
            &stub_block(),
            &ctx,
            &routed(user_msg(
                "retrieve",
                "/b/llm/api/models/openai-main/gpt-4o/status",
            )),
        )
        .await;

        assert!(
            output_is_error(out, "Internal").await,
            "a backend fault must remain an internal error"
        );
    }
}
