//! `/b/dev/api/files*` — read, write, list and delete workspace files.
//!
//! # Lost updates, and how far the guard reaches
//!
//! Every mutation states the hash it believes the file currently has
//! (`expected_sha256`, `null` for "no file yet"). A mismatch is a `409`
//! carrying the hash it actually has, so the caller re-reads rather than
//! silently overwriting an edit it never saw. The sandbox's clients are an
//! agent and a human editing the same workspace at the same time; making the
//! check optional would make that race invisible.
//!
//! That guard is **per path**. A write is read-modify-write over the whole
//! manifest — `workspace::load`, mutate one entry, `workspace::save` — so two
//! writers interleaving between the load and the save would each save a
//! manifest built from a snapshot that predates the other, and the later save
//! would drop the earlier writer's entry even though both passed their own
//! hash check: the hash check is about the path each writer named and says
//! nothing about the rest of the file.
//!
//! The whole load-mutate-save therefore runs under `DevShared::workspace_manifest`, an
//! async mutex held across those storage calls. It guards the *manifest*, not
//! the publish: the guard is released before the activation the mutation
//! requests, so editing never waits behind a runtime rebuild. Any handler
//! added to this module that mutates `workspace.json` must take it.
//!
//! # Readers take it too
//!
//! A lock only writers take orders writers against each other and orders
//! nothing against a read. Every storage call is a suspension point and the
//! sandbox's fetch events dispatch concurrently, so an unlocked read really
//! does interleave with a mutation — and both of a read's failure modes are
//! that interleaving:
//!
//! * `workspace::load` takes a snapshot of `workspace.json` and then reads its
//!   bytes. A save landing between those two steps replaces the file, the
//!   snapshot no longer names anything, and the browser storage layer reports
//!   that as an internal error rather than a miss — a sanitized `500` on a
//!   read that asked for nothing unusual.
//! * A read that loaded the manifest and has not yet fetched its blob holds a
//!   *stale* manifest. A write to the same path repoints the entry, the
//!   collector reclaims the blob the old entry named, and the blob fetch is a
//!   `NotFound` the handler can only report as corruption — the manifest it is
//!   holding names content that no longer exists.
//!
//! ## A read of `workspace.json` is under the lock
//!
//! The list is short enough to state:
//! [`handle_read`], [`handle_list`], `gc::storage_usage` (the `/b/dev` page's
//! ~3 Hz status poll), `activation::workspace_site` and `export::assemble`,
//! alongside the seven mutators ([`handle_write`], [`handle_write_batch`],
//! [`handle_delete`], `scaffold::handle_create`, `gc::collect_interleaved`,
//! a rollback's `activation::Run::adopt_site` and `activation::undo`, which
//! takes its site out again). `workspace_site` is the one that matters most
//! and was the last to get it: [`handle_write`] and [`handle_delete`] release
//! the guard before they publish, and `workspace_site` is what reads the
//! manifest back inside the activation that publish asked for — so it backs
//! **every ordinary site write and delete**, not a rare path, and an unlocked
//! read there answers a `500` on a write whose content is already saved.
//!
//! Two reads do without it, and need neither of the things it is for:
//!
//! * `refuse_missing_expected_hash` reads no content and writes nothing.
//!   The hashes it names are hints, which the caller checks against its own
//!   read.
//! * A start's own: `lost_list::on_boot`, `stored_types::upgrade` and
//!   `seed::on_boot`, which also save it, before anything is activated. No
//!   request is served before the start is over, so there is nothing for them
//!   to interleave with.
//!
//! ## Reading a file's CONTENT is a different question, answered twice
//!
//! There are two deliberate and opposite strategies in this block, and they
//! are opposite because the two reads are not the same size:
//!
//! * [`handle_read`] holds the lock across the blob fetch as well as the load,
//!   which is what makes an entry and the content it names one view. It can
//!   afford to: one file is capped at [`paths::MAX_FILE_BYTES`].
//! * `export::assemble` deliberately does **not**. An export is the whole
//!   site, every block artifact and every block source — megabytes, uncapped —
//!   and holding the mutex across it would block editing for the export's
//!   duration. It admits the second failure mode above and maps it to a
//!   retry-able `409` (`export::source_gone`) rather than to an internal
//!   error, which is the honest answer for a read that can be repeated.
//!
//! So the rule is not "readers take the lock" but: *a request's manifest read
//! is locked, unless it is a hint; a content read is locked when it is bounded
//! and mapped to a conflict when it is not.* `export`'s `source_gone` states
//! the same pair from its side.
//!
//! ## What it costs
//!
//! A read paces behind a mutation instead of failing. The status poll pays the
//! most for that: it runs on a fixed interval, so during a collector pass —
//! which holds the lock from its blob listing through a loop of sequential
//! deletes — a waiter accrues
//! per interval and `futures::lock::Mutex` is first-in-first-out, which would
//! queue the user's next save behind all of them. That is why the page's poll
//! now carries an in-flight guard (`assets/dev.js`): at most one status
//! request is outstanding, so the pass costs one waiter rather than one per
//! tick.
//!
//! The deadlock rule is unchanged and the readers keep it: the lock is never
//! held across an `activation::request`, so nothing holding it waits on the
//! queue, inside which an activation takes it: `activation::workspace_site`
//! for every one, `activation::Run` for a rollback and for one that fails.
//! The former carries the full argument.
//!
//! # An edit is made to the site that is live
//!
//! A rollback that failed can leave its site in the workspace, when putting
//! back what was there fails too. A change to `site/` takes that out before it
//! reads the manifest (`lock_for_edit`), so its hash check, its save and the
//! publish that follows are all about the site that is live.
//!
//! # Refusal shapes
//!
//! * A hash mismatch is a real `409` *response* whose body is
//!   [`FileConflict`] — the caller needs the current state, and an error
//!   terminal renders `{error, message}` instead.
//! * Everything else is an error terminal built by the block's own
//!   `no_store_error` / `no_store_error_status`: a bad path or body is `400`
//!   — a file of a kind the sandbox does not keep (`Offer::keeps`) among
//!   them, and a write that left `expected_sha256` out, its message naming
//!   each such file with its current hash or as not there yet
//!   (`refuse_missing_expected_hash`) — a size or count over quota is `413`,
//!   a missing file is `404`, and the
//!   block-count quota is `409` (the workspace conflicts with a limit — the
//!   payload is not too large). All of them carry `Cache-Control: no-store`,
//!   as design §12 requires of every `/b/dev` response.
//! * A failed storage call — the manifest, a blob — is classified by
//!   `super::no_store_db_error_internal`: a WRAP denial is a `403` and a
//!   storage quota a `429`, both `no-store`; anything else is the sanitized
//!   `500`.
//! * Content that is damaged, or that the manifest names and the store does
//!   not have, is a `500` that names the file and says what helps
//!   ([`LOST_REMEDY`]). Never a `404`: the path exists.

use std::{collections::BTreeSet, sync::Arc};

use base64ct::{Base64, Encoding};
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream};

use super::{
    activation::{
        self, ActivationError, ActivationIntent, ActivationOutcome, Maintenance, ProgressStep,
    },
    blobs, content,
    contracts::{
        FileConflict, FileDeleteRequest, FileDeleteResponse, FileEncoding, FileListQuery,
        FileListResponse, FileReadRequest, FileReadResponse, FileWriteBatchConflict,
        FileWriteBatchRequest, FileWriteBatchResponse, FileWriteRequest, FileWriteResponse,
    },
    generation::GenerationSummary,
    no_store, no_store_db_error_internal, no_store_error, no_store_error_status,
    offer::{Limits, Offer},
    paths::{self, WorkspaceArea},
    repo::generations::GenerationCause,
    workspace::{self, FileEntry, Workspace},
    DevShared,
};
use crate::{blocks::crud, pages_site};

/// What helps when the content of a file is damaged or gone: follows
/// [`content::lost`]'s sentence, which names the file. Writing it stores its
/// content again ([`blobs::put_hashed`]).
pub(super) const LOST_REMEDY: &str = "Write the file again, or delete it";

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /b/dev/api/files` — the workspace manifest, optionally prefix-filtered.
pub async fn handle_list(ctx: &dyn Context, shared: &DevShared, msg: &Message) -> OutputStream {
    let query = FileListQuery::from_message(msg);
    // Under the mutation lock: `workspace::load` snapshots the object and then
    // reads it, and a save landing in between invalidates the snapshot (see
    // this module's header).
    let ws = {
        let _serialized = shared.workspace_manifest.lock().await;
        match workspace::load(ctx).await {
            Ok(ws) => ws,
            Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
        }
    };
    let prefix = query.prefix.unwrap_or_default();
    // `Workspace::files` is a `BTreeMap`, so this is already path-ordered.
    let files: Vec<FileEntry> = ws
        .files
        .values()
        .filter(|entry| entry.path.starts_with(&prefix))
        .cloned()
        .collect();
    no_store().json(&FileListResponse { files })
}

/// `POST /b/dev/api/files/read` — one file's content.
pub async fn handle_read(
    ctx: &dyn Context,
    shared: &DevShared,
    input: InputStream,
) -> OutputStream {
    let request: FileReadRequest = match read_body(input).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    if let Err(refused) = shared.workspace.offer.area(&request.path) {
        return no_store_error(ErrorCode::InvalidArgument, &refused);
    }
    // The lock spans the manifest load AND the blob fetch, which is the whole
    // point: an entry and the content it names are one fact, and a read that
    // released between them would be holding a manifest a mutation has since
    // replaced — the blob it names is exactly what the collector reclaims.
    let _serialized = shared.workspace_manifest.lock().await;
    let ws = match workspace::load(ctx).await {
        Ok(ws) => ws,
        Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
    };
    let Some(entry) = ws.get(&request.path) else {
        return no_store_error(
            ErrorCode::NotFound,
            &format!("no file at {:?}", request.path),
        );
    };
    let bytes = match blobs::get(ctx, &entry.sha256).await {
        Ok(bytes) => bytes,
        // Under the lock this cannot mean "a mutation moved underneath the
        // read".
        Err(e) => {
            return match content::lost(&entry.path, &e) {
                Some(lost) => {
                    no_store_error(ErrorCode::DataLoss, &format!("{lost}. {LOST_REMEDY}."))
                }
                None => no_store_db_error_internal(e, "dev workspace blob read"),
            }
        }
    };
    let (encoding, content) = encode_content(entry.content_type(), bytes);
    no_store().json(&FileReadResponse {
        path: entry.path.clone(),
        sha256: entry.sha256.clone(),
        size: entry.size,
        encoding,
        content,
    })
}

/// `POST /b/dev/api/files/write` — create or replace one file.
pub async fn handle_write(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    input: InputStream,
) -> OutputStream {
    let request: FileWriteRequest = match read_body(input).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    let offer = shared.workspace.offer;
    let limits = offer.limits();
    let area = match area_to_write(offer, &request.path) {
        Ok(area) => area,
        Err(refused) => return no_store_error(ErrorCode::InvalidArgument, &refused),
    };
    // From here on `expected` is what the caller asserted: `None` is an
    // explicit `null`. A left-out key never gets past this line.
    let Some(expected) = request.expected_sha256.as_ref().map(Option::as_deref) else {
        return refuse_missing_expected_hash(ctx, &[request.path.as_str()]).await;
    };
    // Refuse an over-large body BEFORE decoding it. `content` is already in
    // memory as part of the parsed request; decoding would allocate the same
    // payload a second time, so a hostile body must not get that far. The
    // bound is a *lower* bound on the decoded length, so this only ever
    // refuses what the exact check below would refuse anyway.
    if min_decoded_len(request.encoding, &request.content) > limits.max_file_bytes {
        return too_large(&format!(
            "the {} body decodes to more than the {}-byte file limit",
            encoding_label(request.encoding),
            limits.max_file_bytes
        ));
    }
    let bytes = match decode_content(request.encoding, &request.content) {
        Ok(bytes) => bytes,
        Err(detail) => return no_store_error(ErrorCode::InvalidArgument, &detail),
    };
    if bytes.len() > limits.max_file_bytes {
        return too_large(&format!(
            "file is {} bytes; the limit is {} bytes",
            bytes.len(),
            limits.max_file_bytes
        ));
    }
    if let Err(refusal) =
        refuse_shadowed_site_files(shared, &area, std::iter::once(request.path.as_str()))
    {
        return refusal;
    }

    // The manifest is read, changed and written back under
    // `shared.workspace_manifest`, so two writers cannot each save a snapshot
    // that predates the other. The guard is dropped before the publish below:
    // the mutation is what has to be serialized, not the activation it asks
    // for.
    let entry = {
        let _serialized = match lock_for_edit(ctx, shared, &area).await {
            Ok(held) => held,
            Err(refusal) => return refusal,
        };
        let mut ws = match workspace::load(ctx).await {
            Ok(ws) => ws,
            Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
        };
        let current = ws.get(&request.path);
        if !hash_matches(current, expected) {
            return conflict(&request.path, current);
        }

        // One name cannot be both a file and a directory in the store the
        // workspace is published to — see [`collision_refusal`].
        if let Some(clash) = ws.path_collision(&request.path) {
            return collision_refusal(&request.path, clash);
        }

        // How much the blob store would grow by. Content some entry already
        // names is certainly stored (the collector only reclaims unreachable
        // blobs), so re-writing it — an undo, or the same asset at a second
        // path — needs no headroom. Content that is stored but unreferenced is
        // treated as if it were new: those bytes are garbage awaiting
        // collection, and refusing rather than assuming they will be there is
        // the safe direction.
        let sha = blobs::sha256_hex(&bytes);
        let new_blob_bytes = if ws.references(&sha) {
            0
        } else {
            bytes.len() as u64
        };
        if let Err(e) = check_quotas(&limits, &ws, &request.path, &area, new_blob_bytes)
            .and_then(|()| check_site_size(&limits, &ws, &area, &[(&request.path, &bytes)]))
        {
            return e.into_response(offer);
        }

        // Store, then save. The other order would let a manifest name a blob
        // that was never written, and every later read of that path would be a
        // 500. In this order a save that fails leaves a blob in the store that
        // no counter includes — and a retry of the same write finds it stored
        // and charges nothing either — so the quota under-counts the store
        // until the next collection, which sets both counters from the store's
        // own listing (`super::gc`) rather than from what was charged.
        match blobs::put_hashed(ctx, &sha, &bytes).await {
            // Charge the workspace only when the store actually grew.
            Ok(blobs::Stored::New) => ws.record_blob_stored(bytes.len() as u64),
            Ok(blobs::Stored::Deduplicated | blobs::Stored::Repaired) => {}
            Err(e) => return no_store_db_error_internal(e, "dev workspace blob write"),
        }
        let entry = ws.insert(&request.path, sha, bytes.len() as u64);
        if let Err(e) = workspace::save(ctx, &ws).await {
            return no_store_db_error_internal(e, "dev workspace save");
        }
        shared.workspace.was_saved(&entry);
        entry
    };

    // Publish, if the file that changed is one the site serves. The order is
    // load-bearing: the workspace is saved first, and the activation reads it
    // back, so the generation is composed from persisted state. An activation
    // that published content the workspace had lost would be unreproducible
    // from the workspace it claims to project.
    let outcome = match publish_if_site(ctx, shared, &area, GenerationCause::SiteWrite).await {
        Ok(outcome) => outcome,
        Err(refusal) => return refusal,
    };
    let (generation, progress) = split_outcome(outcome);
    no_store().json(&FileWriteResponse {
        path: entry.path,
        sha256: entry.sha256,
        size: entry.size,
        generation,
        progress,
    })
}

/// One `write-batch` entry once its path is validated and its content decoded.
struct DecodedWrite<'a> {
    path: &'a str,
    bytes: Vec<u8>,
    /// The `expected_sha256` the caller sent: `None` is an explicit `null`.
    /// A left-out key is refused before any entry is built.
    expected: Option<&'a str>,
}

/// `POST /b/dev/api/files/write-batch` — create or replace several files as
/// one change.
///
/// Every hash is checked first, then [`store_files`] checks every collision
/// and quota before any blob is stored — so a refusal on the fourth file has
/// stored nothing for the first three — and saves the manifest once. The one
/// exception is a blob store that fails midway: the blobs already stored are
/// charged by saving the workspace's counters, and only its counters, before
/// the refusal; no entry of the batch is saved. A `site/` batch then publishes
/// ONE generation; a `blocks/` batch stages, exactly as a single write under
/// `blocks/` does.
///
/// The whole batch is decoded up front — at worst [`paths::MAX_BATCH_FILES`]
/// × [`paths::MAX_FILE_BYTES`], 32 MiB — because the hash check needs every
/// file's bytes before the first store, and holding them beats decoding
/// twice.
pub async fn handle_write_batch(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    input: InputStream,
) -> OutputStream {
    let request: FileWriteBatchRequest = match read_body(input).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    if request.files.is_empty() || request.files.len() > paths::MAX_BATCH_FILES {
        return no_store_error(
            ErrorCode::InvalidArgument,
            &format!(
                "a batch writes 1 to {} files; this one has {}",
                paths::MAX_BATCH_FILES,
                request.files.len()
            ),
        );
    }

    // Validate, pin the area, and decode every file before the workspace is
    // touched. One area per call: a `site/` batch publishes and a `blocks/`
    // batch only stages, and one call has to mean one of those.
    let offer = shared.workspace.offer;
    let max_file_bytes = offer.limits().max_file_bytes;
    let mut area: Option<WorkspaceArea> = None;
    let mut seen = BTreeSet::new();
    let mut decoded: Vec<DecodedWrite> = Vec::with_capacity(request.files.len());
    // Entries that left `expected_sha256` out. Collected over the whole batch
    // so one refusal names them all; nothing is decoded once one is found.
    let mut missing: Vec<&str> = Vec::new();
    for file in &request.files {
        let this_area = match area_to_write(offer, &file.path) {
            Ok(area) => area,
            Err(refused) => {
                return no_store_error(
                    ErrorCode::InvalidArgument,
                    &format!("{:?}: {refused}", file.path),
                )
            }
        };
        match &area {
            None => area = Some(this_area),
            Some(first) if *first != this_area => {
                return no_store_error(
                    ErrorCode::InvalidArgument,
                    &format!(
                        "a batch writes one area — all under site/, or all under one \
                         blocks/<name>/: {:?} is not in the same area as {:?}",
                        file.path, request.files[0].path
                    ),
                );
            }
            Some(_) => {}
        }
        if !seen.insert(file.path.as_str()) {
            return no_store_error(
                ErrorCode::InvalidArgument,
                &format!("{:?} appears twice in the batch", file.path),
            );
        }
        let Some(expected) = file.expected_sha256.as_ref().map(Option::as_deref) else {
            missing.push(&file.path);
            continue;
        };
        if !missing.is_empty() {
            // The batch is refused anyway; keep checking paths and keys only.
            continue;
        }
        // Before decoding, for the reason `handle_write` gives: a hostile
        // body must not be allocated a second time.
        if min_decoded_len(file.encoding, &file.content) > max_file_bytes {
            return too_large(&format!(
                "{:?}: the {} body decodes to more than the {max_file_bytes}-byte file limit",
                file.path,
                encoding_label(file.encoding),
            ));
        }
        let bytes = match decode_content(file.encoding, &file.content) {
            Ok(bytes) => bytes,
            Err(detail) => {
                return no_store_error(
                    ErrorCode::InvalidArgument,
                    &format!("{:?}: {detail}", file.path),
                )
            }
        };
        if bytes.len() > max_file_bytes {
            return too_large(&format!(
                "{:?} is {} bytes; the limit is {max_file_bytes} bytes",
                file.path,
                bytes.len(),
            ));
        }
        decoded.push(DecodedWrite {
            path: &file.path,
            bytes,
            expected,
        });
    }
    if !missing.is_empty() {
        return refuse_missing_expected_hash(ctx, &missing).await;
    }
    let Some(area) = area else {
        unreachable!("a batch of at least one file has the area of its first file");
    };
    // Every path, before the workspace is touched: one shadowed file refuses
    // the whole batch and nothing is stored.
    if let Err(refusal) =
        refuse_shadowed_site_files(shared, &area, decoded.iter().map(|file| file.path))
    {
        return refusal;
    }

    // Under `shared.workspace_manifest` for the reason `handle_write` gives,
    // and released before the publish below for the same one.
    let mut written = {
        let _serialized = match lock_for_edit(ctx, shared, &area).await {
            Ok(held) => held,
            Err(refusal) => return refusal,
        };
        let mut ws = match workspace::load(ctx).await {
            Ok(ws) => ws,
            Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
        };

        // Every hash first. One stale entry refuses the whole batch and names
        // every stale entry, so a caller that has fallen behind re-reads once.
        let conflicts: Vec<FileConflict> = decoded
            .iter()
            .filter(|file| !hash_matches(ws.get(file.path), file.expected))
            .map(|file| FileConflict::new(file.path, ws.get(file.path)))
            .collect();
        if !conflicts.is_empty() {
            return no_store()
                .status(409)
                .json(&FileWriteBatchConflict { conflicts });
        }

        let files: Vec<(&str, &[u8])> = decoded
            .iter()
            .map(|file| (file.path, file.bytes.as_slice()))
            .collect();
        let written = match store_files(ctx, offer, &mut ws, &area, &files).await {
            Ok(written) => written,
            Err(refusal) => return refusal,
        };
        for entry in &written {
            shared.workspace.was_saved(entry);
        }
        written
    };
    written.sort_by(|a, b| a.path.cmp(&b.path));

    // One publish for the whole batch, after the save, for the reason
    // `handle_write` gives for its own.
    let outcome = match publish_if_site(ctx, shared, &area, GenerationCause::SiteWrite).await {
        Ok(outcome) => outcome,
        Err(refusal) => return refusal,
    };
    let (generation, progress) = split_outcome(outcome);
    no_store().json(&FileWriteBatchResponse {
        files: written,
        generation,
        progress,
    })
}

/// Write several files into the loaded workspace `ws` as one change, and
/// save it: the half of a multi-file write that comes after the caller's own
/// checks, shared by [`handle_write_batch`] and `scaffold::handle_create`.
///
/// The caller holds `DevShared::workspace_manifest` and loaded `ws` under it; `files`
/// are workspace-relative paths in `area`, each with its bytes, with no path
/// twice. `offer` is the sandbox's, whose limits the workspace is held to.
/// Returns the written entries in `files` order, or the refusal to send.
///
/// # Every check before any store
///
/// EVERY file's collision and quota is checked before ANY blob is stored.
/// Checking one and storing it before checking the next means a refusal on
/// the second returns without ever reaching the save — leaving the first
/// one's blob in the store while the `record_blob_stored` that charges for it
/// is discarded with `ws`. [`check_quotas`] bounds on `blob_bytes` precisely
/// because a blob no entry names still occupies the author's storage, so each
/// such refusal would open a hole in the accounting that stays open until the
/// next collection resets the counters from the store (`super::gc`) — and a
/// `blocks/` write triggers no collection, so a caller sitting on the limit
/// could widen it past [`paths::MAX_WORKSPACE_BYTES`] by retrying.
///
/// The checks run against a projection rather than against `ws`, so each file
/// is counted on top of the ones ahead of it in this same call: `site/a`
/// followed by `site/a/b.css` is a collision, a batch whose files fit one at a
/// time but not together is over quota, and two files with identical content
/// cost what the store will actually charge for them — once. How large the
/// site would be is a question about the whole change instead
/// ([`check_site_size`]), so it is asked once, after them.
///
/// # Store, then record, then save
///
/// A manifest naming a blob that was never written would 500 on every later
/// read of that path, so every blob is stored before any entry is inserted —
/// which also means a store that fails on the second file does not leave the
/// first one named by a half-written change. If a store fails midway, the
/// blobs already written are charged for even though no entry will ever name
/// them: they are in the store, `blob_bytes` is what the store holds, and the
/// next collection frees them and resets the counters from what is left. So
/// the workspace is saved with those counters (and nothing else changed)
/// before the refusal; one saved without them would under-report storage
/// until then.
///
/// The final save is the one place that charge cannot be kept. If every blob
/// is stored and the save that records them fails, the blobs this call stored
/// are charged by no counter, exactly as [`handle_write`] documents for its
/// own store-then-save: the `record_blob_stored` calls made on `ws` are lost
/// with the save, a retry of the same batch finds the blobs stored and charges
/// nothing, and the quota under-counts the store until the next collection
/// resets both counters from the store's own listing (`super::gc`).
pub(super) async fn store_files(
    ctx: &dyn Context,
    offer: Offer,
    ws: &mut Workspace,
    area: &WorkspaceArea,
    files: &[(&str, &[u8])],
) -> Result<Vec<FileEntry>, OutputStream> {
    let limits = offer.limits();
    let mut projected = ws.clone();
    let mut planned = Vec::with_capacity(files.len());
    for &(path, bytes) in files {
        if let Some(clash) = projected.path_collision(path) {
            return Err(collision_refusal(path, clash));
        }
        let sha = blobs::sha256_hex(bytes);
        // What the blob store would grow by. Content some entry already
        // names is certainly stored, so writing it again costs nothing.
        let new_blob_bytes = if projected.references(&sha) {
            0
        } else {
            bytes.len() as u64
        };
        if let Err(e) = check_quotas(&limits, &projected, path, area, new_blob_bytes) {
            return Err(e.into_response(offer));
        }
        projected.insert(path, sha.clone(), bytes.len() as u64);
        if new_blob_bytes > 0 {
            projected.record_blob_stored(new_blob_bytes);
        }
        planned.push((path, sha, bytes));
    }
    if let Err(e) = check_site_size(&limits, ws, area, files) {
        return Err(e.into_response(offer));
    }

    for (_, sha, bytes) in &planned {
        match blobs::put_hashed(ctx, sha, bytes).await {
            // Charge the workspace only when the store actually grew.
            Ok(blobs::Stored::New) => ws.record_blob_stored(bytes.len() as u64),
            Ok(blobs::Stored::Deduplicated | blobs::Stored::Repaired) => {}
            Err(e) => {
                if let Err(save) = workspace::save(ctx, ws).await {
                    tracing::error!(
                        error = %save,
                        "dev workspace: a blob write failed and the bytes already stored \
                         could not be recorded — blob_bytes under-reports the store until the \
                         next collection"
                    );
                }
                return Err(no_store_db_error_internal(e, "dev workspace blob write"));
            }
        }
    }
    let written = planned
        .into_iter()
        .map(|(path, sha, bytes)| ws.insert(path, sha, bytes.len() as u64))
        .collect();
    if let Err(e) = workspace::save(ctx, ws).await {
        return Err(no_store_db_error_internal(e, "dev workspace save"));
    }
    Ok(written)
}

/// The part of the workspace a write to `path` changes, or the sentence that
/// refuses it: a path that names no file of a workspace, or a file this
/// sandbox does not keep.
fn area_to_write(offer: Offer, path: &str) -> Result<WorkspaceArea, String> {
    let area = offer.area(path)?;
    offer.keeps(path, &area)?;
    Ok(area)
}

/// Refuse a site write whose file the runtime's service worker would shadow:
/// served at `/` + the path after `site/`, it matches one of the service
/// worker's bypass rules, so every request for it goes to the static host and
/// the file would publish and never be shown ([`super::bypass`]). The `400`
/// names the path and the rule.
///
/// Only a `site/` write is checked — a block's source is never requested by
/// URL. The rules are the running worker's, held on
/// [`DevShared::bypass`]; checking them is a lookup, so it runs before the
/// workspace lock and refuses before anything is stored.
fn refuse_shadowed_site_files<'a>(
    shared: &DevShared,
    area: &WorkspaceArea,
    mut paths: impl Iterator<Item = &'a str>,
) -> Result<(), OutputStream> {
    if *area != WorkspaceArea::Site {
        return Ok(());
    }
    paths.try_for_each(|path| {
        shared
            .bypass
            .refuse_shadowed(path)
            .map_err(|refused| no_store_error(ErrorCode::InvalidArgument, &refused))
    })
}

/// The `400` for a path that would make one name both a file and a directory
/// in the store the workspace is published to.
///
/// Refused on the way in, with both paths named, rather than at publish time
/// as an opaque backend type mismatch that then recurs on every later publish
/// — see [`workspace::Workspace::path_collision`].
fn collision_refusal(path: &str, clash: &str) -> OutputStream {
    no_store_error(
        ErrorCode::InvalidArgument,
        &format!(
            "{path:?} cannot be stored: {clash:?} already uses part of that path as a directory, \
             or is a file this path would need as one. A name is a file or a directory, never \
             both — rename one of them."
        ),
    )
}

/// `POST /b/dev/api/files/delete` — drop one file from the manifest.
pub async fn handle_delete(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    input: InputStream,
) -> OutputStream {
    let request: FileDeleteRequest = match read_body(input).await {
        Ok(request) => request,
        Err(refusal) => return refusal,
    };
    let area = match shared.workspace.offer.area(&request.path) {
        Ok(area) => area,
        Err(refused) => return no_store_error(ErrorCode::InvalidArgument, &refused),
    };
    {
        // Same serialization as a write, for the same reason: a delete is a
        // read-modify-write of the whole manifest.
        let _serialized = match lock_for_edit(ctx, shared, &area).await {
            Ok(held) => held,
            Err(refusal) => return refusal,
        };
        let mut ws = match workspace::load(ctx).await {
            Ok(ws) => ws,
            Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
        };
        let current = ws.get(&request.path);
        if !hash_matches(current, Some(&request.expected_sha256)) {
            return conflict(&request.path, current);
        }
        // The blob stays: a generation that can still be rolled back to names
        // it.
        ws.remove(&request.path);
        if let Err(e) = workspace::save(ctx, &ws).await {
            return no_store_db_error_internal(e, "dev workspace save");
        }
    }
    let outcome = match publish_if_site(ctx, shared, &area, GenerationCause::SiteDelete).await {
        Ok(outcome) => outcome,
        Err(refusal) => return refusal,
    };
    collect_if_unpublished(ctx, shared, &area).await;
    let (generation, progress) = split_outcome(outcome);
    no_store().json(&FileDeleteResponse {
        path: request.path,
        generation,
        progress,
    })
}

/// `DevShared::workspace_manifest`, held for a change to a file in `area`; or
/// the refusal to send, when nothing may change there yet.
///
/// Only `site/` can be waiting for something
/// ([`activation::lock_for_site_edit`]). No activation changes a block's
/// source.
async fn lock_for_edit<'a>(
    ctx: &dyn Context,
    shared: &'a DevShared,
    area: &WorkspaceArea,
) -> Result<activation::WorkspaceGuard<'a>, OutputStream> {
    if !matches!(area, WorkspaceArea::Site) {
        return Ok(shared.workspace_manifest.lock().await);
    }
    activation::lock_for_site_edit(ctx, shared)
        .await
        .map_err(ActivationError::into_response)
}

/// Publish the workspace's `site/` half as a new generation, when the file
/// that changed was one the site serves.
///
/// A `blocks/` edit publishes nothing (design §7.2): block source only reaches
/// the runtime through a compile, and republishing on every keystroke in a
/// `.rs` file would rebuild the runtime from an artifact that has not been
/// rebuilt.
///
/// Nothing about the manifest is decided here. [`ActivationIntent::SiteOnly`]
/// says only "publish what the workspace holds", and both halves are resolved
/// inside the queue once this request is the one running: the site from the
/// workspace file this handler has already saved, the blocks from the
/// generation that is active at that moment. Composing a manifest here instead
/// would freeze the block set as it looked *before* an activation that is
/// still in flight — and publishing that would tear the in-flight block back
/// out of the runtime.
async fn publish_if_site(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    area: &WorkspaceArea,
    cause: GenerationCause,
) -> Result<Option<ActivationOutcome>, OutputStream> {
    if !matches!(area, WorkspaceArea::Site) {
        return Ok(None);
    }
    activation::request(
        ctx,
        shared,
        cause,
        ActivationIntent::SiteOnly,
        Maintenance::Deferred,
    )
    .await
    .map(Some)
    .map_err(|e| e.into_response())
}

/// The two halves of a publish a write or delete response carries: the
/// generation, and the phases its activation passed through — or nothing and
/// no phases, when the change was not one the site serves.
fn split_outcome(
    outcome: Option<ActivationOutcome>,
) -> (Option<GenerationSummary>, Vec<ProgressStep>) {
    match outcome {
        Some(outcome) => (Some(outcome.generation), outcome.progress),
        None => (None, Vec::new()),
    }
}

/// Reclaim the blob a delete may have orphaned, when the delete published
/// nothing — after the reply, as an activation's own collection is.
///
/// A `site/` delete activates, and the activation schedules the prune and the
/// collection. A
/// `blocks/` delete does not activate at all (design §7.2: block source only
/// reaches the runtime through a compile), and a block source is named by the
/// workspace and by nothing else — no generation carries a crate, only the
/// artifact compiled from it. So dropping the entry makes its blob garbage
/// immediately, and without this it would stay charged against the workspace's
/// quota until some unrelated site write happened to publish.
///
/// [`activation::maintain`] itself, not a bare `gc::collect`: the rule that
/// pruning comes first and collection second is a property of the two steps,
/// not of the caller that runs them, and this path was safe only for as long
/// as every successful activation happened to leave the ledger inside the
/// window — an invariant nothing stated and that a prune failure (which
/// `maintain` logs and carries on from) breaks.
///
/// After the manifest is saved and outside the lock that saved it: the
/// collector takes that lock itself, and it reads the workspace it is about to
/// collect against rather than the one this handler was holding.
///
/// Failures are logged, not returned — `maintain`'s own contract, and after
/// the reply there is nothing left to return them in: the file *is* deleted,
/// and reporting the delete as failed because the reclaim did would be
/// untrue. The next activation collects instead.
async fn collect_if_unpublished(ctx: &dyn Context, shared: &Arc<DevShared>, area: &WorkspaceArea) {
    if matches!(area, WorkspaceArea::Site) {
        return;
    }
    activation::schedule_maintenance(ctx, shared, Maintenance::Deferred).await;
}

// ---------------------------------------------------------------------------
// Bodies and encodings
// ---------------------------------------------------------------------------

/// Deserialize a request body, refusing a malformed one with a `no-store` 400.
async fn read_body<T: serde::de::DeserializeOwned>(input: InputStream) -> Result<T, OutputStream> {
    crud::read_json_body_or(input, |detail| {
        no_store_error(
            ErrorCode::InvalidArgument,
            &format!("invalid request body: {detail}"),
        )
    })
    .await
}

/// A lower bound on how many bytes `content` decodes to.
///
/// Used to refuse an over-large body before it is decoded into a second
/// allocation. It must never over-estimate, or a legal write would be
/// refused: utf8 is exact (a JSON string's UTF-8 bytes are the file's bytes),
/// and the base64 bound is [`paths::min_base64_decoded_len`] — shared with
/// the artifact-size guard so one formula backs both limits.
fn min_decoded_len(encoding: FileEncoding, content: &str) -> usize {
    match encoding {
        FileEncoding::Utf8 => content.len(),
        FileEncoding::Base64 => paths::min_base64_decoded_len(content),
    }
}

/// How an encoding is named in a refusal.
fn encoding_label(encoding: FileEncoding) -> &'static str {
    match encoding {
        FileEncoding::Utf8 => "utf8",
        FileEncoding::Base64 => "base64",
    }
}

/// Decode a request's `content` field per its declared encoding.
fn decode_content(encoding: FileEncoding, content: &str) -> Result<Vec<u8>, String> {
    match encoding {
        FileEncoding::Utf8 => Ok(content.as_bytes().to_vec()),
        FileEncoding::Base64 => {
            Base64::decode_vec(content).map_err(|e| format!("`content` is not valid base64: {e}"))
        }
    }
}

/// Choose how to hand `bytes` back to the caller.
///
/// `utf8` only when the type *could* be text ([`paths::may_be_text`], which
/// includes the unknown-extension fallback so a `.gitignore` or a `README`
/// comes back editable) **and** the bytes really are UTF-8: a `.txt` holding
/// latin-1 would otherwise be lossily re-encoded by the JSON serializer, and
/// the caller would write back something other than what it read. The stored
/// content type is untouched either way — this decides the envelope, not the
/// file's type.
fn encode_content(content_type: &str, bytes: Vec<u8>) -> (FileEncoding, String) {
    if !paths::may_be_text(content_type) {
        return (FileEncoding::Base64, Base64::encode_string(&bytes));
    }
    // `into_bytes` hands the buffer back on failure, so the UTF-8 check costs
    // no copy of a body that can be half a megabyte.
    match String::from_utf8(bytes) {
        Ok(text) => (FileEncoding::Utf8, text),
        Err(e) => (FileEncoding::Base64, Base64::encode_string(&e.into_bytes())),
    }
}

// ---------------------------------------------------------------------------
// Conflicts and quotas
// ---------------------------------------------------------------------------

/// Whether `expected` describes `current`: `None` means "no file here".
fn hash_matches(current: Option<&FileEntry>, expected: Option<&str>) -> bool {
    match (current, expected) {
        (None, None) => true,
        (Some(entry), Some(expected)) => entry.sha256 == expected,
        _ => false,
    }
}

/// The `400` for writes that left `expected_sha256` out, one clause per file:
/// for a file that exists, its current hash; for one that does not, `null`.
///
/// The hash is there so a caller can compare it with the one it read. Equal,
/// it can resend at once; different, the file changed since it read it — or
/// it never did — and it must read the file before replacing it, exactly as a
/// `409` asks. The message says so: handing out the hash as "send this" would
/// let a caller that never saw an edit write over it, which is what the
/// guard exists to stop. A caller that meant to create a file learns, before
/// anything is written, that the path is taken.
///
/// The workspace is read without `shared.workspace_manifest`: nothing is
/// written, and the hash is a hint the caller checks against its own read —
/// a write landing in between shows up as a `409` on the resend.
async fn refuse_missing_expected_hash(ctx: &dyn Context, paths: &[&str]) -> OutputStream {
    let ws = match workspace::load(ctx).await {
        Ok(ws) => ws,
        Err(e) => return no_store_db_error_internal(e, "dev workspace load"),
    };
    let clauses: Vec<String> = paths
        .iter()
        .map(|path| match ws.get(path) {
            Some(entry) => format!(
                "{path:?} exists with sha256 {} — send it only if that is the hash you read, \
                 otherwise read the file first",
                entry.sha256
            ),
            None => format!("{path:?} does not exist yet — send null to create it"),
        })
        .collect();
    no_store_error(
        ErrorCode::InvalidArgument,
        &format!(
            "`expected_sha256` is required on every write and was left out: {}. Nothing was \
             written.",
            clauses.join("; ")
        ),
    )
}

/// The `413` every size refusal sends.
fn too_large(message: &str) -> OutputStream {
    no_store_error_status(ErrorCode::ResourceExhausted, 413, message)
}

/// The `409` for a hash that does not describe the file as it stands.
fn conflict(path: &str, current: Option<&FileEntry>) -> OutputStream {
    no_store()
        .status(409)
        .json(&FileConflict::new(path, current))
}

/// A workspace-wide limit a write would have crossed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuotaError {
    /// The workspace already holds [`Limits::max_files`] files.
    TooManyFiles,
    /// Storing the new blob would take the workspace's blob store past
    /// [`Limits::max_stored_bytes`].
    WorkspaceFull { would_be: u64 },
    /// The site's files would hold more together than
    /// [`Limits::max_site_bytes`].
    SiteTooLarge { would_be: u64 },
    /// The write would define a [`Limits::max_blocks`]-plus-first block.
    TooManyBlocks,
}

impl QuotaError {
    /// The refusal to send, in a sandbox that offers `offer`.
    ///
    /// Size limits are `413`; the block count is `409`, because nothing about
    /// the request is too large — the workspace's shape conflicts with a limit
    /// on how much the runtime can be asked to rebuild.
    fn into_response(self, offer: Offer) -> OutputStream {
        let limits = offer.limits();
        match self {
            Self::TooManyFiles => too_large(&offer.too_many_files()),
            Self::WorkspaceFull { would_be } => too_large(&format!(
                "the write would take the workspace's stored blobs to {would_be} bytes; the \
                 limit is {} bytes. Superseded and deleted content still counts until it is \
                 collected.",
                limits.max_stored_bytes
            )),
            Self::SiteTooLarge { would_be } => too_large(&pages_site::too_large(would_be)),
            Self::TooManyBlocks => no_store_error(
                ErrorCode::AlreadyExists,
                &format!(
                    "the workspace already defines {} blocks, which is the limit",
                    limits.max_blocks
                ),
            ),
        }
    }
}

/// Whether a write that adds `new_blob_bytes` to the blob store at `path`
/// keeps the workspace inside every limit that holds for one file at a time.
///
/// `new_blob_bytes` is what the *store* would grow by, not the file's size:
/// re-writing content that is already stored grows nothing, and this
/// limit is on stored blobs — including the ones no entry names any more —
/// because that is what actually occupies the user's storage. A limit
/// computed from the live manifest would let two hundred overwrites of one
/// 512 KiB page consume 100 MB while reporting 512 KiB.
///
/// Pure, and separate from the handler, because the interesting cases are the
/// boundaries — a workspace full of unreachable blobs, a block that already
/// exists — and driving hundreds of HTTP writes to reach one of them would
/// test the loop rather than the rule.
fn check_quotas(
    limits: &Limits,
    ws: &Workspace,
    path: &str,
    area: &WorkspaceArea,
    new_blob_bytes: u64,
) -> Result<(), QuotaError> {
    if ws.get(path).is_none() && ws.files.len() >= limits.max_files {
        return Err(QuotaError::TooManyFiles);
    }
    let would_be = ws.blob_bytes.saturating_add(new_blob_bytes);
    if would_be > limits.max_stored_bytes {
        return Err(QuotaError::WorkspaceFull { would_be });
    }
    if let WorkspaceArea::Block(name) = area {
        let names = ws.block_names();
        if !names.iter().any(|known| known == name) && names.len() >= limits.max_blocks {
            return Err(QuotaError::TooManyBlocks);
        }
    }
    Ok(())
}

/// Whether the site stays inside [`Limits::max_site_bytes`] once `files`, no
/// path twice, are written to it as one change.
///
/// The change is measured by what it leaves: a file that is replaced no
/// longer counts, whichever of the batch replaces it. One that leaves the
/// site no larger than it is passes on any size, so a site that is over the
/// limit already, because it came with the sandbox, can still be changed and
/// made smaller.
fn check_site_size(
    limits: &Limits,
    ws: &Workspace,
    area: &WorkspaceArea,
    files: &[(&str, &[u8])],
) -> Result<(), QuotaError> {
    let (Some(max), WorkspaceArea::Site) = (limits.max_site_bytes, area) else {
        return Ok(());
    };
    let held = ws.site_bytes();
    let replaced: u64 = files
        .iter()
        .filter_map(|(path, _)| ws.get(path))
        .map(|entry| entry.size)
        .sum();
    let written: u64 = files.iter().map(|(_, bytes)| bytes.len() as u64).sum();
    let would_be = held - replaced + written;
    if would_be > max && would_be > held {
        return Err(QuotaError::SiteTooLarge { would_be });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sha: &str, size: u64) -> FileEntry {
        FileEntry {
            path: "site/a.css".to_string(),
            sha256: sha.to_string(),
            size,
        }
    }

    #[test]
    fn a_hash_describes_a_file_only_when_both_agree_it_exists() {
        assert!(hash_matches(None, None));
        assert!(hash_matches(Some(&entry("abc", 1)), Some("abc")));
        // A new-file write over a file that exists.
        assert!(!hash_matches(Some(&entry("abc", 1)), None));
        // A replacement of a file that is not there.
        assert!(!hash_matches(None, Some("abc")));
        assert!(!hash_matches(Some(&entry("abc", 1)), Some("def")));
        // Hex is compared verbatim — no case folding, no prefix match.
        assert!(!hash_matches(Some(&entry("abc", 1)), Some("ABC")));
        assert!(!hash_matches(Some(&entry("abc", 1)), Some("ab")));
    }

    #[test]
    fn utf8_text_comes_back_as_text_and_everything_else_as_base64() {
        assert_eq!(
            encode_content("text/plain; charset=utf-8", b"hi".to_vec()),
            (FileEncoding::Utf8, "hi".to_string())
        );
        assert_eq!(
            encode_content("image/png", vec![0x89, 0x50]),
            (FileEncoding::Base64, Base64::encode_string(&[0x89, 0x50]))
        );
        // Textual by extension, but not actually UTF-8: base64 rather than a
        // lossy re-encode.
        let latin1 = vec![0xffu8, 0xfe];
        assert_eq!(
            encode_content("text/plain; charset=utf-8", latin1.clone()),
            (FileEncoding::Base64, Base64::encode_string(&latin1))
        );
        // Unknown type, valid UTF-8: still handed back as text. This is the
        // `.gitignore` / `README` case.
        assert_eq!(
            encode_content(wafer_core::mime::UNKNOWN, b"target/\n".to_vec()),
            (FileEncoding::Utf8, "target/\n".to_string())
        );
        // Unknown type, not UTF-8: base64.
        assert_eq!(
            encode_content(wafer_core::mime::UNKNOWN, latin1.clone()),
            (FileEncoding::Base64, Base64::encode_string(&latin1))
        );
    }

    #[test]
    fn content_decodes_per_the_declared_encoding() {
        assert_eq!(decode_content(FileEncoding::Utf8, "hi"), Ok(b"hi".to_vec()));
        assert_eq!(
            decode_content(FileEncoding::Base64, &Base64::encode_string(&[1, 2, 3])),
            Ok(vec![1, 2, 3])
        );
        assert!(decode_content(FileEncoding::Base64, "not base64!!").is_err());
        // A base64 body is never silently taken as text.
        assert_eq!(
            decode_content(FileEncoding::Utf8, "aGk="),
            Ok(b"aGk=".to_vec())
        );
    }

    /// [`super::check_quotas`] under the limits of a sandbox that offers
    /// everything, which are the workspace's own.
    fn check_quotas(
        ws: &Workspace,
        path: &str,
        area: &WorkspaceArea,
        new_blob_bytes: u64,
    ) -> Result<(), QuotaError> {
        super::check_quotas(&Offer::Everything.limits(), ws, path, area, new_blob_bytes)
    }

    /// Build a workspace whose entries are `files`, charged as if each had
    /// been stored once — the state a run of successful writes leaves behind.
    fn workspace_with(files: &[(&str, u64)]) -> Workspace {
        let mut ws = Workspace::default();
        for (path, size) in files {
            ws.insert(path, format!("sha-{path}"), *size);
            ws.record_blob_stored(*size);
        }
        ws
    }

    #[test]
    fn a_write_inside_every_limit_is_allowed() {
        let ws = workspace_with(&[("site/a.css", 10)]);
        assert_eq!(
            check_quotas(&ws, "site/b.css", &WorkspaceArea::Site, 10),
            Ok(())
        );
    }

    /// A body far too large must be refused from its encoded length alone,
    /// before it is decoded into a second copy. That is what the guard is
    /// for — a hostile body, not a body one byte over.
    #[test]
    fn an_over_large_body_is_refused_from_its_encoded_length() {
        let hostile = paths::MAX_FILE_BYTES * 2;
        assert!(min_decoded_len(FileEncoding::Utf8, &"x".repeat(hostile)) > paths::MAX_FILE_BYTES);
        // 4 base64 characters per 3 bytes.
        let encoded = "A".repeat(hostile.div_ceil(3) * 4);
        assert!(min_decoded_len(FileEncoding::Base64, &encoded) > paths::MAX_FILE_BYTES);

        // utf8 is exact, so even one byte over is caught before decoding.
        assert!(
            min_decoded_len(FileEncoding::Utf8, &"x".repeat(paths::MAX_FILE_BYTES + 1))
                > paths::MAX_FILE_BYTES
        );
        // base64's bound is short by up to two bytes (it cannot know how much
        // of the tail is padding), so a body a byte or two over slips past
        // this guard and is caught by the exact check after decoding. Both
        // refuse; only the first avoids the allocation.
        let just_over = vec![b'z'; paths::MAX_FILE_BYTES + 1];
        assert!(
            min_decoded_len(FileEncoding::Base64, &Base64::encode_string(&just_over))
                <= paths::MAX_FILE_BYTES
        );
        assert_eq!(
            decode_content(FileEncoding::Base64, &Base64::encode_string(&just_over))
                .expect("decodes")
                .len(),
            paths::MAX_FILE_BYTES + 1
        );
    }

    /// The bound must never over-estimate, or a legal write is refused before
    /// anything looks at the real bytes.
    #[test]
    fn the_pre_decode_bound_never_exceeds_the_real_decoded_length() {
        for len in 0..64usize {
            let bytes = vec![b'z'; len];
            let encoded = Base64::encode_string(&bytes);
            assert!(
                min_decoded_len(FileEncoding::Base64, &encoded) <= len,
                "base64 bound over-estimated at len {len}"
            );
            let text = "z".repeat(len);
            assert_eq!(min_decoded_len(FileEncoding::Utf8, &text), len);
        }
        // A file exactly at the limit must survive the pre-check in both
        // encodings.
        let at_limit = vec![b'z'; paths::MAX_FILE_BYTES];
        assert!(
            min_decoded_len(FileEncoding::Base64, &Base64::encode_string(&at_limit))
                <= paths::MAX_FILE_BYTES
        );
        assert!(
            min_decoded_len(FileEncoding::Utf8, &"z".repeat(paths::MAX_FILE_BYTES))
                <= paths::MAX_FILE_BYTES
        );
    }

    #[test]
    fn the_file_count_limit_counts_new_paths_only() {
        let files: Vec<(String, u64)> = (0..paths::MAX_FILES)
            .map(|i| (format!("site/f{i}.txt"), 1))
            .collect();
        let ws = workspace_with(
            &files
                .iter()
                .map(|(p, s)| (p.as_str(), *s))
                .collect::<Vec<_>>(),
        );
        assert_eq!(ws.files.len(), paths::MAX_FILES);
        assert_eq!(
            check_quotas(&ws, "site/one-more.txt", &WorkspaceArea::Site, 1),
            Err(QuotaError::TooManyFiles)
        );
        // Replacing a file the workspace already holds adds no path, so a
        // full workspace stays editable.
        assert_eq!(
            check_quotas(&ws, "site/f0.txt", &WorkspaceArea::Site, 1),
            Ok(())
        );
    }

    #[test]
    fn the_byte_limit_bounds_stored_blobs_not_the_live_manifest() {
        let ws = workspace_with(&[("site/a.css", paths::MAX_WORKSPACE_BYTES)]);
        assert_eq!(
            check_quotas(&ws, "site/b.css", &WorkspaceArea::Site, 1),
            Err(QuotaError::WorkspaceFull {
                would_be: paths::MAX_WORKSPACE_BYTES + 1
            })
        );
        // A write that stores nothing new — content some entry already names
        // — needs no headroom even at the limit.
        assert_eq!(
            check_quotas(&ws, "site/a.css", &WorkspaceArea::Site, 0),
            Ok(())
        );
        // Exactly at the limit is allowed.
        let ws = workspace_with(&[("site/a.css", paths::MAX_WORKSPACE_BYTES - 1)]);
        assert_eq!(
            check_quotas(&ws, "site/b.css", &WorkspaceArea::Site, 1),
            Ok(())
        );
    }

    /// The regression this quota exists for: content that is stored but no
    /// longer reachable still costs. A limit read off the live manifest would
    /// see an empty workspace here and wave the write through.
    #[test]
    fn unreferenced_blobs_still_count_against_the_limit() {
        let mut ws = Workspace::default();
        // 128 overwrites of a 512 KiB page, then a delete: nothing reachable,
        // 64 MiB stored.
        for _ in 0..(paths::MAX_WORKSPACE_BYTES / paths::MAX_FILE_BYTES as u64) {
            ws.record_blob_stored(paths::MAX_FILE_BYTES as u64);
        }
        assert!(ws.files.is_empty());
        assert_eq!(ws.total_bytes(), 0);
        assert_eq!(ws.blob_bytes, paths::MAX_WORKSPACE_BYTES);

        assert_eq!(
            check_quotas(&ws, "site/a.css", &WorkspaceArea::Site, 1),
            Err(QuotaError::WorkspaceFull {
                would_be: paths::MAX_WORKSPACE_BYTES + 1
            })
        );
        // Collecting one blob makes room again: the collector resets the
        // counters to what is left in the store.
        let (bytes, count) = (ws.blob_bytes, ws.blob_count);
        ws.reset_blob_totals(bytes - paths::MAX_FILE_BYTES as u64, count - 1);
        assert_eq!(
            check_quotas(&ws, "site/a.css", &WorkspaceArea::Site, 1),
            Ok(())
        );
    }

    #[test]
    fn the_block_limit_counts_distinct_blocks_not_files() {
        let files: Vec<(String, u64)> = (0..paths::MAX_BLOCKS)
            .map(|i| (format!("blocks/b{i}/src/lib.rs"), 1))
            .collect();
        let ws = workspace_with(
            &files
                .iter()
                .map(|(p, s)| (p.as_str(), *s))
                .collect::<Vec<_>>(),
        );
        assert_eq!(ws.block_names().len(), paths::MAX_BLOCKS);
        assert_eq!(
            check_quotas(
                &ws,
                "blocks/extra/src/lib.rs",
                &WorkspaceArea::Block("extra".to_string()),
                1
            ),
            Err(QuotaError::TooManyBlocks)
        );
        // A second file in a block that already exists is not a new block.
        assert_eq!(
            check_quotas(
                &ws,
                "blocks/b0/Cargo.toml",
                &WorkspaceArea::Block("b0".to_string()),
                1
            ),
            Ok(())
        );
        // Nor is a site file affected by the block count.
        assert_eq!(
            check_quotas(&ws, "site/a.css", &WorkspaceArea::Site, 1),
            Ok(())
        );
    }
}
