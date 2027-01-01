//! `POST /b/dev/api/site/files/{sha256}` and `POST /b/dev/api/site/replace`:
//! another site takes the place of the one that is here.
//!
//! For the pages that open a zip ([`super::open`]) and that take a site which is
//! online ([`super::change`]), once somebody has said yes to it. No tool does
//! either. The page sends the files first, each under the fingerprint of its
//! content, which changes nothing of the site. Then it sends the list of them,
//! and everything that can be wrong with a site is asked of all of it before any
//! of it is there. What takes the place is one version, which goes live whole or
//! not at all ([`ActivationIntent::Replace`]).
//!
//! The answer is the project that begins with it ([`repo::project`]). Where the
//! earlier site went online is nothing that this one knows. One that is online
//! brings its own address and version, and they are written together with it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use wafer_run::{context::Context, InputStream, Message, OutputStream, WaferError};

use super::{
    activation::{self, ActivationIntent, Maintenance},
    blobs,
    contracts::{Project, ReplaceSiteRequest},
    files::read_body,
    generation::{self, SiteManifest},
    no_store, no_store_db_error_internal,
    offer::SITE,
    project::{impossible, is_possible},
    repo::{generations::GenerationCause, project},
    room::{self, NoRoom},
    workspace::{self, FileEntry, Workspace, SITE_PREFIX},
    DevShared,
};
use crate::{
    pages_site,
    stored_content::{self, Stored},
    util::at_most,
};

/// Where a file is taken.
pub const FILE_PATH: &str = "/b/dev/api/site/files/{sha256}";

/// Where the site is replaced.
pub const PATH: &str = "/b/dev/api/site/replace";

/// The fingerprint of `site`. A change that is saved has another one, online or
/// not.
pub(super) fn fingerprint(site: &SiteManifest) -> Result<String, WaferError> {
    Ok(project::fingerprint(&generation::canonical_text(site)?))
}

pub(super) fn site_of(ws: &Workspace) -> SiteManifest {
    SiteManifest {
        files: workspace::site_manifest(ws),
    }
}

/// The fingerprint of the site that is here.
pub(super) async fn here(ctx: &dyn Context) -> Result<String, WaferError> {
    fingerprint(&site_of(&workspace::load(ctx).await?))
}

/// A refusal that the page's script has words for.
fn refused(status: u16, body: serde_json::Value) -> OutputStream {
    no_store().status(status).json(&body)
}

fn no_room() -> OutputStream {
    refused(507, serde_json::json!({"error": "no_room"}))
}

/// `POST /b/dev/api/site/files/{sha256}`: the content, as the body.
pub async fn handle_file(
    ctx: &dyn Context,
    shared: &DevShared,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let declared = msg.header("content-length").parse().unwrap_or(0);
    let bytes = match at_most(SITE.max_file_bytes, declared, input).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return refused(413, serde_json::json!({"error": "too_large"})),
        // It did not arrive whole.
        Err(e) => return OutputStream::error(e),
    };
    let sha256 = msg.var("sha256");
    if blobs::sha256_hex(&bytes) != sha256 {
        return refused(400, serde_json::json!({"error": "other_content"}));
    }
    match keep(ctx, shared, sha256, &bytes).await {
        Ok(true) => no_store().status(204).empty(),
        Ok(false) => no_room(),
        Err(e) => no_store_db_error_internal(e, "site file: storing failed"),
    }
}

/// Store `bytes`, unless that would be more than is kept. No version goes for
/// it: room is made for a whole site ([`handle`]), not for a file that no site
/// names yet.
async fn keep(
    ctx: &dyn Context,
    shared: &DevShared,
    sha256: &str,
    bytes: &[u8],
) -> Result<bool, WaferError> {
    let size = bytes.len() as u64;
    let _serialized = shared.workspace_manifest.lock().await;
    let mut ws = workspace::load(ctx).await?;
    let is_full =
        ws.blob_bytes.saturating_add(size) > shared.workspace.offer.limits().max_stored_bytes;
    if is_full && blobs::get(ctx, sha256).await.is_err() {
        return Ok(false);
    }
    if blobs::put_hashed(ctx, sha256, bytes).await? == Stored::New {
        ws.record_blob_stored(size);
        workspace::save(ctx, &ws).await?;
    }
    Ok(true)
}

/// Why `site` cannot be the one that is here, a sentence for each reason.
fn refusals(shared: &DevShared, site: &SiteManifest) -> Vec<String> {
    let files = site
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.size));
    let refusals = pages_site::refusals(&SITE, files);
    if !refusals.is_empty() {
        return refusals;
    }
    let paths = site
        .files
        .iter()
        .map(|file| format!("{SITE_PREFIX}{}", file.path));
    paths
        .filter_map(|path| {
            let area = shared.workspace.offer.area(&path).map(drop);
            area.and_then(|()| shared.bypass.refuse_shadowed(&path))
                .err()
        })
        .collect()
}

/// What stands in the way of `site`, which is allowed here.
enum Obstacle {
    /// What is here is not what the person was asked about.
    Changed,
    /// These contents are not stored, or not as they were sent.
    Missing(BTreeSet<String>),
    NoRoom,
}

/// Look whether `site` can take the place of the site whose fingerprint is
/// `expected`, and make room for it. Answers the site that it replaces.
///
/// Room is made for all of it at once, also for what is still to be sent. So
/// nothing that was sent goes again to make it.
async fn prepare(
    ctx: &dyn Context,
    shared: &DevShared,
    expected: &str,
    site: &SiteManifest,
) -> Result<Result<SiteManifest, Obstacle>, WaferError> {
    let mut ws = workspace::load(ctx).await?;
    let here = site_of(&ws);
    // Asked again after an answer that did not arrive, it is here already.
    if fingerprint(&here)? != expected && here != *site {
        return Ok(Err(Obstacle::Changed));
    }
    let sizes: BTreeMap<String, u64> = site
        .files
        .iter()
        .map(|file| (file.sha256.clone(), file.size))
        .collect();
    // One that is listed twice with different sizes is there with both.
    let listed: BTreeSet<(&str, u64)> = site
        .files
        .iter()
        .map(|file| (file.sha256.as_str(), file.size))
        .collect();
    let max = shared.workspace.offer.limits().max_stored_bytes;
    match room::make(ctx, shared, &mut ws, &sizes, max).await {
        Ok(_dropped) => {}
        Err(NoRoom::Full { .. }) => return Ok(Err(Obstacle::NoRoom)),
        Err(NoRoom::Storage(e)) => return Err(e),
    }
    let mut missing = BTreeSet::new();
    for (sha256, size) in listed {
        match stored_content::unless_lost(blobs::get(ctx, sha256).await)? {
            Some(bytes) if bytes.len() as u64 == size => {}
            _ => {
                missing.insert(sha256.to_string());
            }
        }
    }
    Ok(if missing.is_empty() {
        Ok(here)
    } else {
        Err(Obstacle::Missing(missing))
    })
}

/// `POST /b/dev/api/site/replace`.
pub async fn handle(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    input: InputStream,
) -> OutputStream {
    let ReplaceSiteRequest {
        expected_site_sha256,
        files,
        from,
    } = match read_body(input).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    if from.as_ref().is_some_and(|from| !is_possible(from)) {
        return impossible("from");
    }
    let mut files: Vec<FileEntry> = files
        .into_iter()
        .map(|file| FileEntry {
            path: file.path,
            sha256: file.sha256,
            size: file.size,
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let site = SiteManifest { files };
    let refusals = refusals(shared, &site);
    if !refusals.is_empty() {
        return refused(
            400,
            serde_json::json!({"error": "refused", "refused": refusals}),
        );
    }

    // As a rollback does, which changes the block set: none may change while
    // this takes over the one that is live.
    let _compiling = shared.workspace.compile.lock().await;
    let prepared = {
        let _held = match activation::lock_for_site_edit(ctx, shared).await {
            Ok(held) => held,
            Err(e) => return e.into_response(),
        };
        prepare(ctx, shared, &expected_site_sha256, &site).await
    };
    let expected = match prepared {
        Ok(Ok(here)) => here,
        Ok(Err(Obstacle::Changed)) => return changed(ctx).await,
        Ok(Err(Obstacle::Missing(files))) => {
            return refused(409, serde_json::json!({"error": "missing", "files": files}))
        }
        Ok(Err(Obstacle::NoRoom)) => return no_room(),
        Err(e) => return no_store_db_error_internal(e, "site replace: looking failed"),
    };

    let intent = ActivationIntent::Replace {
        expected,
        site: site.clone(),
        from: from.clone(),
    };
    let outcome = activation::request(
        ctx,
        shared,
        GenerationCause::Rollback,
        intent,
        Maintenance::Deferred,
    )
    .await;
    let live = match outcome {
        Ok(outcome) => outcome.generation,
        Err(e) => return e.into_response(),
    };
    // Where something was saved while this waited, that went live instead.
    match generation::load(ctx, &live.id).await {
        Ok((_, manifest)) if manifest.site == site => no_store().json(&Project {
            started_at: live.created_at,
            online: from,
        }),
        Ok(_) => changed(ctx).await,
        Err(e) => no_store_db_error_internal(e, "site replace: reading it back failed"),
    }
}

/// Something else is here than what the person was asked about: what it is now,
/// and where that is online.
async fn changed(ctx: &dyn Context) -> OutputStream {
    let now = async {
        let here = here(ctx).await?;
        let online = project::read(ctx).await?.online;
        Ok::<_, WaferError>(serde_json::json!({"error": "changed", "here": here, "online": online}))
    };
    match now.await {
        Ok(now) => refused(409, now),
        Err(e) => no_store_db_error_internal(e, "site replace: reading what is here failed"),
    }
}
