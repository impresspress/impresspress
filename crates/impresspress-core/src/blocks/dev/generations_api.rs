//! `/b/dev/api/generations*` — reading the publication ledger and rolling
//! back to an entry in it.
//!
//! # Rolling back is publishing forwards
//!
//! History is append-only (design §7.2): a rollback does not move the ledger's
//! head backwards, it stages a *new* generation carrying an old one's
//! manifests. That is what makes "roll back the rollback" an ordinary
//! operation, and what keeps every id in the ledger meaning exactly one set of
//! bytes.
//!
//! The workspace follows, because it has to. The workspace — not the ledger —
//! is what the next site write builds its manifest from, so a rollback that
//! republished the old site and left the workspace holding the new one would
//! be silently undone by the very next keystroke. That adoption is a step of
//! the activation, before its commit (`activation::Run::adopt_site`): no site
//! write can dequeue between it and the publish, and a rollback whose
//! workspace cannot be updated does not go live.

use std::sync::Arc;

use wafer_run::{context::Context, ErrorCode, Message, OutputStream, WaferError};

use super::{
    activation::{self, ActivationIntent, Maintenance},
    contracts::{
        ActivationResponse, GenerationDetail, GenerationListQuery, GenerationListResponse,
    },
    generation::{self, GenerationManifest},
    no_store, no_store_db_error, no_store_db_error_internal, no_store_error, no_store_error_status,
    repo::{
        self,
        generations::{GenerationCause, GenerationRow},
    },
    retention, DevShared,
};

/// Default page size: the retention window, so the default listing is exactly
/// the set of generations that can still be rolled back to. Fewer are there
/// where a change needed the room of the oldest (`super::room`).
const DEFAULT_LIMIT: u32 = retention::RETAINED_GENERATIONS as u32;

/// `GET /b/dev/api/generations` — the ledger, newest first.
pub async fn handle_list(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let limit = GenerationListQuery::from_message(msg)
        .limit
        .unwrap_or(DEFAULT_LIMIT);
    match list(ctx, limit).await {
        Ok(response) => no_store().json(&response),
        // The listing names no row, so a `NotFound` from it is a missing
        // ledger table — a 500, not a 404 telling the caller they have no
        // generations. A refusal is still a 403.
        Err(e) => no_store_db_error_internal(e, "dev generation list"),
    }
}

async fn list(ctx: &dyn Context, limit: u32) -> Result<GenerationListResponse, WaferError> {
    let rows = repo::generations::list_recent(ctx, limit).await?;
    let generations = rows
        .iter()
        .map(|row| {
            // One row whose manifest does not parse is listed with its counts
            // unknown, never allowed to fail the listing: the listing is how
            // a caller learns why that generation failed, and how it finds
            // every healthy one.
            let manifest = generation::from_row(row)
                .inspect_err(|e| {
                    tracing::warn!(
                        generation_id = %row.id,
                        error = %e.message,
                        "dev sandbox: listing a generation whose manifest cannot be read",
                    )
                })
                .ok();
            generation::summarize(row, manifest.as_ref())
        })
        .collect();
    Ok(GenerationListResponse { generations })
}

/// `GET /b/dev/api/generations/{id}` — one generation, its manifest and what
/// it changed.
pub async fn handle_detail(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let Some(id) = generation_id(msg) else {
        return no_store_error(ErrorCode::InvalidArgument, "the path names no generation");
    };
    let (row, manifest) = match readable(ctx, &id, "dev generation detail").await {
        Ok(loaded) => loaded,
        Err(refusal) => return refusal,
    };
    match detail(ctx, &row, manifest).await {
        Ok(response) => no_store().json(&response),
        Err(e) => no_store_db_error_internal(e, "dev generation detail"),
    }
}

/// What is said about a generation that is not in the ledger. Nothing there
/// tells one that was dropped from one that never was, so this says how one
/// goes and where to see what is left.
fn not_kept(id: &str) -> String {
    format!(
        "generation {id:?} is not kept. Up to {} are, and the oldest go first, sooner when a \
         change needs their room. `dev_list_generations` lists the newest {}, and with `limit` \
         200 every one that is there.",
        retention::RETAINED_GENERATIONS,
        retention::RETAINED_GENERATIONS
    )
}

/// A generation and its manifest, or the refusal a request about it answers.
///
/// A generation id that is not in the ledger is a 404 the caller can act on,
/// not an internal failure — and a WRAP refusal on the ledger is a 403, which
/// is what the shared classification adds. A row whose manifest columns do not
/// parse exists but cannot be shown or republished: a `409` carrying its
/// `failure_message`, not a 500 — the row is readable enough to say why.
async fn readable(
    ctx: &dyn Context,
    id: &str,
    context: &str,
) -> Result<(GenerationRow, GenerationManifest), OutputStream> {
    let row = repo::generations::get(ctx, id)
        .await
        .map_err(|e| no_store_db_error(e, &not_kept(id), context))?;
    match generation::from_row(&row) {
        Ok(manifest) => Ok((row, manifest)),
        Err(e) => {
            tracing::warn!(
                generation_id = %id,
                error = %e.message,
                "{context}: the generation's manifest cannot be read",
            );
            let mut message =
                format!("generation {id}'s stored manifest cannot be read back, so its files and blocks cannot be shown or republished");
            if let Some(reason) = row.failure_message.as_deref() {
                message.push_str(&format!(" (it failed: {reason})"));
            }
            Err(no_store_error_status(
                ErrorCode::FailedPrecondition,
                409,
                &message,
            ))
        }
    }
}

async fn detail(
    ctx: &dyn Context,
    row: &GenerationRow,
    manifest: GenerationManifest,
) -> Result<GenerationDetail, WaferError> {
    // A parent that is no longer in the ledger is a MISSING BASELINE, not a
    // missing generation. Propagating its `NotFound` would fail the request
    // about the CHILD — a generation the list response is still showing —
    // over a row the caller did not ask about. Retention is bounded, so
    // a parent outliving its child is expected rather than exceptional: the
    // diff simply has nothing to be a diff from, exactly as for a generation
    // that never had a parent.
    //
    // A parent whose own manifest does not parse is the same missing baseline,
    // for the same reason: the child is perfectly readable, and refusing it
    // over its parent would hide it behind a generation the caller did not ask
    // about.
    let parent = match row.parent_id.as_deref() {
        Some(parent_id) => match repo::generations::get(ctx, parent_id).await {
            Ok(parent) => generation::from_row(&parent).ok(),
            Err(e) if e.code == ErrorCode::NotFound => None,
            Err(e) => return Err(e),
        },
        None => None,
    };
    Ok(GenerationDetail {
        summary: generation::summarize(row, Some(&manifest)),
        diff_from_parent: generation::diff(parent.as_ref(), &manifest),
        manifest,
    })
}

/// `POST /b/dev/api/generations/{id}/rollback` — republish an earlier
/// generation as a new one.
pub async fn handle_rollback(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    msg: &Message,
) -> OutputStream {
    let Some(id) = generation_id(msg) else {
        return no_store_error(ErrorCode::InvalidArgument, "the path names no generation");
    };

    // Read and held in one go, so that no change can take its room before the
    // new generation names the same content.
    let (target, brought_by, _held) = {
        let _serialized = shared.workspace_manifest.lock().await;
        match readable(ctx, &id, "dev generation rollback").await {
            Ok((row, manifest)) => {
                let held = shared.reading.hold(&row.id);
                (manifest, row.brought_by, held)
            }
            Err(refusal) => return refusal,
        }
    };

    // A new generation carrying the target's contents — not the target row
    // re-activated. The intent carries the target manifest rather than its id
    // because a ledger row is immutable: nothing can have changed it between
    // the lookup above (which is what answers the `404`) and the dequeue. The
    // new id and parent are assigned inside the queue, which is what keeps the
    // history a straight line.
    let intent = ActivationIntent::Rollback { target, brought_by };
    // A rollback replaces the whole block set, exactly as a compile or a
    // removal does — so it takes the same lock, for the same reason. Without
    // it, a compile that read the active block set just before this rollback
    // ran would compose its own set from a snapshot the rollback has already
    // replaced, and would put the rolled-back block straight back.
    //
    // The workspace adoption is *not* here: it is a step of the activation,
    // so that it and the publish are committed together or undone together.
    // See `activation::Run::adopt_site`.
    let _compiling = shared.workspace.compile.lock().await;
    let outcome = match activation::request(
        ctx,
        shared,
        GenerationCause::Rollback,
        intent,
        Maintenance::Deferred,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(e) => return e.into_response(),
    };

    no_store().json(&ActivationResponse {
        generation: outcome.generation,
        progress: outcome.progress,
    })
}

/// The `{id}` the route bound, or `None` when it is empty.
fn generation_id(msg: &Message) -> Option<String> {
    let id = msg.var("id");
    (!id.is_empty()).then(|| id.to_string())
}
