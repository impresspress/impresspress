//! Seed-on-boot — generation 0, imported from a bundle the origin serves.
//!
//! A sandbox instance is empty the first time it boots: no workspace, no
//! generations, nothing published. Design §10.2 fills that gap from a **seed
//! bundle** served as static files next to the app shell, so
//! `dev.impresspress.org` can ship a welcome site and an exported bundle can
//! ship the user's own shop through one mechanism.
//!
//! The bundle's layout is design §10.1's, and it is stated once — [`ROOT`],
//! [`MANIFEST_URL`], [`site_url`], [`artifact_url`], [`source_url`]. The
//! exporter (Plan 4) writes those paths and this reads them; a layout spelled
//! at two sites is a layout that can be spelled two different ways.
//!
//! # When a bundle is imported
//!
//! By the first start that finds one, and for as long as the instance is
//! nobody's ([`readiness`]). A first start can miss it: the origin has no
//! bundle yet or does not answer, or a file is not what the manifest says it
//! is. So every start looks again until a seed is in ([`on_boot`]).
//!
//! What somebody made here in the meantime ends that. A file in the
//! workspace, or an account created since the first look, is never imported
//! over. And a seed in the ledger is not imported again, whether it went
//! live or not.
//!
//! A bundle is imported whole or not at all. What needs only the manifest is
//! checked before anything is fetched, and everything is fetched and checked
//! before anything is written. Then its files are stored, and last the
//! workspace that names them, marked as nobody's work
//! ([`Workspace::untouched_import`]). Its rows are stored in the one write
//! that stages the generation it becomes ([`repo::stage_activation`]). So a
//! start that ends before that write has left files that the next one
//! replaces, and one that ends after it has left a generation that
//! `activation::converge_on_boot` finishes.
//!
//! Until the seed is live, [`SEED_ERROR_KEY`] says why it is not. Whichever
//! start finds the reason records it, and whichever takes the seed live
//! deletes it, in the write that does so ([`repo::commit_activation`]).
//!
//! # Why a fetch seam rather than a URL
//!
//! `impresspress-core` has no HTTP client, and the host that does — the
//! service worker's own `fetch` — cannot be reached from here at all. So the
//! importer takes a [`SeedFetch`]: the browser passes a wrapper around
//! `self.fetch`, and the host tests pass an in-memory map. That is also what
//! makes every rule below testable without a browser.
//!
//! # What is verified
//!
//! Every file's declared `sha256` and `size` are checked against the bytes
//! that actually arrived, and every workspace path the
//! bundle would create is run through [`paths::validate_path`]. A seed is
//! same-origin content, but it is still content this instance did not
//! produce: a manifest naming `site/../../elsewhere`, or claiming a hash it
//! does not have, is refused with a message that names the path. So is a
//! site file at a path the running service worker leaves to the static host
//! ([`super::bypass`]): it would import and publish and never be shown.
//!
//! Every seeded block is checked TWICE, by the same two entry points the
//! staging path uses, and in the same order:
//!
//! 1. [`validation::validate_spec`] over the manifest's declared spec, before
//!    a single byte is fetched — its name, its route prefix against the
//!    built-ins and against the rest of the bundle, and every §6.5 capability
//!    rule. A seed is loaded with exactly the capabilities its manifest
//!    declares, so without this a bundle asking for `raw_sql` or a collection
//!    outside its own namespace would be granted it verbatim, and §10.1 makes
//!    exports deliberately re-importable by someone who did not write them.
//! 2. [`super::control::RuntimeControl::inspect`] over the fetched artifact,
//!    then [`validation::validate_static`] over the `BlockInfo` the guest
//!    itself reports — the four rules that need that report and that step 1
//!    structurally cannot apply: that the guest calls itself `site/<name>`,
//!    that its endpoints fall inside its own route prefix, that its agent
//!    tool names collide with nothing else in the bundle or in the runtime,
//!    and that `callable_blocks` matches `requires`. The accepted spec that
//!    produces must then EQUAL the one the manifest declared: a bundle whose
//!    manifest grants a block authority the guest does not ask for is a
//!    bundle whose manifest is not a description of its own artifact.
//!
//! `inspect` runs the module under `BlockCapabilities::none()` and reads
//! `__wafer_info` — no lifecycle event, no request — which is why running it
//! on content the static host served is safe. That report is also what is
//! recorded on the seeded build row, so the duplicate-tool-name rule can be
//! applied to whatever is staged NEXT: without it a seeded block left the
//! staging path with no readable `BlockInfo` for an active block, which
//! `blocks_api::claimed_tool_names` refuses outright — a seeded instance
//! could never compile a block of its own.
//!
//! # What is still *not* verified
//!
//! The workspace's dry-run `probe` (`control::WorkspaceControl`) is not run: no `Init`, no
//! `Start`, no request. Those execute guest code under the accepted
//! capabilities, and a seed import happens during boot, before anything is
//! serving — the activation the caller requests next rebuilds the runtime
//! with the block in it, which is where the guest first runs. A seeded guest
//! that traps in `Init` therefore fails the activation rather than the
//! import, and the sandbox falls back exactly as it does for any failed
//! activation.
//!
//! # The sandbox section
//!
//! A seed can describe the sandbox it seeds ([`SeedManifest::sandbox`]: its
//! guide and its `llms.txt`), which only the workspace reads. Its handling —
//! fetching and checking the guide, recording it, and the boot repair
//! (`repair_llms`) — is compiled only with `block-dev`. A build without it
//! still parses the section, so it can refuse such a seed by name
//! (`SANDBOX_SEED_REFUSAL`) rather than with serde's "unknown field".

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};
use wafer_block::wire::database::BatchWrite;
use wafer_run::{context::Context, ErrorCode, WaferError};

#[cfg(feature = "block-dev")]
use super::repo::seed_info;
use super::{
    activation::{self, ActivationError, ActivationIntent, ActivationOutcome, Maintenance},
    artifacts, blobs,
    bypass::BypassRules,
    control::{DynamicBlockSpec, RuntimeControl},
    data_snapshot,
    generation::{GenerationManifest, SiteManifest},
    paths,
    repo::{self, generations::GenerationCause, runtime_state},
    validation,
    workspace::{self, Workspace},
    DevShared,
};
// audit-allow: granted the same way — the accounts table is a `TABLE_ALLOWLIST` entry too, and `readiness` only reads it
use crate::blocks::auth::repo::{now_iso, users};
// audit-allow: the dev block grants itself this table — `dev::wrap_grants()` maps every `TABLE_ALLOWLIST` entry to `read_write(BLOCK_NAME, table)`, which the runtime honours from its flat grant list; the audit attributes grants to the declaring file's block and so cannot see it
use crate::platform_state::variables::{self, VariablePatch};

/// Seed-manifest schema version this build reads.
///
/// Separate from [`super::generation::SCHEMA_VERSION`] on purpose: a seed
/// bundle is an interchange format between two *builds* of the sandbox, while
/// a generation manifest is this instance's own stored shape. They are `1`
/// together today and are free to move apart.
pub const SCHEMA_VERSION: u32 = 1;

/// URL prefix the seed bundle is served under.
///
/// Also the service worker's bypass prefix (`impresspress-bundle`'s
/// `BypassRules::for_bundle` adds it for a `[sandbox] mode` of `"site"` or
/// `"workspace"`): these files are served by the static host and not from the
/// published site the runtime owns. In a workspace that offers pages only the
/// worker alone fetches them, and there the prefix is not on the list.
pub const ROOT: &str = "/seed/";

/// The one file whose presence decides whether there is a seed at all.
pub const MANIFEST_URL: &str = "/seed/manifest.json";

/// One file in a seed bundle.
///
/// The workspace's own [`workspace::FileEntry`], not a parallel shape: a seed
/// entry *is* a workspace entry (path, blob hash, size, served type), and the
/// importer's whole job is to turn one into the other. A second definition
/// would be a second thing to keep in step with the manifest a generation
/// stores.
pub use super::workspace::FileEntry as SeedFile;

/// One block a seed bundle carries: what to register, and the source that
/// produced it.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeedBlock {
    /// The spec the runtime registers the guest under — the accepted spec the
    /// exporting instance's ledger held, carried verbatim.
    pub spec: DynamicBlockSpec,
    /// The block's crate sources, rooted at the crate (`src/lib.rs`), so the
    /// import is editable and re-compilable rather than a binary drop.
    pub sources: Vec<SeedFile>,
}

/// What a seed bundle says about the sandbox it seeds — the template that
/// produced it, the prompt the workspace page suggests, the site-authoring
/// guide `dev_read_reference` serves (build-sandboxes design §5.2), and the
/// sandbox's own `llms.txt`. Never present on an exported bundle: an export
/// boots with no `/b/dev`, so a guide there would describe tools the bundle
/// does not have, and an `llms.txt` a sandbox that is not there.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxSeed {
    /// The template's name, e.g. `bootstrap`. Same rule as a block name.
    pub template: String,
    /// One paragraph the page shows verbatim; at most `MAX_PROMPT_BYTES`.
    pub suggested_prompt: String,
    /// The guide, a Markdown file named `GUIDE_PATH` beside the manifest,
    /// verified like every other file: hash and size.
    pub guide: SeedFile,
    /// What the sandbox tells a reader about itself, a text file named
    /// [`LLMS_PATH`] beside the manifest. The static host serves the same
    /// bytes at `/llms.txt` to a reader the service worker does not control;
    /// the importer records them so the runtime can go on answering that
    /// path once it does, for as long as the site has no `llms.txt` of its
    /// own (`super::publisher`).
    pub llms: SeedFile,
}

/// What a seed bundle describes.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeedManifest {
    /// Bundle schema version; must be [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The generation id this bundle was exported from, for provenance. Not
    /// reused as the imported generation's id — the importing instance mints
    /// its own, and two instances seeded from one bundle must not claim the
    /// same generation.
    pub source_generation: Option<String>,
    /// Site files, paths relative to the site root (`index.html`), exactly as
    /// a generation's site manifest holds them.
    pub site: Vec<SeedFile>,
    /// Blocks the seeded generation runs.
    pub blocks: Vec<SeedBlock>,
    /// The data snapshot file (design §10.1, amendment 9: `seed/data.json`),
    /// or `None` when the bundle carries no rows.
    ///
    /// A [`SeedFile`] like every other referenced file — `path` relative to
    /// [`ROOT`] (`"data.json"`, giving the URL [`data_url`] builds) — not a
    /// bare path string, so [`import`] verifies its hash, size and content
    /// type exactly as it does for every `site`/block-source entry (design
    /// §10.2) instead of trusting this one file unchecked.
    pub data: Option<SeedFile>,
    /// The sandbox block, when this bundle seeds a workspace sandbox rather
    /// than an exported site. `#[serde(default)]` so a manifest written before
    /// the field existed still imports; `SCHEMA_VERSION` is unchanged.
    ///
    /// Parsed in every build, read only with `block-dev`: a build without it
    /// refuses a seed that carries one, naming the section.
    #[serde(default)]
    pub sandbox: Option<SandboxSeed>,
}

/// A future produced by a [`SeedFetch`].
///
/// `LocalBoxFuture`, not `BoxFuture`: the browser's `fetch` resolves through a
/// `JsFuture`, which is not `Send`, and the sandbox is single-threaded on
/// every target it runs on. A `Send` bound here would be a bound the only real
/// implementation cannot satisfy.
pub type FetchFuture<'a, T = Vec<u8>> = futures::future::LocalBoxFuture<'a, Result<T, String>>;

/// How the importer reads one file of the seed bundle.
///
/// A trait rather than the `&dyn Fn(&str) -> …` this started as: a closure
/// whose returned future borrows its argument needs a higher-ranked bound
/// (`for<'a> Fn(&'a str) -> FetchFuture<'a>`) that closure inference does not
/// produce, so every call site would have to spell the bound out. The trait
/// says the same thing and is implementable in three lines — which is what
/// both the service worker's `fetch` wrapper and the host tests' in-memory map
/// are.
pub trait SeedFetch {
    /// Fetch `url` (an absolute path under [`ROOT`], percent-encoded), or
    /// `None` when the host has no such file.
    ///
    /// Only the manifest is allowed to be absent, because that is how an
    /// origin says it has no seed ([`on_boot`]). Every other file is asked for
    /// with [`Self::get`].
    fn try_get<'a>(&'a self, url: &'a str) -> FetchFuture<'a, Option<Vec<u8>>>;

    /// Fetch a file the bundle's manifest names.
    ///
    /// One the bundle does not carry is an `Err`: the manifest is the
    /// contract, and a partially-shipped bundle must not import as a partial
    /// site.
    fn get<'a>(&'a self, url: &'a str) -> FetchFuture<'a> {
        Box::pin(async move {
            self.try_get(url)
                .await?
                .ok_or_else(|| format!("{url}: the seed manifest names it, but it is not served"))
        })
    }
}

/// The address of the bundle's file at `path`, which is relative to [`ROOT`]
/// and as the manifest and the file system spell it.
///
/// The one place a path becomes an address. A file may be named `c#.html` or
/// `100%.html`, and in an address those characters mean something, so every
/// segment is percent-encoded here; the host that serves the bundle decodes
/// the path once and has the name again.
fn address(path: &str) -> String {
    let segments: Vec<String> = path.split('/').map(crate::util::url_path_encode).collect();
    format!("{ROOT}{}", segments.join("/"))
}

/// URL of one site file.
pub fn site_url(path: &str) -> String {
    address(&format!("site/{path}"))
}

/// URL of one block's compiled artifact.
///
/// `name` is the short workspace name (`hello`), not the registered
/// `site/hello` — see [`short_name`].
pub fn artifact_url(name: &str) -> String {
    address(&format!("blocks/{name}.wasm"))
}

/// URL of one file of a block's crate sources.
pub fn source_url(name: &str, path: &str) -> String {
    address(&format!("blocks/{name}/{path}"))
}

/// URL of the data snapshot file.
pub fn data_url(path: &str) -> String {
    address(path)
}

/// Largest data snapshot a bundle may carry, in bytes.
///
/// One constant for both ends of the format: the importer refuses a larger
/// `data.json` before fetching it, and `super::export` refuses to write one.
/// A bound only the importer knew about would let an export succeed and hand
/// over a bundle whose own importer then rejects it — on a cold boot, where
/// the refusal leaves the imported instance's site empty.
///
/// Sized for a shop, not for an editable file: the snapshot carries every row
/// of the exported tables — each account with its credentials and role, each
/// product with its offers — so a limit on the scale of
/// [`paths::MAX_FILE_BYTES`] would refuse an ordinary shop of a few hundred
/// accounts.
///
/// What bounded it from above was write cost, not memory: in the browser
/// every database call that returns has saved the WHOLE sql.js database to
/// OPFS (`dbFlush` in `impresspress-browser`'s `bridge.js`), so a row-per-call
/// import saved it once per row. The whole snapshot now goes into the one
/// batch that stages the seed's generation ([`repo::stage_activation`]), so an
/// import costs one whole-database save. The limit stays at 2 MiB until a
/// batched import of a larger snapshot has been timed on a real browser cold
/// boot; that measurement, not the write count, is what a higher value has to
/// rest on.
pub const MAX_DATA_BYTES: usize = 2 * 1024 * 1024;

/// The one name the guide may have, beside the manifest.
#[cfg(feature = "block-dev")]
pub const GUIDE_PATH: &str = "guide.md";

/// Largest guide a bundle may carry. Sized for a document an agent reads
/// once per session, not for a manual.
#[cfg(feature = "block-dev")]
pub const MAX_GUIDE_BYTES: usize = 256 * 1024;

/// Largest suggested prompt: one paragraph, shown verbatim on the page.
#[cfg(feature = "block-dev")]
pub const MAX_PROMPT_BYTES: usize = 4 * 1024;

/// URL of the guide.
#[cfg(feature = "block-dev")]
pub fn guide_url(path: &str) -> String {
    address(path)
}

/// The one name the sandbox's `llms.txt` may have, beside the manifest — and
/// the site path the publisher serves it at (`/llms.txt`).
pub const LLMS_PATH: &str = "llms.txt";

/// Largest `llms.txt` a bundle may carry: [`paths::MAX_FILE_BYTES`], because
/// it is published where a site file of that name would be.
#[cfg(feature = "block-dev")]
pub const MAX_LLMS_BYTES: usize = paths::MAX_FILE_BYTES;

/// URL of the sandbox's `llms.txt`.
#[cfg(feature = "block-dev")]
pub fn llms_url(path: &str) -> String {
    address(path)
}

/// What a build without `block-dev` refuses a seed carrying a `sandbox`
/// section with (decision D2).
///
/// The section is the sandbox's own guide and `llms.txt`; a build with no
/// workspace has nothing that reads them, and importing the rest of the
/// bundle without them would boot a sandbox's welcome site as if it were the
/// owner's. So the import refuses before anything is fetched and says which
/// runtime serves such a seed. Recorded like every other refusal
/// ([`record_failure`]).
#[cfg(not(feature = "block-dev"))]
pub const SANDBOX_SEED_REFUSAL: &str = "this seed carries a `sandbox` section (a sandbox's \
     guide and llms.txt); serve it with the development sandbox runtime";

/// The short workspace name of a registered block (`site/hello` → `hello`).
///
/// The workspace directory, the artifact URL and the route prefix are all
/// built from the short name, while the manifest carries the registered one.
/// A spec whose name is not `site/…` keeps its name verbatim, and then fails
/// [`paths::block_name_is_valid`] below — refusing it there, with the name in
/// the message, beats silently inventing a directory for it.
pub fn short_name(registered: &str) -> &str {
    registered.strip_prefix("site/").unwrap_or(registered)
}

/// What an instance is to the seed its origin serves ([`readiness`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// Nothing was ever staged here and nobody uses it: a seed is imported.
    Fresh,
    /// The ledger has a generation, whatever became of it: a seed was
    /// imported before, or something was published. No seed is imported any
    /// more.
    Seeded,
    /// Nothing was ever staged here, but somebody uses it, and a seed is not
    /// imported over what they made. Carries the reason, as
    /// [`SEED_ERROR_KEY`] records it.
    InUse(String),
}

/// Whether a generation is in the ledger, whatever became of it.
///
/// Both halves of the question are needed. `active_generation_id` alone would
/// call an instance whose only generation *failed* fresh, and an empty ledger
/// alone would miss nothing today but says what is actually meant — "nothing
/// has ever been staged here".
async fn is_seeded(ctx: &dyn Context) -> Result<bool, String> {
    let state = runtime_state::read(ctx).await.map_err(|e| e.message)?;
    if state.active_generation_id.is_some() {
        return Ok(true);
    }
    let recent = repo::generations::list_recent(ctx, 1)
        .await
        .map_err(|e| e.message)?;
    Ok(!recent.is_empty())
}

/// What this instance is to the seed its origin serves.
///
/// The ledger is asked first ([`is_seeded`]).
///
/// Then the workspace. Files in it are somebody's work, except those an
/// import stored and nobody has changed since
/// ([`Workspace::untouched_import`]): the start that imported them ended
/// before it had staged a generation, and the next one imports again.
///
/// Then the accounts, because a bundle's `data.json` replaces every one of
/// them. The starter admin's is there before the first look for a seed, so
/// an account created after that look
/// ([`runtime_state::first_seed_check`]) is a person's. One made before looks
/// were recorded cannot be told from the starter admin's. Nothing is asked
/// when no look is recorded, or when there is no accounts table, because the
/// runtime carries no auth block.
pub async fn readiness(ctx: &dyn Context) -> Result<Readiness, String> {
    if is_seeded(ctx).await? {
        return Ok(Readiness::Seeded);
    }

    let ws = workspace::load(ctx).await.map_err(|e| e.message)?;
    if !ws.files.is_empty() && !ws.untouched_import {
        return Ok(Readiness::InUse(format!(
            "this site is in use: its workspace holds {} file(s), and a seed does not replace them",
            ws.files.len()
        )));
    }

    let first_check = runtime_state::first_seed_check(ctx)
        .await
        .map_err(|e| e.message)?;
    if let Some(since) = first_check {
        if users::any_created_after(ctx, &since)
            .await
            .map_err(|e| e.message)?
        {
            return Ok(Readiness::InUse(
                "this site is in use: an account was created on it since its first load, and a \
                 seed does not replace it"
                    .to_string(),
            ));
        }
    }
    Ok(Readiness::Fresh)
}

/// Record the first look for a seed ([`runtime_state::mark_first_seed_check`]),
/// and settle with it whose the files are that a version before the mark
/// left. For an instance that is not seeded.
///
/// Such a version did not mark what an import stored. But it published every
/// change under `site/` before it answered, so where nothing was ever staged,
/// a file there was left by an import that ended early (or by an edit that did,
/// and was never answered). The files get the mark now
/// ([`Workspace::untouched_import`]), and from here on it alone says whose
/// they are: this start may not reach the origin, and the next one has to know
/// it too. A block is edited without publishing anything, so files of blocks
/// alone are somebody's work.
///
/// The mark is saved first: a start that ends in between has not looked yet.
async fn record_first_look(ctx: &dyn Context) -> Result<(), String> {
    let looked = runtime_state::first_seed_check(ctx)
        .await
        .map_err(|e| e.message)?;
    if looked.is_some() {
        return Ok(());
    }
    let mut ws = workspace::load(ctx).await.map_err(|e| e.message)?;
    if !ws.untouched_import && !workspace::site_manifest(&ws).is_empty() {
        ws.untouched_import = true;
        workspace::save(ctx, &ws).await.map_err(|e| e.message)?;
    }
    runtime_state::mark_first_seed_check(ctx, &now_iso())
        .await
        .map_err(|e| e.message)
}

/// Put the origin's seed on this instance, when there is one and the
/// instance is nobody's: import it and activate it as generation 0.
///
/// Runs on every start, before `activation::converge_on_boot`, which finishes
/// or undoes a generation an earlier start staged. `Ok(None)` is the ordinary
/// answer: a seed was imported before, the origin serves none, or somebody
/// uses the instance.
///
/// The first look is recorded before anything is fetched
/// ([`record_first_look`]): whatever this start finds, an account created
/// from now on is one somebody made here.
///
/// An `Err` is for the caller to report. The same text is recorded in
/// [`SEED_ERROR_KEY`] when it is about the bundle or its activation, and so
/// is the reason no seed is put on an instance somebody uses. On such an
/// instance the manifest only says whether there is a seed to speak of: one
/// that cannot be fetched is no failure, and leaves what is recorded.
pub async fn on_boot(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    fetch: &dyn SeedFetch,
) -> Result<Option<ActivationOutcome>, String> {
    if is_seeded(ctx).await? {
        return Ok(None);
    }
    record_first_look(ctx).await?;
    let readiness = readiness(ctx).await?;

    let served = match fetch.try_get(MANIFEST_URL).await {
        Ok(served) => served,
        // Whether there is a seed is what could not be learned, so this is
        // not "no seed": it is the reason the site is still empty.
        Err(message) if readiness == Readiness::Fresh => {
            record_failure(ctx, &message).await;
            return Err(message);
        }
        // Somebody uses this instance, so none would be imported, and what is
        // recorded about it still holds.
        Err(message) => {
            tracing::info!(
                error = %message,
                "dev sandbox: could not ask the origin for a seed; none is imported on a site \
                 in use",
            );
            return Ok(None);
        }
    };
    let Some(manifest) = served.as_deref().and_then(parse_manifest) else {
        // No seed, so nothing is wrong with one: what an earlier start
        // recorded is about a bundle this origin no longer serves.
        clear_failure(ctx).await;
        return Ok(None);
    };
    if let Readiness::InUse(reason) = readiness {
        tracing::info!("dev sandbox: {reason}");
        record_failure(ctx, &reason).await;
        return Ok(None);
    }
    // As many blocks as the sandbox offers. A site that was exported has no
    // workspace to ask, and takes what a runtime loads.
    #[cfg(feature = "block-dev")]
    let max_blocks = shared.workspace.offer.limits().max_blocks;
    #[cfg(not(feature = "block-dev"))]
    let max_blocks = paths::MAX_BLOCKS;
    let Some(seed) = import(
        ctx,
        shared.control.as_ref(),
        &shared.bypass,
        max_blocks,
        &manifest,
        fetch,
    )
    .await?
    else {
        return Ok(None);
    };
    match activation::request(
        ctx,
        shared,
        GenerationCause::Seed,
        seed,
        // Boot runs outside any request: there is no reply to defer the
        // cleanup behind, and a task deferred here would be dropped.
        Maintenance::Inline,
    )
    .await
    {
        Ok(outcome) => Ok(Some(outcome)),
        // The symptom is the one the importer records its refusals for, an
        // empty site, so this is recorded beside them.
        Err(e) => {
            let message = not_live(ctx, &manifest, &e).await;
            record_failure(ctx, &message).await;
            Err(message)
        }
    }
}

/// Why a bundle that was fetched and checked is not live, for
/// [`record_failure`].
///
/// Two things can have happened, and they differ in what the next start does.
/// The generation could not be staged: then none of the bundle's rows is
/// there either, and the next start imports again. Or it is in the ledger and
/// did not go live: then no start does. The next start goes by the ledger
/// ([`is_seeded`]), so it is asked which of the two it was.
async fn not_live(ctx: &dyn Context, manifest: &SeedManifest, error: &ActivationError) -> String {
    match is_seeded(ctx).await {
        Ok(true) => not_started(error),
        Ok(false) => match &manifest.data {
            // Where to look when it is one of the rows that is refused.
            Some(data) => format!(
                "the seed was not imported (its rows are in {}): {error}",
                data_url(&data.path)
            ),
            None => format!("the seed was not imported: {error}"),
        },
        Err(_) => format!("the seed could not be started: {error}"),
    }
}

/// Why a seed whose generation is in the ledger is not live.
fn not_started(error: &ActivationError) -> String {
    format!("the seed was imported and could not be started: {error}")
}

/// Record why the seed is not live, for a start that could not finish the
/// generation an earlier one staged (`activation::converge_on_boot`).
/// Whatever is recorded until then is about an import that has worked since.
pub(super) async fn record_not_started(ctx: &dyn Context, error: &ActivationError) {
    record_failure(ctx, &not_started(error)).await;
}

/// The manifest in `bytes`, or `None` when they are not one.
///
/// A body that is not a seed manifest is "no seed", not a failure. A static
/// host that answers every unknown path with the SPA's `index.html` is the
/// common case, and on such a host the *absence* of a bundle looks exactly
/// like this. Said at info: worth seeing when a seed was expected, and not a
/// fault when one was not.
fn parse_manifest(bytes: &[u8]) -> Option<SeedManifest> {
    match serde_json::from_slice(bytes) {
        Ok(manifest) => Some(manifest),
        Err(e) => {
            tracing::info!(
                error = %e,
                "dev sandbox: {MANIFEST_URL} did not parse as a seed manifest; booting with no \
                 seed",
            );
            None
        }
    }
}

/// Import `manifest` into an instance that is [`Readiness::Fresh`] and return
/// the generation 0 the caller should activate, with the rows that come with
/// it; `Ok(None)` on any other.
///
/// `control` is the runtime seam ([`RuntimeControl::inspect`]) — the boot
/// caller has one (`impresspress-web`'s `attach` builds the control before
/// the first runtime), and the module docs above say why an importer that
/// did not use it left four validation rules unapplied and every later
/// staging attempt refused.
///
/// `bypass` is the running service worker's bypass rules
/// ([`super::DevShared::bypass`]): a site file at a path the worker sends to
/// the static host would never be shown, so the bundle is refused before
/// anything is fetched, exactly as a site write to that path is.
///
/// `max_blocks` is how many blocks this instance takes, and a bundle with more
/// is refused before anything is fetched too. Where a workspace offers none,
/// nothing in it could change or remove one that came with the bundle.
///
/// The order is: check what needs only the manifest (the declared specs, and
/// every path and size), fetch and check the sandbox block (its prompt and
/// guide), fetch and inspect every artifact, check every guest report, fetch
/// and check every file, fetch and check the data snapshot. Only then is
/// anything written, so a bundle refused for whatever it says or carries has
/// left nothing behind. The sandbox steps are `block-dev`'s; a build without
/// it refuses a seed that has a sandbox block before any of this
/// (`SANDBOX_SEED_REFUSAL`).
///
/// Written are the blobs, the artifacts, and last the workspace. A workspace
/// saved before its blobs would name content that is not stored, and every
/// later read of those paths would be a 500; in this order a failure part-way
/// leaves stored bytes that no manifest names, which costs storage and
/// nothing else.
///
/// The bundle's rows are not written here: the data snapshot's, a build for
/// each artifact, and the sandbox block. They travel in the returned intent,
/// and are stored with the generation or not at all
/// ([`repo::stage_activation`]).
///
/// The manifest in that intent is *staged* — it has no id and no parent.
/// Minting those is [`super::activation::request`]'s job, exactly as for
/// every other generation.
pub async fn import(
    ctx: &dyn Context,
    control: &dyn RuntimeControl,
    bypass: &BypassRules,
    max_blocks: usize,
    manifest: &SeedManifest,
    fetch: &dyn SeedFetch,
) -> Result<Option<ActivationIntent>, String> {
    let outcome = import_bundle(ctx, control, bypass, max_blocks, manifest, fetch).await;
    // An attempt that failed is a fact about THIS instance. One that worked
    // does not end what an earlier one recorded: the seed is not live yet
    // ([`clear_failure_op`]). And `Ok(None)` made no attempt at all, because
    // this instance is not `Fresh`.
    if let Err(message) = &outcome {
        record_failure(ctx, message).await;
    }
    outcome
}

/// [`import`] proper — everything the refusal recorder above wraps.
async fn import_bundle(
    ctx: &dyn Context,
    control: &dyn RuntimeControl,
    bypass: &BypassRules,
    max_blocks: usize,
    manifest: &SeedManifest,
    fetch: &dyn SeedFetch,
) -> Result<Option<ActivationIntent>, String> {
    if readiness(ctx).await? != Readiness::Fresh {
        return Ok(None);
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "the seed bundle declares schema_version {}; this build reads {SCHEMA_VERSION}",
            manifest.schema_version
        ));
    }
    // A sandbox's seed, on a build that has no sandbox: refused before a
    // byte is fetched, by name (D2).
    #[cfg(not(feature = "block-dev"))]
    if manifest.sandbox.is_some() {
        return Err(SANDBOX_SEED_REFUSAL.to_string());
    }
    if manifest.blocks.len() > max_blocks {
        let carried = match manifest.blocks.len() {
            1 => "1 block".to_string(),
            several => format!("{several} blocks"),
        };
        return Err(format!(
            "the seed bundle carries {carried}; the limit is {max_blocks}"
        ));
    }

    // Every spec, before a single byte is fetched. Two reasons for the
    // ordering: a bundle whose second block is refused must not have left the
    // first one's artifact in the store, and the rules that read the rest of
    // the set need the whole set in hand. `validate_spec` is also what refuses
    // an unregisterable name, which everything below derives a URL and a
    // workspace directory from.
    let specs: Vec<DynamicBlockSpec> = manifest.blocks.iter().map(|b| b.spec.clone()).collect();
    let builtin_routes = validation::builtin_route_prefixes();
    for (index, spec) in specs.iter().enumerate() {
        let others: Vec<DynamicBlockSpec> = specs
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .map(|(_, spec)| spec.clone())
            .collect();
        if let Err(found) = validation::validate_spec(spec, &builtin_routes, &others) {
            return Err(refusal(&spec.name, &found));
        }
        // The same gate `blocks_api::handle_stage` applies to a compile, for
        // the same reason and at the same point: before the module is fetched,
        // stored or executed. A block built against a different
        // `wafer_guest` crate version speaks a contract this runtime does not
        // guarantee, and loading it turns a one-line "recompile and export
        // again" into a trap inside wasmi — on the one boot that can least
        // explain it. `validate_static` cannot produce this verdict
        // (`BlockInfo` carries no such field, spec amendment 8), so the
        // manifest is its only source; that is a reason to compare the number
        // the manifest carries, not a reason to take it on trust.
        //
        // The version the manifest carries is the one the page reported at
        // staging, read from its compiler session's guest crate. Zero is "no
        // version reported", exactly as it is on the staging path: a compile
        // whose request carried no `wafer_guest_version` — a compiler session
        // with no guest crate — is recorded as `0` and nothing is checked.
        // The generation manifest keeps that `0` and an export carries it
        // forward, so a bundle whose block was built that way must still
        // import. (Not a compatibility allowance for older bundles:
        // `DynamicBlockSpec.wafer_guest_version` has no `serde(default)`, so a
        // manifest predating the field fails to deserialize long before this
        // line.)
        if spec.wafer_guest_version != 0 && spec.wafer_guest_version != super::WAFER_GUEST_VERSION {
            return Err(refusal(
                &spec.name,
                &[validation::Diagnostic::stale_guest_seed(
                    spec.wafer_guest_version,
                    super::WAFER_GUEST_VERSION,
                )],
            ));
        }
    }

    // Every file the bundle brings, as the manifest declares it. After the
    // specs, because a block's sources land under its name.
    let files = bundle_files(manifest);
    let mut ws = declared_workspace(bypass, &files)?;
    if let Some(declared) = &manifest.data {
        within_limit(&data_url(&declared.path), declared, MAX_DATA_BYTES)?;
    }

    // The sandbox block, if any — the first thing fetched. Held until the
    // rest of the bundle checks out.
    #[cfg(feature = "block-dev")]
    let sandbox = match &manifest.sandbox {
        Some(declared) => Some(fetch_sandbox(fetch, declared).await?),
        None => None,
    };

    // Every artifact, fetched and INSPECTED before anything is stored.
    //
    // Held in memory as a set rather than processed one block at a time,
    // because the duplicate-agent-tool rule below is a statement about the
    // whole bundle: block two's tool names have to be checked against block
    // one's report, and block one's against block two's. The worst case is
    // `MAX_BLOCKS` × `MAX_ARTIFACT_BYTES`, and a real bundle carries one or
    // two blocks of a few hundred KiB — the alternative, fetching each
    // artifact twice, would pay the network cost of the whole bundle again on
    // the one boot that can least afford it.
    let mut inspected: Vec<(&SeedBlock, Vec<u8>, wafer_block::BlockInfo)> =
        Vec::with_capacity(manifest.blocks.len());
    for block in &manifest.blocks {
        let name = short_name(&block.spec.name);
        // The artifact is content-addressed by the spec itself, so the spec's
        // own `artifact_sha256` is the check — there is no second declaration
        // of it to disagree with.
        let url = artifact_url(name);
        let bytes = fetch.get(&url).await?;
        // The same bound the staging path enforces, for the same reason: the
        // limit exists to bound what the artifact store holds, and a bundle
        // that arrived over the network is no more entitled to exceed it than
        // one that arrived over `POST /b/dev/api/builds/stage`. Checked beside
        // the hash and before the `put`, so an oversized module is never
        // stored. The wording is `Diagnostic::artifact_too_large`'s, which is
        // where the limit and its remedy are stated.
        if bytes.len() > validation::MAX_ARTIFACT_BYTES {
            return Err(format!(
                "{url}: {}",
                validation::Diagnostic::artifact_too_large(bytes.len()).message
            ));
        }
        let actual = blobs::sha256_hex(&bytes);
        if actual != block.spec.artifact_sha256 {
            return Err(format!(
                "{url}: the artifact hashes to {actual}, but block {:?} declares {}",
                block.spec.name, block.spec.artifact_sha256
            ));
        }
        // Under `BlockCapabilities::none()`, with no lifecycle event — the
        // guest's own capability declaration is INSIDE the value this
        // returns, so the deny-all set is what makes reading it safe. See
        // `control::RuntimeControl::inspect`.
        let info = control
            .inspect(&bytes)
            .await
            .map_err(|failure| format!("{url}: {failure}"))?;
        inspected.push((block, bytes, info));
    }

    // The four rules that need the guest's own report. `claimed` is every
    // agent tool name already taken: by a built-in block of this runtime, and
    // by every OTHER block the same bundle carries — the seeded set is
    // admitted as one generation, so two of its blocks claiming one name is
    // the same collision as a staged block colliding with an active one.
    for (index, (block, _bytes, info)) in inspected.iter().enumerate() {
        let name = short_name(&block.spec.name);
        let others: Vec<DynamicBlockSpec> = specs
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .map(|(_, spec)| spec.clone())
            .collect();
        // Built-ins only. `registered_blocks` is the runtime's whole sealed
        // snapshot, dynamic blocks included, and a seed import that ran on an
        // instance already serving one would otherwise count that block's
        // tools as claimed by a built-in — see
        // `validation::builtin_agent_tool_names`.
        let mut claimed = validation::builtin_agent_tool_names(ctx.registered_blocks());
        for (other, (_, _, other_info)) in inspected.iter().enumerate() {
            if other != index {
                claimed.extend(validation::agent_tool_names(std::slice::from_ref(
                    other_info,
                )));
            }
        }
        let accepted = validation::validate_static(
            name,
            info,
            &block.spec.artifact_sha256,
            &builtin_routes,
            &others,
            &claimed,
        )
        .map_err(|found| refusal(&block.spec.name, &found))?;
        // The accepted spec is what the RULES produced from the guest's own
        // report; the manifest's is what the bundle asked for. They have to
        // be the same value, or the manifest is granting authority its
        // artifact never asked for — the one thing a re-importable export
        // format makes trivially forgeable. `wafer_guest_version` is the sole
        // exception: `BlockInfo` carries no such field (spec amendment 8), so
        // `validate_static` leaves it `0` and the manifest is its only source.
        let accepted = DynamicBlockSpec {
            wafer_guest_version: block.spec.wafer_guest_version,
            ..accepted
        };
        if accepted != block.spec {
            return Err(format!(
                "the seed bundle's block {:?} declares a spec the guest does not report: the \
                 manifest says {}, the module says {}",
                block.spec.name,
                describe(&block.spec),
                describe(&accepted),
            ));
        }
    }

    // Every file's content, by hash: two paths with one content are one blob.
    let mut contents: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
    for file in &files {
        let bytes =
            fetch_and_verify(fetch, &file.url, file.declared, paths::MAX_FILE_BYTES).await?;
        contents.insert(&file.declared.sha256, bytes);
    }

    // The rows that come with the generation. First the data snapshot's, if
    // the bundle carries one: verified the same way as every other referenced
    // file (design §10.2) — hash and size — and then by the snapshot's own
    // rules, which are what turns it into the rows to write.
    let mut rows = match &manifest.data {
        Some(declared) => {
            let url = data_url(&declared.path);
            // The raw bytes live only as long as the parse: holding up to
            // `MAX_DATA_BYTES` of JSON beside the parsed rows would be a
            // second copy of the snapshot for nothing.
            let snapshot: data_snapshot::DataSnapshot = {
                let bytes = fetch_and_verify(fetch, &url, declared, MAX_DATA_BYTES).await?;
                serde_json::from_slice(&bytes)
                    .map_err(|e| format!("{url}: not a valid data snapshot: {e}"))?
            };
            data_snapshot::import_writes(ctx, &snapshot)
                .await
                .map_err(|e| format!("{url}: {}", e.message))?
        }
        None => Vec::new(),
    };
    // Then a build for each artifact, and the sandbox block.
    for (block, bytes, info) in &inspected {
        rows.push(seeded_build(&block.spec, bytes.len() as u64, info)?);
    }
    #[cfg(feature = "block-dev")]
    rows.extend(sandbox.as_ref().map(seed_info::write_op));

    // The bundle is whole and nothing in it is refused. From here on it is
    // written.
    for (sha, bytes) in &contents {
        blobs::put_hashed(ctx, sha, bytes)
            .await
            .map_err(|e| e.message)?;
    }
    for (_, bytes, _) in &inspected {
        artifacts::put(ctx, bytes).await.map_err(|e| e.message)?;
    }
    ws.untouched_import = true;
    workspace::save(ctx, &ws).await.map_err(|e| e.message)?;

    Ok(Some(ActivationIntent::Seed {
        manifest: GenerationManifest::staged(
            SiteManifest {
                files: workspace::site_manifest(&ws),
            },
            manifest.blocks.iter().map(|b| b.spec.clone()).collect(),
        ),
        rows,
    }))
}

/// One file a bundle brings into the workspace.
struct BundleFile<'a> {
    /// Where it lands: `site/…` or `blocks/<name>/…`.
    workspace_path: String,
    /// Where the bundle has it.
    url: String,
    /// What the manifest says it is.
    declared: &'a SeedFile,
}

/// Every file a bundle brings into the workspace: the site's, and each
/// block's sources.
fn bundle_files(manifest: &SeedManifest) -> Vec<BundleFile<'_>> {
    let site = manifest.site.iter().map(|declared| BundleFile {
        workspace_path: format!("{}{}", workspace::SITE_PREFIX, declared.path),
        url: site_url(&declared.path),
        declared,
    });
    let sources = manifest.blocks.iter().flat_map(|block| {
        let name = short_name(&block.spec.name);
        block.sources.iter().map(move |declared| BundleFile {
            workspace_path: format!("{}{name}/{}", workspace::BLOCKS_PREFIX, declared.path),
            url: source_url(name, &declared.path),
            declared,
        })
    });
    site.chain(sources).collect()
}

/// The content of the bundle this origin serves, by its hash: for a start that
/// has lost some, and whose site may have come from that bundle
/// ([`super::lost_list`]).
///
/// The manifest is fetched when the first content is asked for. An origin that
/// serves no bundle, or one of other content, has none of it (`None`). One
/// that does not answer, or answers something else than its manifest says, may
/// have it the next time (`Err`).
pub(super) struct ServedContent<'a> {
    fetch: &'a dyn SeedFetch,
    /// `None` until it was asked for; then the manifest, if there is one.
    manifest: Option<Option<SeedManifest>>,
}

impl<'a> ServedContent<'a> {
    pub(super) fn new(fetch: &'a dyn SeedFetch) -> Self {
        Self {
            fetch,
            manifest: None,
        }
    }

    async fn manifest(&mut self) -> Result<Option<&SeedManifest>, WaferError> {
        if self.manifest.is_none() {
            let served = self
                .fetch
                .try_get(MANIFEST_URL)
                .await
                .map_err(unavailable)?;
            self.manifest = Some(served.as_deref().and_then(parse_manifest));
        }
        Ok(self.manifest.as_ref().and_then(Option::as_ref))
    }

    /// The content of the workspace file that hashes to `sha256`.
    pub(super) async fn file(&mut self, sha256: &str) -> Result<Option<Vec<u8>>, WaferError> {
        let fetch = self.fetch;
        let files = self.manifest().await?.map(bundle_files).unwrap_or_default();
        let Some(file) = files.iter().find(|file| file.declared.sha256 == sha256) else {
            return Ok(None);
        };
        fetch_and_verify(fetch, &file.url, file.declared, paths::MAX_FILE_BYTES)
            .await
            .map(Some)
            .map_err(unavailable)
    }

    /// The artifact that hashes to `sha256`.
    pub(super) async fn artifact(&mut self, sha256: &str) -> Result<Option<Vec<u8>>, WaferError> {
        let fetch = self.fetch;
        let blocks = self.manifest().await?.map(|m| m.blocks.as_slice());
        let block = blocks
            .unwrap_or_default()
            .iter()
            .find(|block| block.spec.artifact_sha256 == sha256);
        let Some(block) = block else {
            return Ok(None);
        };
        let url = artifact_url(short_name(&block.spec.name));
        let bytes = fetch.get(&url).await.map_err(unavailable)?;
        if blobs::sha256_hex(&bytes) != sha256 {
            return Err(unavailable(format!(
                "{url}: not the artifact its manifest names"
            )));
        }
        Ok(Some(bytes))
    }
}

fn unavailable(message: String) -> WaferError {
    WaferError::new(ErrorCode::Unavailable, message)
}

/// The workspace a bundle's manifest describes: every file at its path, with
/// its declared hash and size.
///
/// Refuses what a workspace may not hold, by the rules a write through the
/// files API meets, so a bundle that could not be stored is refused before
/// any of it is fetched. What it returns is what is saved once every file has
/// proved to be what was declared.
fn declared_workspace(bypass: &BypassRules, files: &[BundleFile<'_>]) -> Result<Workspace, String> {
    let mut ws = Workspace::default();
    for BundleFile {
        workspace_path,
        url,
        declared,
    } in files
    {
        paths::validate_path(workspace_path)
            .map_err(|e| format!("the seed bundle names {workspace_path:?}: {e}"))?;
        // A site file the service worker sends to the static host would
        // import, publish and never be shown. The rules are the running
        // worker's, so this is a refusal the bundle's author cannot have run
        // beforehand: it names the path.
        bypass
            .refuse_shadowed(workspace_path)
            .map_err(|refused| format!("the seed bundle's site file {refused}"))?;
        // The same file/directory rule the files API enforces. A bundle is a
        // set of paths from another instance, and nothing about crossing the
        // wire makes a pair of them agree about whether a name is a directory
        // — while a bundle that got in would wedge this instance's publisher
        // for good.
        if let Some(clash) = ws.path_collision(workspace_path) {
            return Err(format!(
                "the seed bundle carries both {workspace_path:?} and {clash:?}; one name cannot \
                 be a file in one entry and a directory in the other"
            ));
        }
        if ws.files.len() >= paths::MAX_FILES {
            return Err(format!(
                "the seed bundle carries more than the {} files a workspace holds",
                paths::MAX_FILES
            ));
        }
        within_limit(url, declared, paths::MAX_FILE_BYTES)?;
        // Charged once per content, as the files API does. All of it, also
        // what a start that was cut short has already stored: the counters
        // say what this workspace's store holds.
        if !ws.references(&declared.sha256) {
            ws.record_blob_stored(declared.size);
        }
        if ws.blob_bytes > paths::MAX_WORKSPACE_BYTES {
            return Err(format!(
                "the seed bundle is larger than the {}-byte workspace quota",
                paths::MAX_WORKSPACE_BYTES
            ));
        }
        ws.insert(workspace_path, declared.sha256.clone(), declared.size);
    }
    Ok(ws)
}

/// Refuse a file that is declared larger than `max_bytes`, the limit for its
/// kind.
fn within_limit(url: &str, declared: &SeedFile, max_bytes: usize) -> Result<(), String> {
    if declared.size > max_bytes as u64 {
        return Err(format!(
            "{url}: declares {} bytes; the limit for this file is {max_bytes}",
            declared.size,
        ));
    }
    Ok(())
}

/// Fetch one declared file and check it is what the manifest said it was.
///
/// Both declared properties are checked: `sha256` is what design §10.2
/// requires ("verify every referenced file's hash"), and `size` costs
/// nothing over bytes already in hand and catches a manifest built from a
/// different tree. A manifest declares no content type: what a file is
/// served as is a function of its path
/// ([`super::workspace::FileEntry::content_type`]), so a bundle has nothing
/// to say about it.
///
/// `max_bytes` is the limit for this kind of file — [`paths::MAX_FILE_BYTES`]
/// for a workspace file, [`MAX_DATA_BYTES`] for the data snapshot — and the
/// declared size is checked against it before anything is fetched.
async fn fetch_and_verify(
    fetch: &dyn SeedFetch,
    url: &str,
    declared: &SeedFile,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    within_limit(url, declared, max_bytes)?;
    let bytes = fetch.get(url).await?;
    let actual = blobs::sha256_hex(&bytes);
    if actual != declared.sha256 {
        return Err(format!(
            "{url}: content hashes to {actual}, but the manifest declares {}",
            declared.sha256
        ));
    }
    if bytes.len() as u64 != declared.size {
        return Err(format!(
            "{url}: content is {} bytes, but the manifest declares {}",
            bytes.len(),
            declared.size
        ));
    }
    Ok(bytes)
}

/// Check and fetch a bundle's sandbox block: the template name, the prompt
/// length, then the guide and `llms.txt` through [`fetch_and_verify`] like
/// any other file.
#[cfg(feature = "block-dev")]
async fn fetch_sandbox(
    fetch: &dyn SeedFetch,
    declared: &SandboxSeed,
) -> Result<seed_info::SeedInfo, String> {
    if !paths::block_name_is_valid(&declared.template) {
        return Err(format!(
            "the seed bundle's sandbox.template {:?} is not allowed: {}",
            declared.template,
            paths::BLOCK_NAME_RULE
        ));
    }
    if declared.suggested_prompt.len() > MAX_PROMPT_BYTES {
        return Err(format!(
            "the seed bundle's sandbox.suggested_prompt is {} bytes; the limit is {MAX_PROMPT_BYTES}",
            declared.suggested_prompt.len()
        ));
    }
    if declared.guide.path != GUIDE_PATH {
        return Err(format!(
            "the seed bundle's sandbox.guide is named {:?}; it must be {GUIDE_PATH:?} beside the manifest",
            declared.guide.path
        ));
    }
    let url = guide_url(&declared.guide.path);
    let bytes = fetch_and_verify(fetch, &url, &declared.guide, MAX_GUIDE_BYTES).await?;
    let guide_markdown =
        String::from_utf8(bytes).map_err(|_| format!("{url}: the guide is not valid UTF-8"))?;
    let llms_text = fetch_llms(fetch, &declared.llms).await?;
    Ok(seed_info::SeedInfo {
        template: declared.template.clone(),
        suggested_prompt: declared.suggested_prompt.clone(),
        guide_markdown,
        llms_text: Some(llms_text),
    })
}

/// Fetch and check the sandbox's `llms.txt` as a manifest declares it: the
/// one name it may have, then hash and size like any other file. Shared by
/// the import and by [`repair_llms`], so a text recorded on a later boot
/// passed exactly the checks one recorded at import did.
#[cfg(feature = "block-dev")]
async fn fetch_llms(fetch: &dyn SeedFetch, declared: &SeedFile) -> Result<String, String> {
    if declared.path != LLMS_PATH {
        return Err(format!(
            "the seed bundle's sandbox.llms is named {:?}; it must be {LLMS_PATH:?} beside the manifest",
            declared.path
        ));
    }
    let url = llms_url(&declared.path);
    let bytes = fetch_and_verify(fetch, &url, declared, MAX_LLMS_BYTES).await?;
    String::from_utf8(bytes).map_err(|_| format!("{url}: llms.txt is not valid UTF-8"))
}

/// What [`repair_llms`] found and did.
#[cfg(feature = "block-dev")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmsRepair {
    /// This instance's seed carried no sandbox block: it has no sandbox
    /// `llms.txt` and is owed none. Nothing was fetched.
    NotASandbox,
    /// The text is recorded and the published folder agrees with the record.
    /// Nothing was fetched or written.
    InPlace,
    /// The text was already recorded but was not where it should be in the
    /// published folder; it is now.
    Published,
    /// The text was missing, was fetched from the bundle and recorded — and
    /// published, when a generation is live to publish it with.
    Recorded,
}

/// Give a sandbox seeded before it had an `llms.txt` the one its origin now
/// serves, and make sure the published folder carries it. Runs on every
/// boot, after convergence.
///
/// A seed is imported once, on the boot that finds the instance fresh, so a
/// browser that visited before the bundle carried `sandbox.llms` has a
/// `seed_info` row with a template and no text — and its `/llms.txt`, once
/// the worker controls the page, is the site's fallback document. Nothing
/// but a boot can mend that: the text is in the bundle the static host
/// serves, and only the worker can fetch it.
///
/// What is fetched is the bundle's manifest and the one file it declares,
/// through [`fetch_llms`] — hash, size and type, as at import. Nothing else
/// of the bundle is read and nothing of the site is touched.
///
/// An `Err` — the host unreachable, the manifest unreadable, the file not
/// what was declared — changes nothing: the row still has no text, so the
/// next boot tries again, and the sandbox runs meanwhile exactly as it did.
/// The caller logs it and carries on.
///
/// Publishing is a separate question from recording and is asked on every
/// boot, not only the one that fetched (`publisher::converge_sandbox_llms`
/// compares the record of what is published): a boot that recorded the text
/// and then failed to publish it is finished by the next.
///
/// # What it costs
///
/// The row is read once and handed on. A sandbox whose text is published —
/// the ordinary boot — stops there: one read of three columns. A sandbox
/// whose text is recorded but NOT what is published (the site has its own
/// `llms.txt`, or nothing is live) also reads the active generation's
/// manifest, to learn which of those it is; only a boot that then has
/// something to write goes on to a publish, which reads the row again.
///
/// Workspace only (`block-dev`): a build without it never records a
/// sandbox's text, so it has none to repair.
#[cfg(feature = "block-dev")]
pub async fn repair_llms(ctx: &dyn Context, fetch: &dyn SeedFetch) -> Result<LlmsRepair, String> {
    let mut row = seed_info::llms(ctx).await.map_err(|e| e.message)?;
    let Some(template) = row.template.clone() else {
        return Ok(LlmsRepair::NotASandbox);
    };
    let fetched = row.text.is_none();
    if fetched {
        let bytes = fetch.get(MANIFEST_URL).await?;
        let manifest: SeedManifest = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{MANIFEST_URL}: not a seed manifest: {e}"))?;
        let declared = manifest.sandbox.ok_or_else(|| {
            format!("{MANIFEST_URL}: carries no sandbox block, so there is no llms.txt to record")
        })?;
        // The bundle the origin serves NOW need not be the one this instance
        // was seeded from: an origin can be redeployed with another seed. Its
        // `llms.txt` embeds that seed's guide — another framework's files and
        // advice — and once recorded it is never fetched again. So a bundle
        // for another template records nothing; this instance keeps having
        // no text, which is true, rather than getting a wrong one for good.
        if declared.template != template {
            return Err(format!(
                "{MANIFEST_URL}: is the {:?} seed, but this instance was seeded from {template:?}; \
                 its llms.txt describes another sandbox and was not recorded",
                declared.template
            ));
        }
        let text = fetch_llms(fetch, &declared.llms).await?;
        seed_info::record_llms_text(ctx, &text)
            .await
            .map_err(|e| format!("recording the sandbox's llms.txt: {}", e.message))?;
        row.text = Some(text);
    }
    let published = super::publisher::converge_sandbox_llms(ctx, row)
        .await
        .map_err(|e| format!("publishing the sandbox's llms.txt: {}", e.message))?;
    Ok(match (fetched, published) {
        (true, _) => LlmsRepair::Recorded,
        (false, true) => LlmsRepair::Published,
        (false, false) => LlmsRepair::InPlace,
    })
}

/// One block's refusal, with every diagnostic's message and code.
///
/// Shared by both validation passes so a boot refusal reads the same whether
/// it came from the declared spec or from the guest's own report.
fn refusal(name: &str, found: &[validation::Diagnostic]) -> String {
    format!(
        "the seed bundle's block {name:?} cannot be registered: {}",
        found
            .iter()
            // A diagnostic with no code is a compiler's, and the seed
            // bundle's blocks are checked by the VALIDATOR, whose
            // diagnostics all carry one — so the bare-message arm should
            // never run here. It is written out rather than unwrapped
            // because a boot refusal that panicked instead of naming the
            // block would be the worst possible failure of this function.
            .map(|d| match &d.code {
                Some(code) => format!("{} [{}]", d.message, code),
                None => d.message.clone(),
            })
            .collect::<Vec<_>>()
            .join("; ")
    )
}

/// One spec as a line a human can compare against another.
///
/// Only the fields the accepted-equals-declared check can disagree on —
/// `name` and `artifact_sha256` are already pinned by the checks above, so
/// printing them again would bury the difference. `BlockCapabilities` derives
/// `Debug` and nothing that renders more usefully.
fn describe(spec: &DynamicBlockSpec) -> String {
    format!(
        "routes {:?}, capabilities {:?}",
        spec.routes
            .iter()
            .map(|route| format!("{} ({})", route.prefix, route.access.as_str()))
            .collect::<Vec<_>>(),
        spec.capabilities,
    )
}

/// The row of a seeded artifact in the builds table.
///
/// A seed drops compiled artifacts straight into the store, which would
/// otherwise leave them the only artifacts no build row describes — and that
/// table is what `dev_status` reports the artifact store from, and what
/// `super::gc` deletes a row from when it collects the bytes. A seeded
/// instance would report an empty artifact store while running four blocks.
///
/// [`Valid`](repo::builds::BuildStatus::Valid) from the start: the bundle's
/// spec is the accepted spec the exporting instance's ledger held, and
/// generation 0, which is stored together with the row, names the artifact.
/// So the row is never the thing keeping it reachable, and must not be
/// `Staged`, which is the collector's "a compile is still coming" marker.
///
/// `block_info_json` is the report [`RuntimeControl::inspect`] just read out
/// of the artifact — the same value `blocks_api::stage` records, obtained the
/// same way. It is not decoration: `blocks_api::claimed_tool_names` reads the
/// stored `BlockInfo` of every block in the active generation to apply the
/// duplicate-agent-tool rule, and refuses the whole stage when one cannot be
/// read. A `"null"` here (which is what this wrote before the importer had a
/// control) therefore meant a seeded instance could never compile a block of
/// its own — the first `dev_compile_block` came back `build-row-missing`.
fn seeded_build(
    spec: &DynamicBlockSpec,
    artifact_bytes: u64,
    info: &wafer_block::BlockInfo,
) -> Result<BatchWrite, String> {
    let block_info_json = serde_json::to_string(info).map_err(|e| {
        format!(
            "the seeded block {:?}'s BlockInfo did not encode: {e}",
            spec.name
        )
    })?;
    Ok(repo::builds::insert_valid_op(&repo::builds::NewBuild {
        block_name: spec.name.clone(),
        source_manifest_sha256: String::new(),
        artifact_sha256: spec.artifact_sha256.clone(),
        block_info_json,
        diagnostics_json: "[]".to_string(),
        compiler_version: SEEDED_COMPILER_VERSION.to_string(),
        artifact_bytes,
    }))
}

/// What a seeded build records where a compile would record its toolchain: the
/// bundle produced the bytes, and no toolchain ran here.
const SEEDED_COMPILER_VERSION: &str = "seed-bundle";

// ---------------------------------------------------------------------------
// Recording why a seed is not live where someone can see it
// ---------------------------------------------------------------------------

/// The variable that says why the seed its origin serves is not live on this
/// instance.
///
/// Block-scoped (`{ORG}__{BLOCK}__*`), not `WAFER_RUN_SHARED__*`: this is the
/// dev block's own record of what became of the seed on this instance, not a
/// setting an operator configures, and the block-scoped prefix is what keeps
/// it out of every deployment that does not carry the block. It is also what
/// keeps it out of every EXPORT — `data_snapshot::variable_is_exportable`
/// refuses an `IMPRESSPRESS_`-prefixed key outright, so one instance's seed
/// failure can never travel into another instance's bundle.
///
/// The variables table rather than the console alone because of where the
/// failure lands: an exported bundle has no `/b/dev` (design amendment 19), so
/// the page that would otherwise show a refused import does not exist there,
/// and the site's admin can read this variable.
pub const SEED_ERROR_KEY: &str = "IMPRESSPRESS__DEV__SEED_ERROR";

/// Name and description the row carries when this creates it, so whoever
/// lists the variables reads a sentence rather than a bare key.
const SEED_ERROR_NAME: &str = "Seed import error";
const SEED_ERROR_DESCRIPTION: &str =
    "Why the site served at /seed/ is not live here. An import that was missed or refused \
     is tried again on the next load, for as long as nobody has used this instance: made a file \
     in the workspace, or created an account. A site that was imported and could not be started \
     is not tried again. To import it after that, load the site in a fresh browser profile, or \
     clear this site's data, which also deletes what was made here. The row clears itself when \
     the site goes live, or when a load that still looks for it finds that nothing is served at \
     /seed/ any more.";

/// Record why this instance's site is not the origin's seed.
///
/// Best-effort by construction, and logged rather than returned: the caller is
/// already reporting this, and a write that could turn "the seed was
/// refused" into "the seed was refused AND the ledger is broken" would replace
/// the diagnosis with a worse one.
///
/// It is not the end of the matter unless the instance is used: the next
/// start tries a missed or refused import again ([`on_boot`]). The one
/// failure no start retries is recorded here too: a seed that was imported
/// and would not activate leaves an equally empty site, and its generation in
/// the ledger ([`Readiness::Seeded`]). When the seed goes live after all, the
/// row goes ([`clear_failure_op`]).
///
/// A text that is recorded already is not written again: every start of an
/// instance in use has the same one, and in the browser each write exports
/// the whole database.
async fn record_failure(ctx: &dyn Context, message: &str) {
    if matches!(last_failure(ctx).await, Ok(Some(recorded)) if recorded == message) {
        return;
    }
    // `key` is the table's `UNIQUE` column and `upsert_by_key` is the one
    // write path every platform shares (the Cloudflare row cache refuses the
    // atomic upsert on this table); a boot that fails twice updates one row.
    // `created_at` is not in the patch — the row's age is when the first
    // refusal happened.
    let written = variables::upsert_by_key(
        ctx,
        SEED_ERROR_KEY,
        VariablePatch {
            value: Some(message.to_string()),
            name: Some(SEED_ERROR_NAME.to_string()),
            description: Some(SEED_ERROR_DESCRIPTION.to_string()),
            // Not a secret: it is a diagnostic about this instance's own
            // boot, and masking it would hide the one thing it exists to say.
            sensitive: Some(false),
            ..Default::default()
        },
    )
    .await;
    if let Err(e) = written {
        tracing::error!(
            error = %e.message,
            "dev sandbox: the seed import was refused and the refusal could not be recorded in \
             {SEED_ERROR_KEY}",
        );
    }
}

/// Clear what an earlier start recorded, for one that found no seed.
///
/// Deleted rather than blanked: a healthy instance should not carry an empty
/// explanation of a failure that is over. Asked for first, because every start
/// of an instance whose origin has no seed comes here, and in the browser a
/// delete that finds no row still exports the whole database.
async fn clear_failure(ctx: &dyn Context) {
    let cleared = match variables::get_by_key(ctx, SEED_ERROR_KEY).await {
        Ok(None) => return,
        Ok(Some(_)) => variables::delete_by_key(ctx, SEED_ERROR_KEY)
            .await
            .map(drop),
        Err(e) => Err(e),
    };
    if let Err(e) = cleared {
        tracing::error!(
            error = %e.message,
            "dev sandbox: a previous refusal of the seed, recorded in {SEED_ERROR_KEY}, is over \
             and could not be cleared",
        );
    }
}

/// Clear it, as one write of the batch that takes the seed live
/// ([`repo::commit_activation`]), so that nothing is recorded about a seed
/// that is live, and what is recorded about one that is not stays.
pub(super) fn clear_failure_op() -> BatchWrite {
    variables::delete_by_key_op(SEED_ERROR_KEY)
}

/// What is recorded about this instance's seed, if anything is.
///
/// Read from the row rather than through [`Context::config_get`]: the config
/// snapshot a runtime resolves is built at boot, *before* the import that
/// writes this runs, so a config read would answer with the previous boot's
/// answer to a question about this one.
pub async fn last_failure(ctx: &dyn Context) -> Result<Option<String>, wafer_run::WaferError> {
    Ok(variables::get_by_key(ctx, SEED_ERROR_KEY)
        .await?
        .map(|row| row.value)
        .filter(|message| !message.is_empty()))
}
