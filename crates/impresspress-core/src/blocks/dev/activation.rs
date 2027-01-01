//! The activation queue: one serialized path from "here is the state I want"
//! to "that state is live".
//!
//! # Why a queue at all
//!
//! Activation is not atomic. It journals, may rebuild the runtime, and writes
//! a set of files into a folder browsers are reading. Two of those running at
//! once would interleave their publishes and their journal writes, and the
//! result would be a site assembled from two generations. So exactly one runs
//! at a time, and the rest wait.
//!
//! What an activation leaves behind — retention's prune and the collector
//! (`maintain`) — is not part of it. Once the commit is written the
//! generation is live, and the caller's [`Maintenance`] says when the
//! cleanup runs: after the request's reply for a request
//! ([`Maintenance::Deferred`]), before returning for boot, which has no
//! reply to wait for ([`Maintenance::Inline`]). Deferred, it runs outside
//! the queue and may interleave with the next activation. That is sound
//! because an activation composes its manifest and inserts its staged row
//! inside one hold of the workspace lock the collector also takes
//! (`workspace_site`; [`super::gc`], "When it runs"). Two passes do not
//! interleave with each other (`DevShared::maintenance`).
//!
//! Requests that arrive during an activation **coalesce** (design §7.3): the
//! queue keeps only the latest desired manifest, and every waiter resolves
//! with the generation that ends up carrying its change. An agent that writes
//! six files in a row therefore publishes twice — once for the file it started
//! with, once for the other five — rather than six times, and no caller is
//! told its write landed before it did.
//!
//! # One order, and one way back
//!
//! An activation changes things that cannot change together: the runtime, the
//! published folder, the workspace (a rollback replaces its site) and the
//! ledger with its journal. It begins with one write
//! ([`repo::stage_activation`]): the generation is in the ledger, the journal
//! names it, and the rows a seed brings with it are in their tables, or none
//! of it is. `Run` changes the rest in one order. It checks the content,
//! rebuilds the runtime if the block set is new, journals that the generation
//! is being published and makes that durable
//! ([`super::control::RuntimeControl::persist`]), writes the site's files,
//! gives a rollback's site to the workspace, and commits. Whatever stops it
//! on the way, something finishes the job:
//!
//! * A step that **fails** ends in `Run::abandon`, the only way out before
//!   the commit. It puts back what had changed and marks the generation
//!   `Failed`.
//! * A **process that ends** leaves things as they were at that moment. No
//!   site file is written before the journal is durable, so the next start
//!   reads there which generation was being published, and finishes it
//!   ([`converge_on_boot`]).
//!
//! The commit is one write ([`repo::commit_activation`]), and nothing that
//! follows it fails the activation: the generation is live. What was recorded
//! about a seed that was not live yet goes in that write.
//!
//! **The journal is at rest only when nothing is owed.** Putting something
//! back can fail as well, on a disk that is full for example. The journal then
//! goes on naming the generation, in phase `Failed`, and `settle` undoes it
//! before anything else changes: before the next edit of the site is saved
//! (`lock_for_site_edit`), before the next activation composes its manifest,
//! and at the next start. It is undone and not finished, because its caller
//! was told that it failed. Until that works nothing new is published, and
//! whoever asks for it is told why. (A start goes by the journal as it was
//! last saved. If the failure could not be saved either, it finds a publish
//! that was cut off, and finishes that.)
//!
//! What can never be put back is not owed. A file of the live site whose
//! content is damaged or no longer stored is passed over
//! ([`republish_site`]): the published folder keeps what it has at its path,
//! and the generation that failed names it.
//!
//! # Why it lives on `DevShared`
//!
//! The browser runtime is rebuilt (and the dev block re-instantiated) by the
//! very activations this queue orders. State held on the block would be
//! discarded halfway through the operation that discarded it, so the queue
//! lives on the `Arc<DevShared>` that outlives any one runtime.
//!
//! # The mutex
//!
//! `std::sync::Mutex`, and the guard is never held across an `await`: every
//! lock is taken inside a small synchronous method ([`ActivationQueue::admit`],
//! [`ActivationQueue::next`]) that returns owned data. That is what keeps the
//! returned futures `Send` on native, and what keeps a single-threaded browser
//! runtime from deadlocking on its own queue.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use futures::{channel::oneshot, lock::MutexGuard};
use serde::{Deserialize, Serialize};
use wafer_block::wire::{database::BatchWrite, storage::STORAGE_FULL};
use wafer_run::{context::Context, WaferError};
#[cfg(feature = "block-dev")]
use wafer_run::{ErrorCode, OutputStream};

#[cfg(feature = "block-dev")]
use super::contracts::Publication;
#[cfg(feature = "block-dev")]
use super::control::GenerationAnnouncement;
use super::{
    blobs,
    control::DynamicBlockSpec,
    gc,
    generation::{self, GenerationManifest, GenerationSummary, SiteManifest},
    publisher::{as_published, publish_site, republish_site},
    repo::{
        self,
        generations::{GenerationCause, GenerationRow, GenerationStatus, NewGeneration},
        runtime_state::{ActivationPhase, RuntimeState},
    },
    retention, seed, workspace,
};
use crate::{stored_content, util::now_millis};

// ---------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------

/// What one activation produced.
#[derive(Debug, Clone)]
pub struct ActivationOutcome {
    /// The generation that is now live.
    pub generation: GenerationSummary,
    /// One step per phase the activation passed through, in order.
    pub progress: Vec<ProgressStep>,
}

// Design §7.5 lists the activating calls; the activation push (design §2.6)
// says only which generation went live, so the timings travel here.
/// One phase of an activation, with how long it took.
///
/// Published in the result of every call that activates a generation — file
/// writes and deletes, staging, block removal, rollback — so the caller that
/// asked for a change sees where its time went.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProgressStep {
    /// The phase this step covers.
    pub phase: ActivationPhase,
    /// Milliseconds spent in it.
    pub ms: u64,
    /// Human-readable detail for the progress panel.
    pub detail: String,
}

/// Why an activation did not happen.
///
/// Three kinds, because they mean three different things to the caller: the
/// request described a state that cannot be built (fix the request), the host
/// could not build it (retry or roll back), or persistence failed (retry).
/// Whichever it is, what was live before is live again; where something could
/// not be put back, the message says so after the failure itself, and whether
/// the next publish or start tries again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationError {
    /// The manifest names content that is damaged or not stored. Reported as
    /// `422`: the request was well-formed and refused on its content.
    Validation(Vec<String>),
    /// [`super::control::RuntimeControl`] refused to build or swap the
    /// runtime. `500`.
    Runtime(String),
    /// The ledger, the journal, the workspace or the object store failed.
    /// `500`.
    Storage(String),
    /// As [`Self::Storage`], because what the sandbox is stored on is full.
    /// `507`.
    Full(String),
}

impl ActivationError {
    /// HTTP status this refusal is sent as.
    pub fn status(&self) -> u16 {
        match self {
            Self::Validation(_) => 422,
            Self::Runtime(_) | Self::Storage(_) => 500,
            Self::Full(_) => 507,
        }
    }

    /// Add `note` to what this error says. The kind, and with it the status,
    /// stays that of the failure it started as.
    fn add(&mut self, note: String) {
        match self {
            Self::Validation(reasons) => reasons.push(note),
            Self::Runtime(message) | Self::Storage(message) | Self::Full(message) => {
                message.push_str("; ");
                message.push_str(&note);
            }
        }
    }

    /// The refusal as a `/b/dev` response.
    ///
    /// Workspace only (`block-dev`): a build without the HTTP surface
    /// activates at boot alone, where a refusal is logged and recorded, never
    /// answered.
    ///
    /// The single place `ActivationError` becomes HTTP, so every endpoint that
    /// activates answers the same status for the same failure. Built through
    /// [`super::no_store_error_status`] rather than [`crate::http::err_internal`]
    /// for two reasons: design §12 requires `Cache-Control: no-store` on every
    /// `/b/dev` response including the refusals, and the message *is* the
    /// product here — the sandbox surfaces build and validation diagnostics to
    /// its agent, and a sanitized "internal error" would delete the only thing
    /// the caller can act on. The route is admin-only at the router, so the
    /// detail never reaches an unauthenticated caller.
    #[cfg(feature = "block-dev")]
    pub fn into_response(self) -> OutputStream {
        let code = match self {
            Self::Validation(_) => ErrorCode::InvalidArgument,
            Self::Runtime(_) | Self::Storage(_) => ErrorCode::Internal,
            Self::Full(_) => ErrorCode::ResourceExhausted,
        };
        super::no_store_error_status(code, self.status(), &self.to_string())
    }
}

impl std::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Validation(reasons) => {
                write!(
                    f,
                    "the generation cannot be activated: {}",
                    reasons.join("; ")
                )
            }
            Self::Runtime(message) => write!(f, "the runtime could not be rebuilt: {message}"),
            Self::Storage(message) | Self::Full(message) => {
                write!(f, "the activation could not be stored: {message}")
            }
        }
    }
}

/// A held `DevShared::workspace_manifest` lock.
pub(super) type WorkspaceGuard<'a> = MutexGuard<'a, ()>;

/// Persistence failures all arrive the same way.
fn storage_error(e: WaferError) -> ActivationError {
    if e.detail_code() == Some(STORAGE_FULL) {
        ActivationError::Full(e.message)
    } else {
        ActivationError::Storage(e.message)
    }
}

/// [`storage_error`] that says what was being done.
fn failed_at(doing: &str, mut e: WaferError) -> ActivationError {
    e.message = format!("{doing} failed: {}", e.message);
    storage_error(e)
}

// ---------------------------------------------------------------------------
// Maintenance
// ---------------------------------------------------------------------------

/// When the retention and collection an activation leaves behind
/// (`maintain`) run. Chosen once, by whoever asks for the activation,
/// because only the caller knows whether a reply is waiting on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maintenance {
    /// After the current request's reply, through [`crate::deferred`]. For
    /// every activation a request asks for: the generation is live before
    /// the reply, and durable before it on every platform that makes a reply
    /// wait for the request's writes — in the browser, by the flush scope's
    /// epoch rule, even for a waiter whose generation was written from
    /// another request's poll — and two directory walks and a manifest
    /// parse per retained generation are not something the caller needs to
    /// wait for.
    Deferred,
    /// Before the activation returns. For the host's boot (seed import and
    /// [`converge_on_boot`]), which runs outside any request: in the browser
    /// a task deferred there has no request to wait for and is dropped, and
    /// boot is not waiting on a reply anyway.
    Inline,
}

/// Run [`maintain`] as `maintenance` says.
///
/// Deferred, the task owns what it uses — the context through
/// [`Context::clone_arc`], as the auth handlers' deferred tasks do, and the
/// shared state through its `Arc` — because it outlives the request that
/// scheduled it.
pub(super) async fn schedule_maintenance(
    ctx: &dyn Context,
    shared: &Arc<super::DevShared>,
    maintenance: Maintenance,
) {
    match maintenance {
        Maintenance::Inline => maintain(ctx, shared).await,
        Maintenance::Deferred => {
            let ctx = ctx.clone_arc();
            let shared = Arc::clone(shared);
            crate::deferred::defer(async move { maintain(&*ctx, &shared).await });
        }
    }
}

// ---------------------------------------------------------------------------
// Intents
// ---------------------------------------------------------------------------

/// What a caller wants to be true, expressed so that it can be resolved
/// against state that is *current when it runs* rather than current when it
/// was asked for.
///
/// This is the whole reason activation takes an intent and not a finished
/// [`GenerationManifest`]. A manifest baked at request time freezes two things
/// that a queued request has no business freezing: the active block set (the
/// journal still names the previous generation while a block activation is in
/// flight, so a site write composed then would publish an empty block set and
/// tear the block back out at dequeue) and the workspace's `site/` half (a
/// caller that read the workspace early but reached the queue late would
/// displace content written after its own read). Both are read inside
/// [`activate`], after the journal, so the newest persisted state always wins.
///
/// A build without `block-dev` has one intent, [`Self::Seed`]: the others are
/// what the workspace's handlers ask for, and they are compiled only with
/// those handlers (`SiteOnly` from a file write, `BlockSet` from a compile or a
/// block removal, `Rollback` from the generations API, `Replace` from a site
/// that is opened).
#[derive(Debug)]
pub enum ActivationIntent {
    /// Publish the workspace's `site/` half, keeping whatever block set is
    /// live. Never rebuilds the runtime (design §7.2) — the block half is
    /// copied from the generation that is active at dequeue, so
    /// `block_set_changed` is false by construction.
    #[cfg(feature = "block-dev")]
    SiteOnly,
    /// Publish `blocks` as the complete desired block set.
    ///
    /// `site` is `None` for "whatever the workspace holds", which is what a
    /// compile or a block removal wants; `Some` is for a caller that is
    /// publishing a site it did not take from the workspace.
    ///
    /// The block set is the caller's, resolved at request time, so two block
    /// activations in flight together would still let the later one's snapshot
    /// win. Design §6.6 allows one compile at a time and the compile lock is
    /// what upholds that; a future that lifts the lock should carry the block
    /// *delta* here rather than the whole set.
    #[cfg(feature = "block-dev")]
    BlockSet {
        /// The site to publish, or `None` for the workspace's own.
        site: Option<SiteManifest>,
        /// Every block the generation runs.
        blocks: Vec<DynamicBlockSpec>,
    },
    /// Republish an earlier generation's manifests under a new id.
    ///
    /// The target is carried rather than re-read because a ledger row is
    /// immutable: the manifest cannot have changed between the handler's
    /// lookup (which is what answers `404`) and the dequeue.
    #[cfg(feature = "block-dev")]
    Rollback {
        /// The generation whose contents are being republished.
        target: GenerationManifest,
        /// Which site it is of ([`GenerationRow::brought_by`]).
        brought_by: Option<String>,
    },
    /// Publish `site`, which is another one, in the place of the workspace's,
    /// and keep whatever block set is live.
    ///
    /// Only where the workspace still holds `expected`, or `site` already.
    /// Otherwise this is [`Self::SiteOnly`]: what was saved meanwhile goes
    /// online, and the caller finds that `site` did not. It runs as a rollback
    /// does, which puts a whole site in place and takes the workspace along.
    #[cfg(feature = "block-dev")]
    Replace {
        /// The site that may be replaced.
        expected: SiteManifest,
        /// The one that takes its place.
        site: SiteManifest,
        /// Where that one is online, if it comes from there.
        from: Option<Publication>,
    },
    /// Generation 0, imported from the seed bundle at a start.
    ///
    /// Carries its manifest whole: the bundle names its site and its blocks
    /// itself, and there is no active generation to take either from.
    Seed {
        /// The manifest the seed bundle describes.
        manifest: GenerationManifest,
        /// The rows the bundle brings, which are stored together with the
        /// generation ([`repo::stage_activation`]) and nowhere before. An
        /// intent that is dropped or superseded takes them with it.
        rows: Vec<BatchWrite>,
    },
}

impl ActivationIntent {
    /// Whether this intent should replace `pending` in the queue's single
    /// slot.
    ///
    /// A site-only publish never displaces a richer pending intent. It has
    /// nothing of its own to lose: every intent publishes a site, and the ones
    /// that do not name one explicitly read the same persisted workspace at
    /// dequeue that this request has already written to. A rollback or a seed
    /// *does* name one explicitly, and replaces the workspace wholesale, so a
    /// site write racing with it was going to be overwritten either way. A
    /// replacement gives way to such a write when its turn comes.
    #[cfg(feature = "block-dev")]
    fn supersedes(&self, pending: &Self) -> bool {
        !matches!(self, Self::SiteOnly) || matches!(pending, Self::SiteOnly)
    }

    /// Whether this intent should replace `pending` in the queue's single
    /// slot: always, in a build whose one intent is [`Self::Seed`], which
    /// names its whole site and block set — the newest seed is the state
    /// asked for.
    #[cfg(not(feature = "block-dev"))]
    fn supersedes(&self, _pending: &Self) -> bool {
        true
    }
}

/// What to stage for an intent.
#[cfg(feature = "block-dev")]
struct Composed {
    manifest: GenerationManifest,
    /// The rows to store with it: a seed's, and none for any other intent.
    rows: Vec<BatchWrite>,
    cause: GenerationCause,
    /// Which site it is of ([`GenerationRow::brought_by`]).
    brought_by: Option<String>,
    /// Where the other site is online that it brings, if it comes from there.
    from: Option<Publication>,
    /// Whether nobody may edit the workspace until it is live.
    holds: bool,
}

/// Resolve `intent`, asked for as `cause`, into what to stage as `id`, against
/// the state that is current now.
///
/// `held` is the caller's `DevShared::workspace_manifest` guard, which it
/// keeps until the manifest's staged row is inserted — see
/// [`workspace_site`].
///
/// Workspace only: a build without `block-dev` has only
/// [`ActivationIntent::Seed`], which carries both whole.
#[cfg(feature = "block-dev")]
async fn compose(
    ctx: &dyn Context,
    held: &WorkspaceGuard<'_>,
    id: &str,
    mut cause: GenerationCause,
    intent: ActivationIntent,
    state: &RuntimeState,
    previous: Option<&(GenerationRow, GenerationManifest)>,
) -> Result<Composed, ActivationError> {
    let active_blocks =
        || previous.map_or_else(Vec::new, |(_row, manifest)| manifest.blocks.clone());
    let mut rows = Vec::new();
    let mut brought_by = match previous {
        Some((row, _manifest)) => row.brought_by.clone(),
        // Which site was here cannot be read any more, so it is taken for
        // another than each that is known.
        None => state.was_ever_live().then(|| id.to_string()),
    };
    let (mut online_at, mut holds) = (None, false);
    let manifest = match intent {
        ActivationIntent::SiteOnly => {
            GenerationManifest::staged(workspace_site(ctx, held).await?, active_blocks())
        }
        ActivationIntent::BlockSet { site, blocks } => {
            let site = match site {
                Some(site) => site,
                None => workspace_site(ctx, held).await?,
            };
            GenerationManifest::staged(site, blocks)
        }
        ActivationIntent::Rollback {
            target,
            brought_by: its,
        } => {
            brought_by = its;
            GenerationManifest::staged(target.site, target.blocks)
        }
        ActivationIntent::Replace {
            expected,
            site,
            from,
        } => {
            let here = workspace_site(ctx, held).await?;
            let is_agreed = here == expected || here == site;
            if is_agreed {
                brought_by = Some(id.to_string());
                online_at = from;
                holds = true;
            } else {
                cause = GenerationCause::SiteWrite;
            }
            GenerationManifest::staged(if is_agreed { site } else { here }, active_blocks())
        }
        ActivationIntent::Seed {
            manifest,
            rows: its_rows,
        } => {
            rows = its_rows;
            brought_by = None;
            manifest
        }
    };
    Ok(Composed {
        manifest,
        rows,
        cause,
        brought_by,
        from: online_at,
        holds,
    })
}

/// The workspace's `site/` half as a site manifest, read from storage.
///
/// # Why this read is locked
///
/// This is the manifest read that backs **every ordinary edit**, not a rare
/// one: `files::handle_write` and `files::handle_delete` release
/// `DevShared::workspace_manifest` before they publish — deliberately, so editing never
/// waits behind a runtime rebuild — and this function then reads the manifest
/// back inside the activation that publish asked for. That released gap is
/// exactly where a second concurrent write takes the lock and saves the
/// manifest, and an unlocked read straddling a save is `super::files`' first
/// failure mode: `workspace::load` snapshots `workspace.json` and then reads
/// its bytes, a save between the two steps replaces the file, and the browser
/// storage layer reports the invalidated snapshot as an internal error rather
/// than a miss. The write whose content was already saved then answers a
/// sanitized `500`.
///
/// So it reads under the same mutex as the mutators: `held` is
/// `DevShared::workspace_manifest`'s guard, taken by [`activate`].
///
/// # Why the guard outlives this read
///
/// [`activate`] keeps it until the manifest composed from this read has its
/// staged row in the ledger. Retention and collection run after a request's
/// reply, outside the queue, so a collection can start while an activation
/// is between composing and inserting. The collector takes this lock, then
/// lists the blobs, then reads the retained rows and the workspace. Released
/// in that gap, a write could replace a path's blob in the workspace and the
/// collector could run before the row naming the old blob existed: it would
/// find the old blob named by nothing and delete it, and the activation
/// would then refuse its own manifest as naming missing content. Held
/// through the insert, one of two things is true of every collection: it
/// took the lock after the insert, so the row is among the roots it reads;
/// or it finished before the read, so this manifest names only blobs that
/// collection kept or that were stored after its listing.
///
/// # Deadlock
///
/// Stated here rather than by analogy to the other holders, because this one
/// and the one a run makes (`Run::adopt_site` for a rollback, `Run::abandon`
/// for any run that fails) are the acquisitions an activation makes *inside*
/// the queue.
///
/// 1. **Nothing enters the queue holding this lock.** Every caller of
///    [`request`] — `files::publish_if_site`, `blocks_api`'s stage and remove,
///    `generations_api`'s rollback, and the seed import of a start — holds
///    no `DevShared::workspace_manifest` guard when it calls. `files.rs` closes its
///    guard's scope before it publishes; the three block-set callers hold
///    `Workspace::compile` instead; the seed importer holds neither. So no
///    task can be waiting on this queue while holding the mutex this takes.
/// 2. **It does not nest with the run's.** One activation makes both, one
///    after the other: this guard is dropped once the staged row is
///    inserted, before `activate_staged` starts the run that may take the
///    next, or given to that run, which then takes none (`Replace`). A run
///    takes it once, and it is dropped with the run, before the maintenance an
///    inline activation runs takes the lock a third time.
/// 3. **The one lock ordering in the block still has no reverse edge.**
///    `compile` is taken above this (`blocks_api`, `generations_api`) and this
///    lock is taken below it; nothing anywhere takes `compile` while holding
///    `workspace`, so `compile → workspace` is the only order that exists.
/// 4. **No holder waits for anything but storage and the database.** This
///    guard spans `settle`, `workspace::load` and `repo::stage_activation`;
///    an edit's spans `settle` and its save; a rollback's the save of the
///    manifest and the commit, and a failed run's what it takes to undo it; a
///    replacement's all of its activation, which keeps the block set and so
///    builds no runtime; the collector's its listing, its roots and its
///    deletes. None of them takes another lock, asks for an activation or
///    builds a runtime inside it.
#[cfg(feature = "block-dev")]
async fn workspace_site(
    ctx: &dyn Context,
    _held: &WorkspaceGuard<'_>,
) -> Result<SiteManifest, ActivationError> {
    let ws = workspace::load(ctx).await.map_err(storage_error)?;
    Ok(SiteManifest {
        files: workspace::site_manifest(&ws),
    })
}

// ---------------------------------------------------------------------------
// The queue
// ---------------------------------------------------------------------------

/// What a waiter is told when the activation it was folded into never
/// finished — the driving request was cancelled, or its task died.
const ABANDONED: &str = "activation abandoned before it completed";

/// The serialized activation queue. One per [`super::DevShared`].
#[derive(Default)]
pub struct ActivationQueue {
    inner: Mutex<QueueState>,
}

#[derive(Default)]
struct QueueState {
    /// Whether an activation is in flight.
    running: bool,
    /// The latest desired state, and everyone waiting for it.
    pending: Option<Pending>,
}

/// A coalesced request: one intent, and every caller that will resolve with
/// its outcome.
struct Pending {
    cause: GenerationCause,
    intent: ActivationIntent,
    waiters: Vec<oneshot::Sender<Result<ActivationOutcome, ActivationError>>>,
}

/// The right to drive the queue, released when it is dropped.
///
/// Liveness is the whole point. `running` was previously cleared only by the
/// driver reaching the end of its own drain loop, so a driver that was
/// cancelled — a dropped request future, a task that panicked — left the flag
/// set forever and every later `request` waited on a oneshot nobody would ever
/// send. `Drop` runs on those paths too, which is what makes the release
/// unconditional.
struct QueueLease<'q> {
    queue: &'q ActivationQueue,
    /// Set once the driver has drained the queue cleanly; `Drop` then has
    /// nothing to do.
    released: bool,
}

impl QueueLease<'_> {
    /// Take the next queued request, or release the queue when there is none.
    ///
    /// Releasing and taking are the same operation on purpose: a gap between
    /// "I found nothing pending" and "I marked myself not running" is a gap in
    /// which a new request would queue behind a driver that has already
    /// stopped draining.
    fn next(&mut self) -> Option<Pending> {
        let mut state = self.queue.inner.lock().expect("activation queue mutex");
        let pending = state.pending.take();
        if pending.is_none() {
            state.running = false;
            self.released = true;
        }
        pending
    }
}

impl Drop for QueueLease<'_> {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        let orphaned = {
            let mut state = self.queue.inner.lock().expect("activation queue mutex");
            state.running = false;
            state.pending.take()
        };
        // Fail the waiters explicitly rather than dropping their senders. A
        // dropped sender is indistinguishable from a bug at the receiving end;
        // an error says what happened, and says it identically on every
        // platform.
        if let Some(pending) = orphaned {
            tracing::warn!(
                waiters = pending.waiters.len(),
                "dev sandbox: an activation was abandoned; failing the requests folded into it",
            );
            for waiter in pending.waiters {
                let _ = waiter.send(Err(ActivationError::Runtime(ABANDONED.to_string())));
            }
        }
    }
}

/// What [`ActivationQueue::admit`] decided for a caller.
enum Admission<'q> {
    /// The caller runs the activation itself, and then drains whatever queued
    /// up behind it. Holds the lease for as long as it does.
    Drive(QueueLease<'q>, GenerationCause, ActivationIntent),
    /// Someone else is running; the caller waits for the coalesced outcome.
    Wait(oneshot::Receiver<Result<ActivationOutcome, ActivationError>>),
}

impl ActivationQueue {
    /// An idle queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many callers are folded into the pending slot right now.
    ///
    /// Test-only observation point: a test that wants to hold an activation
    /// open and prove that requests admitted *meanwhile* coalesce has to know
    /// when they have actually been admitted. Polling futures in a fixed order
    /// is not that — any `.await` on the write path that yields lets the
    /// driver run ahead — so the test waits on this count instead.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_waiters(&self) -> usize {
        self.inner
            .lock()
            .expect("activation queue mutex")
            .pending
            .as_ref()
            .map_or(0, |pending| pending.waiters.len())
    }

    /// Admit one request: drive it, or fold it into the pending state.
    ///
    /// Folding keeps every waiter — a caller whose intent was superseded still
    /// resolves, with the generation that carries its change, because that
    /// generation is composed from the persisted state the caller has already
    /// written to.
    fn admit(&self, cause: GenerationCause, intent: ActivationIntent) -> Admission<'_> {
        let mut state = self.inner.lock().expect("activation queue mutex");
        if !state.running {
            state.running = true;
            return Admission::Drive(
                QueueLease {
                    queue: self,
                    released: false,
                },
                cause,
                intent,
            );
        }
        let (tx, rx) = oneshot::channel();
        match state.pending.as_mut() {
            Some(pending) => {
                if intent.supersedes(&pending.intent) {
                    pending.cause = cause;
                    pending.intent = intent;
                }
                pending.waiters.push(tx);
            }
            None => {
                state.pending = Some(Pending {
                    cause,
                    intent,
                    waiters: vec![tx],
                });
            }
        }
        Admission::Wait(rx)
    }
}

// ---------------------------------------------------------------------------
// Requesting an activation
// ---------------------------------------------------------------------------

/// Make `intent` true as a new generation, waiting for it (or for the
/// generation that supersedes it) to go live.
///
/// `maintenance` applies to every activation this call ends up driving,
/// including the ones it runs for waiters that coalesced behind it: the
/// driver is the task they run on, so its caller's answer is the one that
/// holds.
pub async fn request(
    ctx: &dyn Context,
    shared: &Arc<super::DevShared>,
    cause: GenerationCause,
    intent: ActivationIntent,
    maintenance: Maintenance,
) -> Result<ActivationOutcome, ActivationError> {
    match shared.activation.admit(cause, intent) {
        // A driver that goes away fails the waiters still queued
        // ([`QueueLease::drop`]). The ones whose activation it was running at
        // that moment had left the queue with it, so their senders are simply
        // dropped; this gives those the same answer.
        Admission::Wait(rx) => rx
            .await
            .unwrap_or_else(|_| Err(ActivationError::Runtime(ABANDONED.to_string()))),
        Admission::Drive(mut lease, cause, intent) => {
            let mine = activate(ctx, shared, cause, intent, maintenance).await;
            // Drain: whoever queued up while this ran gets their outcome from
            // here, because they have no task of their own to run it on.
            while let Some(pending) = lease.next() {
                let outcome =
                    activate(ctx, shared, pending.cause, pending.intent, maintenance).await;
                for waiter in pending.waiters {
                    // A caller that went away is not an error; the activation
                    // it asked for still happened.
                    let _ = waiter.send(outcome.clone());
                }
            }
            mine
        }
    }
}

/// Resolve `intent`, stage it as a new generation, and activate it.
///
/// Everything the manifest is made of is read *here* — the journal, the
/// generation it names, the workspace — so a request that waited in the queue
/// is composed against the state it will actually be applied to rather than
/// the state its caller saw.
///
/// The queue runs one activation at a time, so whatever the journal still
/// names when this one begins is over: [`settle`] undoes it first, and while
/// that cannot be done this one is refused, with nothing staged.
async fn activate(
    ctx: &dyn Context,
    shared: &Arc<super::DevShared>,
    cause: GenerationCause,
    intent: ActivationIntent,
    maintenance: Maintenance,
) -> Result<ActivationOutcome, ActivationError> {
    // Held from the settling until the generation is staged, for every
    // intent. The workspace's intents read the workspace under it and need
    // it held until the row exists: see `workspace_site`. A seed carries its
    // manifest whole and reads nothing under it.
    let composing = shared.workspace_manifest.lock().await;
    let state = repo::runtime_state::read(ctx)
        .await
        .map_err(storage_error)?;
    let previous = load_previous(ctx, &state).await?;
    let state = settle(ctx, &composing, &state, previous.as_ref()).await?;
    // The id is minted here, not by the repo, because the manifest has to
    // carry it before it is hashed (design §11.3) — and the parent is
    // whatever is active *now*, which for a coalesced request is not what was
    // active when the caller made it.
    let id = repo::new_id();
    #[cfg(feature = "block-dev")]
    let Composed {
        mut manifest,
        rows,
        cause,
        brought_by,
        from,
        holds,
    } = compose(
        ctx,
        &composing,
        &id,
        cause,
        intent,
        &state,
        previous.as_ref(),
    )
    .await?;
    #[cfg(not(feature = "block-dev"))]
    let (ActivationIntent::Seed { mut manifest, rows }, brought_by, holds) = (intent, None, false);
    manifest.identify(id.clone(), state.active_generation_id.clone());

    let row = repo::stage_activation(
        ctx,
        &NewGeneration {
            id,
            parent_id: manifest.parent_id.clone(),
            cause,
            brought_by,
            site_manifest_json: generation::canonical_text(&manifest.site)
                .map_err(storage_error)?,
            block_manifest_json: generation::canonical_text(&manifest.blocks)
                .map_err(storage_error)?,
            manifest_sha256: generation::manifest_sha256(&manifest).map_err(storage_error)?,
        },
        &state,
        rows,
    )
    .await
    .map_err(storage_error)?;
    // An edit that is saved from here on is made to the site it finds. Where
    // that is about to be replaced, it waits and finds the new one.
    let held = holds.then_some(composing);

    // The files validation does not read. The active generation was
    // validated when it activated, and an edit publishes none of the files
    // the two have in common, so whatever has become of their content since
    // does not go online with it. Only the everyday edits take that shortcut.
    // A rollback and a seed (like boot convergence, see `converge_on_boot`)
    // are rare and put a whole site in place, so they read all of it, the
    // files the active site shares included. In the browser a blob the
    // storage read cache holds is answered from the worker's memory, not from
    // OPFS; under the single-writer premise (see `impresspress-browser`'s
    // `storage_cache`) that is the same answer OPFS would give.
    let live_site = match cause {
        GenerationCause::SiteWrite
        | GenerationCause::SiteDelete
        | GenerationCause::BlockCompile
        | GenerationCause::BlockRemove => previous.as_ref().map(|(_, active)| &active.site),
        GenerationCause::Rollback | GenerationCause::Seed => None,
    };
    activate_staged(
        ctx,
        shared,
        Staged {
            row: &row,
            manifest: &manifest,
            previous: previous.as_ref(),
            state: &state,
            #[cfg(feature = "block-dev")]
            from: from.as_ref(),
        },
        held,
        live_site,
        maintenance,
    )
    .await
}

/// A generation row that has been staged, with what it would succeed.
///
/// They always travel together: a [`Run`] validates and publishes
/// `manifest`, records the outcome on `row` and in the journal, and puts
/// `previous` back if it does not commit. [`activate`] builds them after
/// staging, [`converge_on_boot`] and [`settle`] from the journal.
#[derive(Clone, Copy)]
struct Staged<'a> {
    row: &'a GenerationRow,
    manifest: &'a GenerationManifest,
    /// The active generation this one succeeds, `None` for the first ever.
    previous: Option<&'a (GenerationRow, GenerationManifest)>,
    /// The journal as it was before this activation wrote to it.
    state: &'a RuntimeState,
    /// Where the other site is online that it brings, if it comes from there.
    #[cfg(feature = "block-dev")]
    from: Option<&'a Publication>,
}

impl Staged<'_> {
    /// Whether an earlier run got as far as the journal and did not finish.
    /// What it was publishing may be in the folder, and a rollback's site in
    /// the workspace, however little of it this run gets to.
    ///
    /// So it is when a start finishes the generation the journal names, and
    /// when that one is undone ([`settle`]). A new activation begins with the
    /// journal at rest.
    fn resumes(&self) -> bool {
        self.state.desired_generation_id.is_some()
    }

    /// Whether another site is here from its commit on ([`repo::project`]).
    /// So it is, too, where nothing says which site was here before.
    #[cfg(feature = "block-dev")]
    fn begins(&self) -> bool {
        self.previous
            .is_none_or(|(before, _)| before.brought_by != self.row.brought_by)
    }
}

/// Drive an already-staged generation to live, or put back what the attempt
/// changed.
///
/// Split from [`activate`] because boot recovery converges on a row that
/// already exists: re-staging it would mint a second id for one desired state
/// and break the append-only history's parent chain.
///
/// `held` is the workspace's lock where the caller has not let go of it since
/// it composed the manifest. `live_site` is a site manifest whose files
/// validation does not read again (see [`lost_content`]).
async fn activate_staged<'a>(
    ctx: &'a dyn Context,
    shared: &'a Arc<super::DevShared>,
    staged: Staged<'a>,
    held: Option<WorkspaceGuard<'a>>,
    live_site: Option<&SiteManifest>,
    maintenance: Maintenance,
) -> Result<ActivationOutcome, ActivationError> {
    let Staged { row, manifest, .. } = staged;
    let mut progress = Progress::start();
    // `published` is read only by the workspace's announcement below.
    #[cfg_attr(
        not(feature = "block-dev"),
        expect(
            unused_variables,
            reason = "only the block-dev announcement reads which paths the publish touched"
        )
    )]
    let (activated_at, published) = {
        // In a block of its own, because a rollback's run holds the
        // workspace's lock, and maintenance below takes it.
        let mut run = Run::new(ctx, shared, staged, held);
        match run.go_live(live_site, &mut progress).await {
            Ok(committed) => committed,
            Err(error) => return Err(run.abandon(error).await),
        }
    };
    // Committed: the generation's ledger row and journal are written and say
    // it is live, so every open page may now be told (design §2.6); the
    // reply follows the announcement. Maintenance is scheduled after the
    // announcement and, for a request, runs after the reply, so the page has
    // nothing of it to wait for. The paths are spelled as the workspace
    // spells them (`site/…`), the one form every `/b/dev` surface uses for a
    // site file.
    //
    // Workspace only: the `/b/dev` page is the announcement's one listener,
    // so a build without it has no announcement to make and no host call to
    // make it with.
    #[cfg(feature = "block-dev")]
    shared
        .workspace
        .control
        .announce_active(&GenerationAnnouncement {
            id: row.id.clone(),
            cause: row.cause,
            changed_paths: published
                .iter()
                .map(|path| format!("{}{path}", workspace::SITE_PREFIX))
                .collect(),
        });
    schedule_maintenance(ctx, shared, maintenance).await;
    progress.record(ActivationPhase::Active, format!("generation {}", row.id));

    // Re-read rather than patch the local row: the summary the caller is
    // handed must be what the ledger holds, not what this function believes
    // it wrote. The one exception is a ledger that does not answer. The
    // generation is live all the same, so the caller is told that, from the
    // row and what the commit wrote to it.
    let activated = repo::generations::get(ctx, &row.id)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(
                generation_id = %row.id,
                error = %e.message,
                "dev sandbox: a generation that has just gone live could not be read back",
            );
            GenerationRow {
                status: GenerationStatus::Active,
                activated_at: Some(activated_at),
                ..row.clone()
            }
        });
    Ok(ActivationOutcome {
        generation: generation::summarize(&activated, Some(manifest)),
        progress: progress.steps,
    })
}

/// One attempt at bringing a staged generation live, and what it has changed
/// so far, which is what [`Self::abandon`] puts back.
struct Run<'a> {
    ctx: &'a dyn Context,
    shared: &'a super::DevShared,
    staged: Staged<'a>,
    /// The runtime was rebuilt; the control retains the one it replaced.
    rebuilt: bool,
    /// What else has changed.
    changed: Changed,
    /// The workspace's lock, once a rollback has reached the workspace, and
    /// from the start for a replacement: held until the run is committed or
    /// undone.
    held: Option<WorkspaceGuard<'a>>,
}

/// What a [`Run`] has changed that [`undo`] puts back.
#[derive(Default)]
struct Changed {
    /// The published folder may hold some of this generation's files.
    site: bool,
    /// The workspace as it was before a rollback replaced its site.
    #[cfg(feature = "block-dev")]
    workspace: Option<workspace::Workspace>,
}

impl<'a> Run<'a> {
    fn new(
        ctx: &'a dyn Context,
        shared: &'a super::DevShared,
        staged: Staged<'a>,
        held: Option<WorkspaceGuard<'a>>,
    ) -> Self {
        Self {
            ctx,
            shared,
            staged,
            rebuilt: false,
            changed: Changed::default(),
            held,
        }
    }

    /// Take every step up to and including the commit, in the order the
    /// module doc gives. Returns when the generation went live and the site
    /// paths the publish wrote or removed.
    ///
    /// On an `Err` the caller owes [`Self::abandon`], whichever step it came
    /// from. That is what makes a `?` anywhere in here safe.
    async fn go_live(
        &mut self,
        live_site: Option<&SiteManifest>,
        progress: &mut Progress,
    ) -> Result<(String, Vec<String>), ActivationError> {
        let Staged {
            row,
            manifest,
            previous,
            state,
            ..
        } = self.staged;
        let previous_manifest = previous.map(|(_, manifest)| manifest);

        // --- Validate -----------------------------------------------------
        // Every file the manifest names except those of `live_site`, and
        // every artifact. The journal of a generation that has just been
        // staged says so already (`repo::stage_activation`); that of one an
        // earlier run staged says how far that run had got.
        if self.staged.resumes() {
            self.journal(ActivationPhase::Validating).await?;
        }
        self.set_status(GenerationStatus::Validating).await?;
        let lost = lost_content(self.ctx, manifest, live_site).await?;
        if !lost.is_empty() {
            return Err(ActivationError::Validation(lost));
        }
        progress.record(
            ActivationPhase::Validating,
            format!(
                "{} site files, {} blocks",
                manifest.site.files.len(),
                manifest.blocks.len()
            ),
        );

        // --- Rebuild the runtime, if the block set changed -----------------
        // `Activating` covers both remaining phases (design §7.2): from here
        // on the runtime swap and the site publish are what a reader of the
        // ledger is watching, and the journal's phase says which of the two
        // is running.
        self.set_status(GenerationStatus::Activating).await?;
        if generation::block_set_changed(previous_manifest, manifest) {
            self.journal(ActivationPhase::BuildingRuntime).await?;
            self.shared
                .control
                .rebuild(&manifest.blocks)
                .await
                .map_err(ActivationError::Runtime)?;
            self.rebuilt = true;
            progress.record(
                ActivationPhase::BuildingRuntime,
                format!("{} blocks", manifest.blocks.len()),
            );
        }

        // --- Journal, then publish the site --------------------------------
        // The site's files are durable one by one as they are written, so
        // what says which generation they belong to has to be durable first.
        self.journal(ActivationPhase::Publishing).await?;
        self.shared.control.persist().await.map_err(|e| {
            ActivationError::Storage(format!("saving the activation journal failed: {e}"))
        })?;
        self.changed.site = true;
        let diff = generation::diff(previous_manifest, manifest);
        let mut written = diff.added_paths.len() + diff.changed_paths.len();
        // A file that was saved is what its author gave it afterwards, also
        // where the site had it already: its published copy is looked at.
        #[cfg(feature = "block-dev")]
        let saved = self.shared.workspace.saved().clone();
        #[cfg(not(feature = "block-dev"))]
        let saved = BTreeSet::<String>::new();
        let in_folder = match previous_manifest {
            Some(GenerationManifest { site, .. }) => {
                let right = as_published(self.ctx, site, &manifest.site, |file| {
                    saved.contains(&file.path)
                })
                .await;
                written += site.files.len() - right.files.len();
                Some(right)
            }
            None => None,
        };
        let published = publish_site(self.ctx, in_folder.as_ref(), &manifest.site)
            .await
            .map_err(|e| failed_at("publishing the site", e))?;
        progress.record(
            ActivationPhase::Publishing,
            format!("{written} written, {} removed", diff.removed_paths.len()),
        );

        // --- Adopt a rollback's site into the workspace --------------------
        // Asked of the row and not of the intent, which boot does not have.
        #[cfg(feature = "block-dev")]
        if row.cause == GenerationCause::Rollback {
            self.adopt_site()
                .await
                .map_err(|e| failed_at("updating the workspace", e))?;
        }

        // --- Commit --------------------------------------------------------
        let now = repo::now();
        // What was recorded about a seed that was not live is over then.
        let mut also = Vec::new();
        if row.cause == GenerationCause::Seed {
            also.push(seed::clear_failure_op());
        }
        // In the same batch, so that no site is ever online here with the
        // address of another.
        #[cfg(feature = "block-dev")]
        if self.staged.begins() {
            also.push(repo::project::begin_op(row, self.staged.from));
        }
        repo::commit_activation(
            self.ctx,
            &row.id,
            previous.map(|(row, _)| row.id.as_str()),
            state,
            &now,
            also,
        )
        .await
        .map_err(storage_error)?;
        #[cfg(feature = "block-dev")]
        self.shared
            .workspace
            .saved()
            .retain(|path| !saved.contains(path));
        Ok((now, published))
    }

    /// The one way out of a run that has not committed: put back what it
    /// changed, and record that the generation is not live and why.
    ///
    /// Returns `error`, the first failure, for the caller. What could not be
    /// put back is logged and added to its text, so the caller and the
    /// generation's `failure_message` both name it; [`undo`] says what of the
    /// site and the workspace is then still owed.
    ///
    /// The runtime goes back first (design §7.3: a failure after the swap
    /// restores the previous `Rc`), through
    /// [`super::control::RuntimeControl::restore_previous`] and not a second
    /// `rebuild(previous_blocks)`: §7.3 says the *retained* runtime goes
    /// back, and a rebuild is a different runtime that happens to carry the
    /// same block set. It also re-seals and re-runs every built-in block's
    /// `Init` on a path that is already failing, and can fail again on its
    /// own account. A runtime that cannot go back is not owed: there is none
    /// retained to try again with, and the next start builds one from the
    /// generation that is live.
    async fn abandon(self, mut error: ActivationError) -> ActivationError {
        let Self {
            ctx,
            shared,
            staged,
            rebuilt,
            changed,
            held,
        } = self;
        let Staged { row, state, .. } = staged;

        if rebuilt {
            if let Err(e) = shared.control.restore_previous().await {
                tracing::error!(
                    generation_id = %row.id,
                    error = %e,
                    "dev sandbox: after a failed activation, restoring the previous runtime \
                     also failed",
                );
                error.add(format!("restoring the previous runtime also failed: {e}"));
            }
        }

        // Kept until the outcome is in the journal, so that an edit which
        // waits for it finds the workspace put back, or reads that it is not
        // (`lock_for_site_edit`).
        let held = match held {
            Some(held) => held,
            None => shared.workspace_manifest.lock().await,
        };
        let undone = undo(ctx, &held, staged, changed).await;
        if let Ok(Some(note)) | Err(note) = &undone {
            error.add(note.clone());
        }
        let reason = error.to_string();
        if let Err(e) =
            repo::abandon_activation(ctx, &row.id, &reason, undone.is_err(), state).await
        {
            tracing::error!(
                generation_id = %row.id,
                error = %e.message,
                "dev sandbox: could not record that an activation failed; the next activation \
                 or start settles it",
            );
        }
        error
    }

    /// Journal the phase this run is entering, leaving the active generation
    /// untouched.
    async fn journal(&self, phase: ActivationPhase) -> Result<(), ActivationError> {
        let Staged { row, state, .. } = self.staged;
        repo::runtime_state::write(
            self.ctx,
            &RuntimeState {
                active_generation_id: state.active_generation_id.clone(),
                desired_generation_id: Some(row.id.clone()),
                activation_phase: phase,
                generation: state.generation,
            },
        )
        .await
        .map_err(storage_error)
    }

    /// Record how far the generation has got on its own row.
    async fn set_status(&self, status: GenerationStatus) -> Result<(), ActivationError> {
        repo::generations::set_status(self.ctx, &self.staged.row.id, status, None, None)
            .await
            .map_err(storage_error)
    }

    /// Replace the workspace's `site/` half with this rollback's site.
    ///
    /// Part of the activation, and before the commit, because the workspace —
    /// not the ledger — is what the next site write composes its manifest
    /// from. A rollback that went live and left the workspace holding the
    /// site it replaced would be undone by the very next keystroke.
    ///
    /// The lock is taken here, unless a replacement has it already, and held
    /// until the run ends. Every file mutation is a read-modify-write of the
    /// whole manifest under the same lock, so none of them can build on the
    /// adopted site before the rollback is live, or be lost when the manifest
    /// kept here goes back. It cannot deadlock with the queue this runs under:
    /// `workspace_site` carries the argument.
    #[cfg(feature = "block-dev")]
    async fn adopt_site(&mut self) -> Result<(), WaferError> {
        if self.held.is_none() {
            self.held = Some(self.shared.workspace_manifest.lock().await);
        }
        let before = workspace_before(self.ctx, self.staged).await?;
        let mut adopted = before.clone();
        replace_site(&mut adopted, &self.staged.manifest.site);
        // Before the save: one that fails may have written the manifest.
        self.changed.workspace = Some(before);
        workspace::save(self.ctx, &adopted).await
    }
}

// ---------------------------------------------------------------------------
// The way back
// ---------------------------------------------------------------------------

/// Give the site and the workspace back what an attempt at `staged` changed:
/// `changed` for a run that has just failed ([`Run::abandon`]), whatever an
/// earlier one may have got to for a generation the journal still names
/// ([`settle`], and [`Staged::resumes`]).
///
/// Both are tried, whatever becomes of the other. An `Err` names what could
/// not be put back and why. It is owed then, and the caller records that
/// ([`repo::abandon_activation`]) before it lets go of the workspace's lock,
/// which `_held` is. After an `Ok` nothing is owed; it names what can never
/// be put back, if there is any ([`left_as_they_are`]).
async fn undo(
    ctx: &dyn Context,
    _held: &WorkspaceGuard<'_>,
    staged: Staged<'_>,
    changed: Changed,
) -> Result<Option<String>, String> {
    let mut owed = Vec::new();
    let mut failed = |what: &str, e: WaferError| {
        tracing::error!(
            generation_id = %staged.row.id,
            error = %e.message,
            "dev sandbox: after a failed activation, restoring {what} failed",
        );
        owed.push(format!("restoring {what} failed: {}", e.message));
    };
    let lost = match restore_site(ctx, staged, changed.site).await {
        Ok(lost) => lost,
        Err(e) => {
            failed("the previous site", e);
            None
        }
    };
    #[cfg(feature = "block-dev")]
    if let Err(e) = restore_workspace(ctx, staged, changed.workspace).await {
        failed("the workspace", e);
    }
    if owed.is_empty() {
        return Ok(lost);
    }
    owed.push("the next publish or start tries again".to_string());
    Err(owed.join("; "))
}

/// Give the published folder the files it had before `staged`, if a run may
/// have changed them: the one that has just failed (`publishing`), or an
/// earlier one. Names the ones that can never be put back, if there are any.
async fn restore_site(
    ctx: &dyn Context,
    staged: Staged<'_>,
    publishing: bool,
) -> Result<Option<String>, WaferError> {
    if !publishing && !staged.resumes() {
        return Ok(None);
    }
    let nothing = SiteManifest::default();
    let serving = match staged.previous {
        Some((_, live)) => &live.site,
        // Nothing was live when it was staged, so what it published goes.
        None if staged.row.parent_id.is_none() => &nothing,
        // Something was, and it cannot be read any more (`active_or_clear`).
        // Nothing says what the folder held then, so it stays as it is.
        None => return Ok(None),
    };
    republish_site(ctx, Some(&staged.manifest.site), serving)
        .await
        .map(left_as_they_are)
}

/// How the generation that failed names the files of the live site that can
/// never be put back: `paths`, as [`republish_site`] returns them. `None` when
/// there are none.
fn left_as_they_are(paths: Vec<String>) -> Option<String> {
    let paths: Vec<String> = paths
        .into_iter()
        .map(|path| format!("{}{path}", workspace::SITE_PREFIX))
        .collect();
    (!paths.is_empty()).then(|| {
        format!(
            "these files of the previous site stay as they are, because their content is \
             damaged or no longer stored: {}",
            paths.join(", ")
        )
    })
}

/// Undo a rollback's [`Run::adopt_site`]: `before` is the workspace it kept,
/// `None` when the run did not get that far.
#[cfg(feature = "block-dev")]
async fn restore_workspace(
    ctx: &dyn Context,
    staged: Staged<'_>,
    before: Option<workspace::Workspace>,
) -> Result<(), WaferError> {
    if staged.row.cause != GenerationCause::Rollback {
        return Ok(());
    }
    let before = match before {
        Some(before) => before,
        // An earlier run may have got there.
        None if staged.resumes() => workspace_before(ctx, staged).await?,
        None => return Ok(()),
    };
    workspace::save(ctx, &before).await
}

/// The workspace as it was before a rollback put its site there.
///
/// That is the workspace as it is now, unless an earlier run of the same
/// rollback got that far ([`Staged::resumes`]). What it held before ended
/// with that run, so the site that is live takes its place: the two are the
/// same whenever every edit has been published.
#[cfg(feature = "block-dev")]
async fn workspace_before(
    ctx: &dyn Context,
    staged: Staged<'_>,
) -> Result<workspace::Workspace, WaferError> {
    let mut before = workspace::load(ctx).await?;
    if let Some((_, live)) = staged.previous.filter(|_| staged.resumes()) {
        let mut adopted = before.clone();
        replace_site(&mut adopted, &staged.manifest.site);
        if adopted == before {
            replace_site(&mut before, &live.site);
        }
    }
    Ok(before)
}

/// Bring the journal to rest before anything new changes: undo the generation
/// it still names, if it names one, and return the journal as it is then.
///
/// That generation failed and could not be undone, or its activation ended
/// before it could say so. Either way the activation is over, and the caller
/// has to know that: [`activate`] does because the queue runs one at a time,
/// [`lock_for_site_edit`] from the journal's phase, and a start because
/// nothing else is running yet. `held` is the workspace's lock, and `previous`
/// the active generation of `state`.
///
/// An `Err` says what is still owed, or what stopped this from finding out.
/// The journal goes on naming the generation then, and the caller changes
/// nothing.
async fn settle(
    ctx: &dyn Context,
    held: &WorkspaceGuard<'_>,
    state: &RuntimeState,
    previous: Option<&(GenerationRow, GenerationManifest)>,
) -> Result<RuntimeState, ActivationError> {
    let Some(id) = state.desired_generation_id.as_deref() else {
        return Ok(state.clone());
    };
    match load_journalled(ctx, id).await.map_err(storage_error)? {
        Journalled::Loaded(loaded) => {
            let (row, manifest) = &*loaded;
            let staged = Staged {
                row,
                manifest,
                previous,
                state,
                // It does not go live.
                #[cfg(feature = "block-dev")]
                from: None,
            };
            let undone = undo(ctx, held, staged, Changed::default()).await;
            let reason = match (&row.failure_message, &undone) {
                // It says why it failed already, and that something is owed.
                (Some(said), Ok(None) | Err(_)) => said.clone(),
                (Some(said), Ok(Some(lost))) => format!("{said}; {lost}"),
                (None, Ok(None)) => ABANDONED.to_string(),
                (None, Ok(Some(note)) | Err(note)) => format!("{ABANDONED}; {note}"),
            };
            let recorded = repo::abandon_activation(ctx, id, &reason, undone.is_err(), state).await;
            undone.map_err(|owed| {
                ActivationError::Storage(format!(
                    "generation {id} did not go live and is not undone yet: {owed}"
                ))
            })?;
            recorded.map_err(storage_error)?;
        }
        // The row is gone, or a column does not parse. The journal is
        // persistent, so left as it is this entry would refuse every
        // activation from here on over a row nothing can use. So the live
        // site is published whole, and the refusal kept on the row when there
        // is one. (A read that merely failed is not this: it returned above.)
        Journalled::Dangling(reason) => {
            tracing::error!(
                generation_id = %id,
                error = %reason,
                "dev sandbox: the activation journal names a generation that cannot be loaded; \
                 restoring the active generation",
            );
            let restored = restore_active_site(ctx, previous).await;
            let reason = match &restored {
                Ok(Some(lost)) => format!("{UNREADABLE_AT_BOOT}; {lost}"),
                Ok(None) | Err(_) => UNREADABLE_AT_BOOT.to_string(),
            };
            abandon_dangling(ctx, id, &reason).await;
            restored.map_err(storage_error)?;
            repo::runtime_state::write(ctx, &state.at_rest())
                .await
                .map_err(storage_error)?;
        }
    }
    Ok(state.at_rest())
}

/// Take the workspace's lock to change its `site/` half, with nothing of a
/// failed rollback left in it.
///
/// An edit is saved before its activation runs, and what goes live with it is
/// the site it was made to. So a rollback that failed, and whose site is
/// still in the workspace, comes out before the edit goes in ([`settle`]):
/// afterwards nothing could tell the two apart. While it cannot come out the
/// edit is refused, with nothing saved.
///
/// Only phase `Failed` says that the activation is over: it is written under
/// this lock, and after everything else a run does (`Run::abandon`). In any
/// other phase the one the journal names may be running, and is left to the
/// queue ([`activate`]).
#[cfg(feature = "block-dev")]
pub(super) async fn lock_for_site_edit<'a>(
    ctx: &dyn Context,
    shared: &'a super::DevShared,
) -> Result<WorkspaceGuard<'a>, ActivationError> {
    let held = shared.workspace_manifest.lock().await;
    let state = repo::runtime_state::read(ctx)
        .await
        .map_err(storage_error)?;
    if state.activation_phase == ActivationPhase::Failed {
        let previous = load_previous(ctx, &state).await?;
        settle(ctx, &held, &state, previous.as_ref()).await?;
    }
    Ok(held)
}

/// Replace the `site/` half of `ws` with `site`, leaving `blocks/` alone.
///
/// The blob counters are untouched on purpose: every entry here names content
/// the store already holds (a generation cannot reference a blob that was
/// never written), so nothing has been stored and nothing has been reclaimed.
/// Charging for it would make a rollback look like a fresh upload of the whole
/// site and eat the workspace's quota for content it already paid for.
#[cfg(feature = "block-dev")]
fn replace_site(ws: &mut workspace::Workspace, site: &SiteManifest) {
    let stale: Vec<String> = ws
        .files
        .keys()
        .filter(|path| path.starts_with(workspace::SITE_PREFIX))
        .cloned()
        .collect();
    for path in stale {
        ws.remove(&path);
    }
    for entry in &site.files {
        // Through `Workspace::insert` — the only writer of `files` — so the
        // map key and `FileEntry::path` cannot drift apart.
        ws.insert(
            &format!("{}{}", workspace::SITE_PREFIX, entry.path),
            entry.sha256.clone(),
            entry.size,
        );
    }
}

/// Retire the generations that have fallen out of the retention window, and
/// reclaim what that made unreachable.
///
/// Scheduled after the commit ([`schedule_maintenance`]) — for a request,
/// after its reply; at boot, before convergence returns — and reports
/// nothing back. That is the point: by then the generation is live and
/// journalled, and a failure here must not tell the caller its write did not
/// land when it did. What a failure costs is storage the *next* activation
/// collects instead — so it is logged at `error!` rather than swallowed, and
/// nothing depends on it having run.
///
/// Pruning first, collection second, and never the other way round: the
/// collector's reachability is read off the rows retention keeps, so a
/// collection that ran before the prune would still be protecting the
/// generations the prune is about to delete and would reclaim nothing.
///
/// Also the whole of what a `blocks/` delete schedules after its reply
/// ([`super::files`]'s `collect_if_unpublished`), which publishes nothing and
/// so never reaches this function through an activation. It is the same pair
/// of steps in the same order for the same reason — a collection there that
/// skipped the prune would be reading reachability off a window a *failed*
/// prune had left too wide, which is the one case this ordering exists for —
/// so it is one function, called from both, rather than a second collection
/// site that has to remember the rule.
pub(super) async fn maintain(ctx: &dyn Context, shared: &super::DevShared) {
    // One pass at a time: see `DevShared::maintenance`.
    let _serialized = shared.maintenance.lock().await;
    let pruned = {
        // A version is held against this under the same lock
        // (`retention::Reading::hold`).
        let _serialized = shared.workspace_manifest.lock().await;
        retention::prune(ctx, &shared.reading).await
    };
    let pruned = match pruned {
        Ok(pruned) => pruned,
        Err(e) => {
            tracing::error!(
                error = %e.message,
                "dev sandbox: pruning the generation ledger failed; the window will be \
                 re-applied on the next activation",
            );
            return;
        }
    };

    match gc::collect(ctx, shared).await {
        Ok(report) => tracing::debug!(
            pruned = pruned.len(),
            blobs_deleted = report.blobs_deleted,
            artifacts_deleted = report.artifacts_deleted,
            bytes_freed = report.bytes_freed,
            "dev sandbox: retention and collection ran",
        ),
        Err(e) => tracing::error!(
            error = %e.message,
            pruned = pruned.len(),
            "dev sandbox: collecting unreachable content failed; it will be collected on the \
             next activation",
        ),
    }
}

/// The generation the journal says is live, with its manifest.
async fn load_previous(
    ctx: &dyn Context,
    state: &RuntimeState,
) -> Result<Option<(GenerationRow, GenerationManifest)>, ActivationError> {
    generation::active_from(ctx, state)
        .await
        .map_err(storage_error)
}

/// What the manifest names and cannot be used, one sentence for each — empty
/// when everything is there.
///
/// A **file** of the site is read, and checked against its hash
/// ([`blobs::get`]), before any of the site is published: the publish that
/// follows would find out too, half-way through. Every path is named that has
/// content which is damaged or gone. A file `live_site` has as well is not
/// read: for an ordinary edit that is the active generation's site, so a save
/// reads the one file it adds. A rollback, a seed and boot convergence pass
/// `None` and read every file.
///
/// An **artifact** is answered by the builds ledger
/// ([`repo::builds::artifact_index`]) with no storage call at all. Every
/// stored artifact a manifest can name has a row — staging inserts the row
/// before it stores the bytes, a seed brings one for each of its artifacts
/// with its generation, and the collector deletes the rows with the bytes —
/// so the index is the store's table of contents. The content is checked by
/// the rebuild, which reads every artifact it loads
/// ([`super::artifacts::get_direct`]) and fails before anything is swapped. A
/// manifest that keeps the block set — a site write — loads none, and commits
/// naming what the generation before it already did.
///
/// The `Err` is a storage failure — the store could not answer — which is a
/// different thing from the store answering that content is gone.
async fn lost_content(
    ctx: &dyn Context,
    manifest: &GenerationManifest,
    live_site: Option<&SiteManifest>,
) -> Result<Vec<String>, ActivationError> {
    let live: BTreeSet<&str> = live_site
        .map(|site| {
            site.files
                .iter()
                .map(|entry| entry.sha256.as_str())
                .collect()
        })
        .unwrap_or_default();
    let mut lost = Vec::new();
    for sha in generation::site_blob_shas(manifest) {
        if live.contains(sha) {
            continue;
        }
        let Err(e) = blobs::get(ctx, sha).await else {
            continue;
        };
        for entry in manifest.site.files.iter().filter(|f| f.sha256 == sha) {
            let path = format!("{}{}", workspace::SITE_PREFIX, entry.path);
            match stored_content::lost(&path, &e) {
                Some(reason) => lost.push(reason),
                None => return Err(storage_error(e)),
            }
        }
    }
    if !manifest.blocks.is_empty() {
        let stored = repo::builds::artifact_index(ctx)
            .await
            .map_err(storage_error)?;
        for spec in &manifest.blocks {
            if !stored.contains_key(&spec.artifact_sha256) {
                lost.push(format!(
                    "no artifact is stored for block {} ({})",
                    spec.name, spec.artifact_sha256
                ));
            }
        }
    }
    Ok(lost)
}

// ---------------------------------------------------------------------------
// Boot convergence
// ---------------------------------------------------------------------------

/// Converge on whatever the journal says was in flight, and report the block
/// set the host should build its runtime from.
///
/// A non-empty `desired_generation_id` on start is a recovery journal, not a
/// leftover (design §7.3): the process died somewhere between "I decided to
/// activate this" and "it is live". Converging re-runs the same steps on the
/// same staged row, for a rollback the workspace's site included. If that
/// fails, the run puts back what was live before it like any other
/// (`Run::abandon`), what the earlier process had already published among it,
/// and the reason is logged and kept on the generation. One that has failed
/// already (phase `Failed`) is undone instead, and so is one that cannot even
/// be loaded, as far as that is possible (`settle`). What is owed after that
/// stays in the journal for the next publish or start, and the sandbox boots
/// with the generation that is live.
///
/// The return value is what the caller cannot get anywhere else: the block set
/// the active generation declares. The runtime is the host's to build (Task
/// 9), so this function decides *what* should be live and hands it over rather
/// than calling `rebuild` itself — at boot there is no previous runtime to
/// swap.
pub async fn converge_on_boot(
    ctx: &dyn Context,
    shared: &Arc<super::DevShared>,
) -> Result<Vec<DynamicBlockSpec>, String> {
    let state = repo::runtime_state::read(ctx)
        .await
        .map_err(|e| e.message)?;
    let (previous, state) = active_or_clear(ctx, &state).await?;
    retire_abandoned(ctx, &state, previous.as_ref()).await;
    if let Some(desired) = state.desired_generation_id.clone() {
        match load_journalled(ctx, &desired)
            .await
            .map_err(|e| e.message)?
        {
            Journalled::Loaded(loaded) if state.activation_phase != ActivationPhase::Failed => {
                let (row, manifest) = *loaded;
                // Every file of the site is read first, as for a rollback or
                // a seed (see `activate`): boot convergence is rare, and it
                // may have a whole site to put in place. Inline: boot has no
                // request to defer to (see `Maintenance`).
                let converged = activate_staged(
                    ctx,
                    shared,
                    Staged {
                        row: &row,
                        manifest: &manifest,
                        previous: previous.as_ref(),
                        state: &state,
                        // Nothing says it any more, so the next publish asks.
                        #[cfg(feature = "block-dev")]
                        from: None,
                    },
                    None,
                    None,
                    Maintenance::Inline,
                )
                .await;
                // Not a failed boot: what was live before is live again, and
                // the reason can be read on the generation too
                // (`GET /b/dev/api/generations/{id}`).
                if let Err(e) = converged {
                    tracing::error!(
                        generation_id = %row.id,
                        error = %e,
                        "dev sandbox: could not finish the activation the journal names",
                    );
                    if row.cause == GenerationCause::Seed {
                        seed::record_not_started(ctx, &e).await;
                    }
                }
            }
            // Not a failed boot either, whatever becomes of it: an instance
            // that refused to start over this would refuse every start.
            Journalled::Loaded(_) | Journalled::Dangling(_) => {
                let held = shared.workspace_manifest.lock().await;
                if let Err(e) = settle(ctx, &held, &state, previous.as_ref()).await {
                    tracing::error!(
                        generation_id = %desired,
                        error = %e,
                        "dev sandbox: could not undo the activation the journal names",
                    );
                }
            }
        }
    }

    // Re-read: converging may have activated the desired generation, so the
    // journal this started from is not necessarily the one that is live now.
    // The same `active_or_clear` guard applies — a convergence that failed
    // could have been the thing that left the pointer unreadable.
    let state = repo::runtime_state::read(ctx)
        .await
        .map_err(|e| e.message)?;
    let (active, _) = active_or_clear(ctx, &state).await?;
    Ok(active
        .map(|(_, manifest)| manifest.blocks)
        .unwrap_or_default())
}

/// The generations the journal names when a process starts. One that cannot be
/// loaded is none.
pub(super) struct AtBoot {
    /// The one that is live. The published folder holds its site, up to what
    /// an activation that was cut off has changed.
    pub live: Option<(GenerationRow, GenerationManifest)>,
    /// The one [`converge_on_boot`] brings live, unless it cannot.
    pub in_flight: Option<(GenerationRow, GenerationManifest)>,
}

/// What [`converge_on_boot`] will find, for [`super::lost_list`], which runs
/// before it.
pub(super) async fn at_boot(ctx: &dyn Context) -> Result<AtBoot, WaferError> {
    async fn load(
        ctx: &dyn Context,
        id: Option<String>,
    ) -> Result<Option<(GenerationRow, GenerationManifest)>, WaferError> {
        let Some(id) = id else { return Ok(None) };
        Ok(match load_journalled(ctx, &id).await? {
            Journalled::Loaded(loaded) => Some(*loaded),
            Journalled::Dangling(_) => None,
        })
    }
    let state = repo::runtime_state::read(ctx).await?;
    let in_flight = state
        .desired_generation_id
        .filter(|_| state.activation_phase != ActivationPhase::Failed);
    Ok(AtBoot {
        live: load(ctx, state.active_generation_id).await?,
        in_flight: load(ctx, in_flight).await?,
    })
}

/// The message an abandoned row is closed with.
const ABANDONED_AT_BOOT: &str =
    "abandoned at boot: the process ended before this activation finished";

/// Close out the in-flight work the previous process did not finish.
///
/// A generation is `staged`/`validating`/`activating` because an activation is
/// *running*, and a build is `staged` because a compile is. Nothing is running
/// on a process that has just started, so every such row has to be settled —
/// except the generation the journal names, which is the activation this boot
/// is about to converge on and the only one that can still finish.
///
/// "Settled" is not the same as "abandoned". A build row whose artifact is
/// named by the generation that is serving, or by the one being converged on,
/// belongs to a compile that *arrived*: it is accepted rather than closed (see
/// [`repo::builds::retire_in_flight`]), because that row is where the block's
/// `BlockInfo` lives and the duplicate-agent-tool check reads it back.
///
/// Left alone they are not merely untidy. Retention keeps an in-flight
/// generation whatever its age, and the collector keeps a staged build's
/// artifact, so each abandoned row pins content against the workspace's 64 MiB
/// quota (design §6.6) for the life of the instance — a crash loop would fill
/// it with generations nothing can ever activate. An unbounded in-flight set
/// also eventually outgrows the page `retention::retained` reads it through.
///
/// Best effort, like every other step of boot recovery: an instance that
/// cannot tidy its ledger must still come up and serve.
async fn retire_abandoned(
    ctx: &dyn Context,
    state: &RuntimeState,
    previous: Option<&(GenerationRow, GenerationManifest)>,
) {
    let in_flight = match repo::generations::list_in_flight(ctx).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(
                error = %e.message,
                "dev sandbox: could not read the in-flight generations at boot",
            );
            Vec::new()
        }
    };
    for row in in_flight {
        // The journalled one is not wreckage: `converge_on_boot` finishes or
        // undoes it a few lines below.
        if state.desired_generation_id.as_deref() == Some(row.id.as_str()) {
            continue;
        }
        if let Err(e) = repo::generations::set_status(
            ctx,
            &row.id,
            GenerationStatus::Failed,
            Some(ABANDONED_AT_BOOT),
            None,
        )
        .await
        {
            tracing::error!(
                generation_id = %row.id,
                error = %e.message,
                "dev sandbox: could not retire an abandoned generation at boot",
            );
        }
    }

    // Builds are settled the same way, against the manifests the journal
    // vouches for rather than against the journal itself — a build row names
    // an artifact, not a generation, so "is this compile still wanted?" is a
    // question only the manifests can answer.
    //
    // Both halves are needed. The active manifest covers a compile whose
    // activation committed before the process died (the row is one
    // `set_status` short of `valid`); the desired manifest covers one whose
    // activation is the very thing this boot is about to converge on, or to
    // undo (a build is accepted whether or not its activation landed). Closing
    // either would leave a block live with no accepted build row recording its
    // `BlockInfo`, and every later stage of *another* block refused for a
    // collision check that cannot be run.
    let mut vouched = BTreeSet::new();
    if let Some((_row, manifest)) = previous {
        vouched.extend(manifest.blocks.iter().map(|b| b.artifact_sha256.clone()));
    }
    if let Some(desired) = state.desired_generation_id.as_deref() {
        match load_journalled(ctx, desired).await {
            Ok(Journalled::Loaded(loaded)) => {
                let (_row, manifest) = &*loaded;
                vouched.extend(manifest.blocks.iter().map(|b| b.artifact_sha256.clone()));
            }
            // A dangling desired vouches for nothing; `settle` deals with the
            // row itself.
            Ok(Journalled::Dangling(_)) => {}
            // A read that failed says nothing about what the desired
            // generation names, so no build can be judged unvouched: retiring
            // them now could close the very compile this boot converges on.
            // They stay in flight for the next boot to settle.
            Err(e) => {
                tracing::error!(
                    generation_id = %desired,
                    error = %e.message,
                    "dev sandbox: could not read the journalled generation; leaving the builds \
                     in flight for the next boot",
                );
                return;
            }
        }
    }

    let diagnostics = serde_json::to_string(&[super::validation::Diagnostic::error(
        super::validation::BUILD_ABANDONED,
        ABANDONED_AT_BOOT,
    )])
    .unwrap_or_else(|_| "[]".to_string());
    match repo::builds::retire_in_flight(ctx, &vouched, &diagnostics).await {
        Ok(settled) => tracing::debug!(
            promoted = settled.promoted,
            retired = settled.retired,
            "dev sandbox: settled the builds left in flight",
        ),
        Err(e) => tracing::error!(
            error = %e.message,
            "dev sandbox: could not settle the builds left in flight at boot",
        ),
    }
}

/// The generation the journal says is live, or `None` after clearing a pointer
/// that cannot be loaded.
///
/// The symmetric half of what [`settle`] does for a dangling `desired`, and
/// for the same reason: the journal is persistent. A row that has been
/// deleted, or a `site_manifest_json` that does not parse, would otherwise
/// make [`converge_on_boot`] return `Err` on *every* boot from then on — the
/// instance would never serve again, and no `/b/dev` page would come up to fix
/// it, because the page is served by the runtime the failed boot never built.
///
/// So it is treated exactly like a dangling desired: log at `error!`, record
/// the failure on the row when there is one, clear the pointer, and boot with
/// no active generation. The site files already in `wafer-run/web/site` are
/// left alone — they are the last coherent publish, and nothing readable says
/// what should replace them. What the instance loses is the ledger's claim
/// that they belong to a generation, which is the claim that was corrupt.
///
/// **`desired` is kept.** Only the `active` half is cleared, because an
/// unreadable `active` says nothing about an interrupted activation that is
/// still perfectly loadable — and that activation is the best answer available
/// to "what should this instance serve?". [`converge_on_boot`] therefore still
/// converges on it, with `previous = None`, which republishes its site whole
/// and leaves the instance serving a generation the ledger can describe. A
/// `desired` that is *also* unloadable is abandoned by [`settle`].
///
/// A read of the row that merely failed is not a dangling pointer
/// ([`load_journalled`]): it is returned, and the pointer kept for the next
/// boot.
///
/// Returns the journal as it stands afterwards, so the caller reads the
/// cleared state rather than the one it passed in.
async fn active_or_clear(
    ctx: &dyn Context,
    state: &RuntimeState,
) -> Result<(Option<(GenerationRow, GenerationManifest)>, RuntimeState), String> {
    let Some(id) = state.active_generation_id.clone() else {
        return Ok((None, state.clone()));
    };
    match load_journalled(ctx, &id).await.map_err(|e| e.message)? {
        Journalled::Loaded(loaded) => Ok((Some(*loaded), state.clone())),
        Journalled::Dangling(reason) => {
            tracing::error!(
                generation_id = %id,
                error = %reason,
                "dev sandbox: the activation journal names an active generation that cannot be \
                 loaded; clearing it and booting with nothing dynamic",
            );
            abandon_dangling(ctx, &id, UNREADABLE_AT_BOOT).await;
            let cleared = RuntimeState {
                active_generation_id: None,
                ..state.clone()
            };
            repo::runtime_state::write(ctx, &cleared)
                .await
                .map_err(|e| e.message)?;
            Ok((None, cleared))
        }
    }
}

/// Republish the active generation's site when the journal names a generation
/// that cannot be loaded.
///
/// What the interrupted run was publishing is not known then, so this can only
/// write the active generation's own files back; anything that run added
/// beyond them stays until the next publish that knows about it. That is a
/// stale extra object, not a wrong `index.html`, because the entrypoint is
/// always rewritten last. (A generation that loads is put back by [`undo`],
/// which knows its files.)
///
/// Names the files that can never be put back, as [`restore_site`] does.
async fn restore_active_site(
    ctx: &dyn Context,
    previous: Option<&(GenerationRow, GenerationManifest)>,
) -> Result<Option<String>, WaferError> {
    let Some((_, manifest)) = previous else {
        return Ok(None);
    };
    republish_site(ctx, None, &manifest.site)
        .await
        .map(left_as_they_are)
}

/// A generation the journal names, as recovery reads it.
enum Journalled {
    /// The row and its manifest.
    Loaded(Box<(GenerationRow, GenerationManifest)>),
    /// The row is gone, or a manifest column does not parse — nothing a retry
    /// can change — with why.
    Dangling(String),
}

/// Load the generation `id` the journal names, telling a dangling pointer
/// ([`Journalled::Dangling`]) from a read that failed (`Err`).
///
/// The two must not be confused: a dangling pointer is cleared and its row
/// abandoned, which is right for a row nothing can ever use and destructive
/// for one a transient fault or a WRAP denial merely hid. So only a missing
/// row, or a row or manifest that does not decode, is dangling; every other
/// failure is returned for the caller to give up on, leaving the journal as
/// it was for the next attempt.
async fn load_journalled(ctx: &dyn Context, id: &str) -> Result<Journalled, WaferError> {
    let row = match repo::generations::lookup(ctx, id).await? {
        Some(Ok(row)) => row,
        Some(Err(e)) => return Ok(Journalled::Dangling(e.message)),
        None => {
            return Ok(Journalled::Dangling(format!(
                "generation {id} does not exist"
            )))
        }
    };
    Ok(match generation::from_row(&row) {
        Ok(manifest) => Journalled::Loaded(Box::new((row, manifest))),
        Err(e) => Journalled::Dangling(e.message),
    })
}

/// The message a generation the journal named is closed with when it could
/// not be loaded ([`Journalled::Dangling`] on a row that exists).
///
/// "Manifest" because that is the only part of a stored row that can fail to
/// read back: `status` and `cause` are held to their enums by the table's
/// `CHECK` constraints. Fixed, and worded for the agent that reads it as
/// `failure_message`: the parser's own account (which column, which byte) is
/// for the maintainer, and both callers log it at `error!` before they get
/// here.
const UNREADABLE_AT_BOOT: &str = "abandoned at boot: its stored manifest could not be read back";

/// Record on its row that a generation the journal pointed at could not be
/// loaded: `reason` is [`UNREADABLE_AT_BOOT`], and what follows from it.
///
/// Best effort by design: the row may not exist at all (that is one of the two
/// ways loading it fails), and one that cannot be marked must not stop the
/// instance from booting.
async fn abandon_dangling(ctx: &dyn Context, id: &str, reason: &str) {
    if repo::generations::get(ctx, id).await.is_err() {
        // Nothing to mark: the journal outlived the row.
        return;
    }
    if let Err(e) =
        repo::generations::set_status(ctx, id, GenerationStatus::Failed, Some(reason), None).await
    {
        tracing::error!(
            generation_id = %id,
            error = %e.message,
            "dev sandbox: could not mark a generation that cannot be loaded as failed",
        );
    }
}

// ---------------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------------

/// Accumulates one [`ProgressStep`] per phase, each timed from the end of the
/// previous one.
struct Progress {
    since: u64,
    steps: Vec<ProgressStep>,
}

impl Progress {
    fn start() -> Self {
        Self {
            since: now_millis(),
            steps: Vec::new(),
        }
    }

    fn record(&mut self, phase: ActivationPhase, detail: String) {
        let now = now_millis();
        self.steps.push(ProgressStep {
            phase,
            // Saturating because `now_millis` is wall-clock: a clock that
            // steps backwards mid-activation must report 0 ms, not a phase
            // that took eighteen quintillion of them.
            ms: now.saturating_sub(self.since),
            detail,
        });
        self.since = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "block-dev")]
    use crate::blocks::dev::workspace::{FileEntry, Workspace};

    /// The intent every build has, for the tests about the queue itself.
    fn seed() -> ActivationIntent {
        ActivationIntent::Seed {
            manifest: GenerationManifest::staged(SiteManifest::default(), Vec::new()),
            rows: Vec::new(),
        }
    }

    #[cfg(feature = "block-dev")]
    fn site_only() -> ActivationIntent {
        ActivationIntent::SiteOnly
    }

    #[cfg(feature = "block-dev")]
    fn entry(path: &str, sha: &str) -> FileEntry {
        FileEntry {
            path: path.to_string(),
            sha256: sha.to_string(),
            size: 4,
        }
    }

    /// Adopting a site manifest replaces the whole `site/` half and leaves
    /// `blocks/` alone — a rollback is a site+block republish, not a workspace
    /// wipe.
    #[cfg(feature = "block-dev")]
    #[test]
    fn adopting_a_site_replaces_only_the_site_half() {
        let mut ws = Workspace::default();
        ws.insert("site/index.html", "new".to_string(), 4);
        ws.insert("site/added-later.css", "css".to_string(), 4);
        ws.insert("blocks/hello/src/lib.rs", "rs".to_string(), 4);
        ws.record_blob_stored(4);
        ws.record_blob_stored(4);
        ws.record_blob_stored(4);

        let mut after = ws.clone();
        replace_site(
            &mut after,
            &SiteManifest {
                files: vec![entry("index.html", "old")],
            },
        );
        assert_eq!(
            after.files.keys().collect::<Vec<_>>(),
            vec!["blocks/hello/src/lib.rs", "site/index.html"],
            "a path the target generation did not have must be dropped"
        );
        assert_eq!(after.get("site/index.html").expect("entry").sha256, "old");
        // Nothing was stored and nothing was reclaimed: the target's blobs
        // were already paid for.
        assert_eq!(after.blob_bytes, ws.blob_bytes);
        assert_eq!(after.blob_count, ws.blob_count);
        // And the projection round-trips: what was adopted is what a site
        // manifest reads back.
        assert_eq!(
            workspace::site_manifest(&after),
            vec![entry("index.html", "old")]
        );
    }

    #[cfg(feature = "block-dev")]
    fn block_set(marker: &str) -> ActivationIntent {
        ActivationIntent::BlockSet {
            site: None,
            blocks: vec![DynamicBlockSpec {
                name: format!("site/{marker}"),
                artifact_sha256: marker.to_string(),
                routes: Vec::new(),
                capabilities: wafer_block::BlockCapabilities::default(),
                wafer_guest_version: 1,
            }],
        }
    }

    #[cfg(feature = "block-dev")]
    fn block_marker(intent: &ActivationIntent) -> Option<&str> {
        match intent {
            ActivationIntent::BlockSet { blocks, .. } => {
                Some(blocks.first()?.artifact_sha256.as_str())
            }
            _ => None,
        }
    }

    /// The first caller drives; the queue is then busy.
    #[test]
    fn the_first_request_drives_and_the_rest_wait() {
        let queue = ActivationQueue::new();
        let admitted = queue.admit(GenerationCause::Seed, seed());
        assert!(matches!(
            admitted,
            Admission::Drive(_, GenerationCause::Seed, ActivationIntent::Seed { .. })
        ));
        assert!(matches!(
            queue.admit(GenerationCause::Seed, seed()),
            Admission::Wait(_)
        ));
    }

    /// Coalescing: the newest intent wins, and every waiter is carried over to
    /// it — including the one whose own intent was displaced.
    #[cfg(feature = "block-dev")]
    #[test]
    fn queued_requests_coalesce_onto_the_newest_intent() {
        let queue = ActivationQueue::new();
        let mut driver = expect_drive(queue.admit(GenerationCause::SiteWrite, site_only()));
        let _first = queue.admit(GenerationCause::SiteWrite, site_only());
        let _second = queue.admit(GenerationCause::BlockCompile, block_set("bb"));

        let pending = driver.next().expect("something is pending");
        assert_eq!(block_marker(&pending.intent), Some("bb"));
        assert_eq!(pending.cause, GenerationCause::BlockCompile);
        assert_eq!(pending.waiters.len(), 2, "the displaced waiter is kept");
    }

    /// A site-only publish never displaces a pending block change. Both
    /// resolve the same persisted workspace at dequeue, so the site write is
    /// carried either way — but replacing the intent would drop the block set
    /// the compile staged.
    #[cfg(feature = "block-dev")]
    #[test]
    fn a_site_write_does_not_displace_a_pending_block_change() {
        let queue = ActivationQueue::new();
        let mut driver = expect_drive(queue.admit(GenerationCause::SiteWrite, site_only()));
        let _compile = queue.admit(GenerationCause::BlockCompile, block_set("bb"));
        let _write = queue.admit(GenerationCause::SiteWrite, site_only());

        let pending = driver.next().expect("something is pending");
        assert_eq!(block_marker(&pending.intent), Some("bb"));
        assert_eq!(pending.cause, GenerationCause::BlockCompile);
        assert_eq!(pending.waiters.len(), 2, "the site writer still resolves");
    }

    /// The reverse still replaces: a block change is not subsumed by anything.
    #[cfg(feature = "block-dev")]
    #[test]
    fn a_block_change_displaces_a_pending_site_write() {
        let queue = ActivationQueue::new();
        let mut driver = expect_drive(queue.admit(GenerationCause::SiteWrite, site_only()));
        let _write = queue.admit(GenerationCause::SiteWrite, site_only());
        let _compile = queue.admit(GenerationCause::BlockCompile, block_set("bb"));

        let pending = driver.next().expect("something is pending");
        assert_eq!(block_marker(&pending.intent), Some("bb"));
    }

    /// Draining an empty queue releases it, so the next request drives.
    #[test]
    fn the_queue_is_released_only_when_nothing_is_pending() {
        let queue = ActivationQueue::new();
        let mut driver = expect_drive(queue.admit(GenerationCause::Seed, seed()));
        let _waiter = queue.admit(GenerationCause::Seed, seed());

        assert!(driver.next().is_some());
        // Still running: the driver has not finished the batch it just took.
        assert!(matches!(
            queue.admit(GenerationCause::Seed, seed()),
            Admission::Wait(_)
        ));
        assert!(driver.next().is_some());
        assert!(driver.next().is_none());
        drop(driver);
        assert!(matches!(
            queue.admit(GenerationCause::Seed, seed()),
            Admission::Drive(..)
        ));
    }

    /// A driver that goes away without draining — a cancelled request future,
    /// a task that died — must release the queue and tell its waiters, not
    /// leave every later request hanging on a oneshot nobody will send.
    #[test]
    fn a_dropped_lease_releases_the_queue_and_fails_its_waiters() {
        let queue = ActivationQueue::new();
        let driver = expect_drive(queue.admit(GenerationCause::Seed, seed()));
        let Admission::Wait(mut waiter) = queue.admit(GenerationCause::Seed, seed()) else {
            panic!("the second request must wait");
        };

        drop(driver);

        match waiter.try_recv() {
            Ok(Some(Err(ActivationError::Runtime(message)))) => {
                assert!(message.contains("abandoned"), "{message}");
            }
            other => panic!("the orphaned waiter must be failed, not dropped: {other:?}"),
        }
        assert!(
            matches!(
                queue.admit(GenerationCause::Seed, seed()),
                Admission::Drive(..)
            ),
            "the queue must be free again"
        );
    }

    fn expect_drive(admission: Admission<'_>) -> QueueLease<'_> {
        match admission {
            Admission::Drive(lease, _, _) => lease,
            Admission::Wait(_) => panic!("expected to drive"),
        }
    }

    #[test]
    fn refusals_carry_the_status_the_caller_should_see() {
        assert_eq!(
            ActivationError::Validation(vec!["no blob".to_string()]).status(),
            422
        );
        assert_eq!(ActivationError::Runtime("boom".to_string()).status(), 500);
        assert_eq!(ActivationError::Storage("db".to_string()).status(), 500);
        // The message is the product: it must name what went wrong.
        assert!(ActivationError::Runtime("wasmi: boom".to_string())
            .to_string()
            .contains("wasmi: boom"));
        assert!(
            ActivationError::Validation(vec!["a".to_string(), "b".to_string()])
                .to_string()
                .contains("a; b")
        );
    }

    #[test]
    fn progress_times_each_phase_and_ends_at_active() {
        let mut progress = Progress::start();
        progress.record(ActivationPhase::Validating, "1 file".to_string());
        progress.record(ActivationPhase::Publishing, "1 written".to_string());
        progress.record(ActivationPhase::Active, "generation g1".to_string());
        let phases: Vec<ActivationPhase> = progress.steps.iter().map(|s| s.phase).collect();
        assert_eq!(
            phases,
            vec![
                ActivationPhase::Validating,
                ActivationPhase::Publishing,
                ActivationPhase::Active
            ]
        );
        assert_eq!(progress.steps[0].detail, "1 file");
    }
}
