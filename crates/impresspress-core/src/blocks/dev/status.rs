//! `GET /b/dev/api/status` — what is live, what is in flight.
//!
//! The `/b/dev` page polls this every ~300 ms while a mutating tool call is
//! outstanding (design §7.5), which is why the whole block answers
//! `Cache-Control: no-store`: a cached status is a progress panel that never
//! moves.

use wafer_run::{context::Context, OutputStream, WaferError};

use super::{
    contracts::{ActivationView, ActiveBlockView, StatusLimits, StatusResponse},
    gc, generation, no_store, no_store_db_error_internal,
    repo::{self, runtime_state::ActivationPhase, seed_info},
    seed, DevShared, WAFER_GUEST_VERSION,
};

/// Answer the status endpoint.
pub async fn handle(ctx: &dyn Context, shared: &DevShared) -> OutputStream {
    match build(ctx, shared).await {
        Ok(response) => no_store().json(&response),
        Err(e) => no_store_db_error_internal(e, "dev sandbox status"),
    }
}

async fn build(ctx: &dyn Context, shared: &DevShared) -> Result<StatusResponse, WaferError> {
    let state = repo::runtime_state::read(ctx).await?;

    // The block manifest is stored as the same `DynamicBlockSpec` list the
    // runtime is rebuilt from, so the active block set needs no separate
    // record — it is a projection of the generation that is live.
    let active = generation::active_from(ctx, &state).await?;

    let activation = match state.desired_generation_id {
        Some(generation_id) => Some(ActivationView {
            detail: match state.activation_phase {
                ActivationPhase::Failed => why_it_failed(ctx, &generation_id).await?,
                _ => String::new(),
            },
            generation_id,
            phase: state.activation_phase,
        }),
        None => None,
    };

    let offer = shared.workspace.offer;
    let limits = offer.limits();
    Ok(StatusResponse {
        offer: offer.as_str().to_string(),
        limits: StatusLimits {
            files: limits.max_files as u32,
            file_bytes: limits.max_file_bytes as u64,
            site_bytes: limits.max_site_bytes,
        },
        active_generation: active
            .as_ref()
            .map(|(row, manifest)| generation::summarize(row, Some(manifest))),
        runtime_generation: shared.workspace.control.runtime_generation(),
        blocks: active
            .as_ref()
            .map(|(_row, manifest)| {
                manifest
                    .blocks
                    .iter()
                    .map(ActiveBlockView::from_spec)
                    .collect()
            })
            .unwrap_or_default(),
        activation,
        // From the workspace counters and the builds table on every poll, not
        // from a walk of the stores (`gc::storage_usage` says why). The page
        // polls this while a tool call is outstanding, so the figures move as
        // the collector works rather than only after the panel is reopened.
        storage: gc::storage_usage(ctx, shared).await?,
        wafer_guest_version: WAFER_GUEST_VERSION,
        // One indexed read of a `UNIQUE` column, on the same poll — cheap in
        // the way a store listing is not, and the difference between an empty
        // sandbox that says why and one that does not.
        seed_error: seed::last_failure(ctx).await?,
        // One indexed singleton read per poll, like seed_error, projected to
        // the `template` column so the poll never drags the guide along. As
        // `seed_info::of_site_here` has it: not while another site is here.
        template: match &active {
            Some((row, _manifest)) if row.brought_by.is_some() => None,
            _ => seed_info::template(ctx).await?,
        },
        // Another one.
        online: repo::project::read(ctx).await?.online,
    })
}

/// Why generation `id` did not go live, as the ledger has it; empty when it
/// does not say.
async fn why_it_failed(ctx: &dyn Context, id: &str) -> Result<String, WaferError> {
    Ok(repo::generations::lookup(ctx, id)
        .await?
        .and_then(Result::ok)
        .and_then(|row| row.failure_message)
        .unwrap_or_default())
}
