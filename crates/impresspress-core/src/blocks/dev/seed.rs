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

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use wafer_run::context::Context;

#[cfg(feature = "block-dev")]
use super::repo::seed_info;
use super::{
    activation::{self, ActivationIntent, ActivationOutcome, Maintenance},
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
/// `"workspace"`), because these files
/// are served by the static host and must not be answered from the published
/// site the runtime owns.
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
    /// Fetch `url` (an absolute path under [`ROOT`]), or `None` when the host
    /// has no such file.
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

/// URL of one site file.
pub fn site_url(path: &str) -> String {
    format!("{ROOT}site/{path}")
}

/// URL of one block's compiled artifact.
///
/// `name` is the short workspace name (`hello`), not the registered
/// `site/hello` — see [`short_name`].
pub fn artifact_url(name: &str) -> String {
    format!("{ROOT}blocks/{name}.wasm")
}

/// URL of one file of a block's crate sources.
pub fn source_url(name: &str, path: &str) -> String {
    format!("{ROOT}blocks/{name}/{path}")
}

/// URL of the data snapshot file.
pub fn data_url(path: &str) -> String {
    format!("{ROOT}{path}")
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
/// import saved it once per row. [`data_snapshot::import`] writes the whole
/// snapshot in one `db::batch`, so an import costs one whole-database save.
/// The limit stays at 2 MiB until a batched import
/// of a larger snapshot has been timed on a real browser cold boot; that
/// measurement, not the write count, is what a higher value has to rest on.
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
    format!("{ROOT}{path}")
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
    format!("{ROOT}{path}")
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

/// Whether this instance has never published anything.
///
/// Both halves are required. `active_generation_id` alone would call an
/// instance whose only generation *failed* fresh, and re-seeding over a
/// workspace someone has already edited is the one outcome a seed import must
/// never produce; an empty ledger alone would miss nothing today but says
/// what is actually meant — "nothing has ever been staged here".
pub async fn is_fresh(ctx: &dyn Context) -> Result<bool, String> {
    let state = runtime_state::read(ctx).await.map_err(|e| e.message)?;
    if state.active_generation_id.is_some() {
        return Ok(false);
    }
    let recent = repo::generations::list_recent(ctx, 1)
        .await
        .map_err(|e| e.message)?;
    Ok(recent.is_empty())
}

/// Put the origin's seed on this instance, when there is one and nothing was
/// ever published here: import it and activate it as generation 0.
///
/// Runs on every start, before `activation::converge_on_boot`. `Ok(None)` is
/// the ordinary answer: this instance was seeded before, or its origin serves
/// no seed.
///
/// An `Err` is for the caller to report. The same text is recorded in
/// [`SEED_ERROR_KEY`] when it is about the bundle or its activation.
pub async fn on_boot(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    fetch: &dyn SeedFetch,
) -> Result<Option<ActivationOutcome>, String> {
    // Freshness first: an instance that has been used has no business
    // fetching a bundle it will refuse to import.
    if !is_fresh(ctx).await? {
        return Ok(None);
    }
    let Some(bytes) = fetch.try_get(MANIFEST_URL).await? else {
        return Ok(None);
    };
    // A body that is not a seed manifest is "no seed", not a failure. A
    // static host that answers every unknown path with the SPA's `index.html`
    // is the common case, and on such a host the *absence* of a bundle looks
    // exactly like this. Said at info: worth seeing when a seed was expected,
    // and not a fault when one was not.
    let manifest: SeedManifest = match serde_json::from_slice(&bytes) {
        Ok(manifest) => manifest,
        Err(e) => {
            tracing::info!(
                error = %e,
                "dev sandbox: {MANIFEST_URL} did not parse as a seed manifest; booting with no \
                 seed",
            );
            return Ok(None);
        }
    };
    let Some(generation) = import(
        ctx,
        shared.control.as_ref(),
        &shared.bypass,
        &manifest,
        fetch,
    )
    .await?
    else {
        return Ok(None);
    };
    // A seed that imported but could not be activated leaves exactly the
    // symptom the import path records — an empty site — and leaves it
    // permanently: the failed generation is in the ledger, so `is_fresh` is
    // false on every later boot and nothing retries. So this failure is
    // recorded beside the importer's own.
    match activation::request(
        ctx,
        shared,
        GenerationCause::Seed,
        ActivationIntent::Seed {
            manifest: generation,
        },
        // Boot runs outside any request: there is no reply to defer the
        // cleanup behind, and a task deferred here would be dropped.
        Maintenance::Inline,
    )
    .await
    {
        Ok(outcome) => Ok(Some(outcome)),
        Err(e) => {
            let message = format!("the seed imported but could not be activated: {e}");
            record_failure(ctx, &message).await;
            Err(message)
        }
    }
}

/// Import `manifest` into a fresh instance and return the generation 0 the
/// caller should activate.
///
/// `Ok(None)` when the instance is not fresh — a second boot, or a bundle that
/// was already imported. That is the ordinary case on every boot after the
/// first, not an error.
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
/// The order is: check every declared spec, fetch and check the sandbox block
/// (its prompt and guide), fetch and inspect every artifact, check every
/// guest report, then write the blobs and artifacts, then save the workspace,
/// then import the data snapshot, and last record the sandbox block — so a
/// `seed_info` row is never left behind by an import that was refused. The
/// sandbox steps are `block-dev`'s; a build without it refuses a seed that
/// has a sandbox block before any of this (`SANDBOX_SEED_REFUSAL`).
///
/// A workspace saved before its blobs would name content that is not stored,
/// and every later read of those paths would be a 500; in this order a
/// failure part-way leaves stored bytes that no manifest names, which costs
/// storage and nothing else — and a bundle refused for what its guests
/// report has stored nothing at all.
///
/// The returned manifest is *staged* — it has no id and no parent. Minting
/// those is [`super::activation::request`]'s job, exactly as for every other
/// generation.
pub async fn import(
    ctx: &dyn Context,
    control: &dyn RuntimeControl,
    bypass: &BypassRules,
    manifest: &SeedManifest,
    fetch: &dyn SeedFetch,
) -> Result<Option<GenerationManifest>, String> {
    let outcome = import_bundle(ctx, control, bypass, manifest, fetch).await;
    match &outcome {
        // An attempt that ran and failed, and an attempt that ran and worked:
        // both are facts about THIS instance, and the second has to clear the
        // first or a fixed bundle would boot into a stale complaint. A
        // `Ok(None)` made no attempt at all (this instance is not fresh) and
        // writes nothing.
        Err(message) => record_failure(ctx, message).await,
        Ok(Some(_)) => clear_failure(ctx).await,
        Ok(None) => {}
    }
    outcome
}

/// [`import`] proper — everything the refusal recorder above wraps.
async fn import_bundle(
    ctx: &dyn Context,
    control: &dyn RuntimeControl,
    bypass: &BypassRules,
    manifest: &SeedManifest,
    fetch: &dyn SeedFetch,
) -> Result<Option<GenerationManifest>, String> {
    if !is_fresh(ctx).await? {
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
    if manifest.blocks.len() > paths::MAX_BLOCKS {
        return Err(format!(
            "the seed bundle carries {} blocks; the limit is {}",
            manifest.blocks.len(),
            paths::MAX_BLOCKS
        ));
    }

    // Every site path against the service worker's bypass rules, before a
    // single byte is fetched — the same check every site write applies
    // (`super::bypass`). A seeded site file the service worker sends to the
    // static host would import, publish and never be shown, and the rules
    // are the running worker's, so this is a refusal the bundle's author
    // cannot have run beforehand: it names the path.
    for entry in &manifest.site {
        let workspace_path = format!("{}{}", workspace::SITE_PREFIX, entry.path);
        bypass
            .refuse_shadowed(&workspace_path)
            .map_err(|refused| format!("the seed bundle's site file {refused}"))?;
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

    // The sandbox block, if any — the first thing fetched, and verified
    // before a single site byte is stored, so a bundle whose guide is wrong
    // stores nothing at all. Held until the end, when the row is written
    // beside the workspace it describes.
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

    let mut ws = Workspace::default();
    for entry in &manifest.site {
        let workspace_path = format!("{}{}", workspace::SITE_PREFIX, entry.path);
        let bytes = fetch_verified(fetch, &site_url(&entry.path), entry, &workspace_path).await?;
        store(ctx, &mut ws, &workspace_path, &bytes).await?;
    }

    for (block, bytes, info) in &inspected {
        let name = short_name(&block.spec.name);
        artifacts::put(ctx, bytes).await.map_err(|e| e.message)?;
        record_seeded_build(ctx, &block.spec, bytes.len() as u64, info).await?;

        for entry in &block.sources {
            let workspace_path = format!("{}{name}/{}", workspace::BLOCKS_PREFIX, entry.path);
            let bytes = fetch_verified(
                fetch,
                &source_url(name, &entry.path),
                entry,
                &workspace_path,
            )
            .await?;
            store(ctx, &mut ws, &workspace_path, &bytes).await?;
        }
    }

    workspace::save(ctx, &ws).await.map_err(|e| e.message)?;

    // The data snapshot, if the bundle carries one — after every file and
    // block artifact is stored (so a snapshot referencing this generation's
    // own content lands on a workspace that already has it), before the
    // staged manifest is handed back for activation. Verified the same way
    // as every other referenced file (design §10.2) — hash and size — via
    // `fetch_and_verify`, not trusted unchecked the way
    // a bare `Option<String>` path could only ever be.
    if let Some(declared) = &manifest.data {
        let url = data_url(&declared.path);
        // The raw bytes live only as long as the parse: the rows are applied
        // from the parsed snapshot, so holding up to `MAX_DATA_BYTES` of JSON
        // beside them through every database write would be a second copy of
        // the snapshot for nothing.
        let snapshot: data_snapshot::DataSnapshot = {
            let bytes = fetch_and_verify(fetch, &url, declared, MAX_DATA_BYTES).await?;
            serde_json::from_slice(&bytes)
                .map_err(|e| format!("{url}: not a valid data snapshot: {e}"))?
        };
        data_snapshot::import(ctx, &snapshot)
            .await
            .map_err(|e| format!("{url}: {}", e.message))?;
    }

    #[cfg(feature = "block-dev")]
    if let Some(info) = &sandbox {
        seed_info::write(ctx, info)
            .await
            .map_err(|e| format!("recording the seed's sandbox block: {}", e.message))?;
    }

    Ok(Some(GenerationManifest::staged(
        SiteManifest {
            files: workspace::site_manifest(&ws),
        },
        manifest.blocks.iter().map(|b| b.spec.clone()).collect(),
    )))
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
    if declared.size > max_bytes as u64 {
        return Err(format!(
            "{url}: declares {} bytes; the limit for this file is {max_bytes}",
            declared.size,
        ));
    }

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

/// [`fetch_and_verify`] for a file that lands in the workspace (`site/…`,
/// `blocks/<name>/…`): `workspace_path` gates the fetch, so a manifest entry
/// naming `../../elsewhere` does not cause a request for it either.
async fn fetch_verified(
    fetch: &dyn SeedFetch,
    url: &str,
    declared: &SeedFile,
    workspace_path: &str,
) -> Result<Vec<u8>, String> {
    paths::validate_path(workspace_path)
        .map_err(|e| format!("the seed bundle names {workspace_path:?}: {e}"))?;
    fetch_and_verify(fetch, url, declared, paths::MAX_FILE_BYTES).await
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

/// Record a seeded artifact in the builds table.
///
/// A seed drops compiled artifacts straight into the store, which would
/// otherwise leave them the only artifacts no build row describes — and that
/// table is what `dev_status` reports the artifact store from, and what
/// `super::gc` deletes a row from when it collects the bytes. A seeded
/// instance would report an empty artifact store while running four blocks.
///
/// Written straight to [`BuildStatus::Valid`]: the bundle's spec is the
/// accepted spec the exporting instance's ledger held, and generation 0 —
/// which the caller activates next — already names the artifact, so the row is
/// never the thing keeping it reachable and must not be left `Staged`, which
/// is the collector's "a compile is still coming" marker.
///
/// `block_info_json` is the report [`RuntimeControl::inspect`] just read out
/// of the artifact — the same value `blocks_api::stage` records, obtained the
/// same way. It is not decoration: `blocks_api::claimed_tool_names` reads the
/// stored `BlockInfo` of every block in the active generation to apply the
/// duplicate-agent-tool rule, and refuses the whole stage when one cannot be
/// read. A `"null"` here (which is what this wrote before the importer had a
/// control) therefore meant a seeded instance could never compile a block of
/// its own — the first `dev_compile_block` came back `build-row-missing`.
async fn record_seeded_build(
    ctx: &dyn Context,
    spec: &DynamicBlockSpec,
    artifact_bytes: u64,
    info: &wafer_block::BlockInfo,
) -> Result<(), String> {
    let block_info_json = serde_json::to_string(info).map_err(|e| {
        format!(
            "the seeded block {:?}'s BlockInfo did not encode: {e}",
            spec.name
        )
    })?;
    let row = repo::builds::insert(
        ctx,
        &repo::builds::NewBuild {
            block_name: spec.name.clone(),
            source_manifest_sha256: String::new(),
            artifact_sha256: spec.artifact_sha256.clone(),
            block_info_json,
            diagnostics_json: "[]".to_string(),
            compiler_version: SEEDED_COMPILER_VERSION.to_string(),
            artifact_bytes,
        },
    )
    .await
    .map_err(|e| e.message)?;
    repo::builds::set_status(ctx, &row.id, repo::builds::BuildStatus::Valid, None, None)
        .await
        .map_err(|e| e.message)
}

/// What a seeded build records where a compile would record its toolchain: the
/// bundle produced the bytes, and no toolchain ran here.
const SEEDED_COMPILER_VERSION: &str = "seed-bundle";

// ---------------------------------------------------------------------------
// Recording a refused import where someone can see it
// ---------------------------------------------------------------------------

/// Admin variable a refused seed import writes its message to.
///
/// Block-scoped (`{ORG}__{BLOCK}__*`), not `WAFER_RUN_SHARED__*`: this is the
/// dev block's own record of what happened on this instance's first boot, not
/// a setting an operator configures, and the block-scoped prefix is what keeps
/// it out of every deployment that does not carry the block. It is also what
/// keeps it out of every EXPORT — `data_snapshot::variable_is_exportable`
/// refuses an `IMPRESSPRESS_`-prefixed key outright, so one instance's seed
/// failure can never travel into another instance's bundle.
///
/// The variables table rather than the console because of where the failure
/// lands: an exported bundle has no `/b/dev` (design amendment 19), so the
/// page that would otherwise show a refused import does not exist there. What
/// the owner of an exported site does have is `/b/admin/settings/variables`.
pub const SEED_ERROR_KEY: &str = "IMPRESSPRESS__DEV__SEED_ERROR";

/// Name and description the row carries when this creates it, so the
/// variables page shows a sentence rather than a bare key.
const SEED_ERROR_NAME: &str = "Seed import error";
const SEED_ERROR_DESCRIPTION: &str =
    "The last seed import on this instance refused the bundle served at /seed/, and this is \
     why. The site is empty because nothing was imported. Fix the bundle and load the site in \
     a fresh browser profile (or clear this site's data) to retry; the row clears itself on \
     the next import that succeeds.";

/// Record a refused import.
///
/// Best-effort by construction, and logged rather than returned: the caller is
/// already returning a failure, and a write that could turn "the seed was
/// refused" into "the seed was refused AND the ledger is broken" would replace
/// the diagnosis with a worse one.
///
/// Used for the one other failure with the same symptom and the same
/// permanence too: [`on_boot`] activates the generation [`import`] hands back,
/// and a seed that imported but would not activate leaves an equally empty
/// site that no later boot retries (the failed generation is in the ledger, so
/// `is_fresh` is false from then on).
async fn record_failure(ctx: &dyn Context, message: &str) {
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

/// Clear the row a previous refusal left, after an import that worked.
///
/// Deleted rather than blanked: a healthy instance's variables page should not
/// carry an empty explanation of a failure that is over. Deleting a key with
/// no row affects nothing, which is what makes this callable unconditionally.
async fn clear_failure(ctx: &dyn Context) {
    let cleared = variables::delete_by_key(ctx, SEED_ERROR_KEY).await;
    if let Err(e) = cleared {
        tracing::error!(
            error = %e.message,
            "dev sandbox: the seed imported, but a previous refusal recorded in \
             {SEED_ERROR_KEY} could not be cleared",
        );
    }
}

/// The message a refused import left, if there is one.
///
/// Read from the row rather than through [`Context::config_get`]: the config
/// snapshot a runtime resolves is built at boot, *before* the import that
/// writes this runs, so a config read would answer with the previous boot's
/// answer to a question about this one.
///
/// Workspace only (`block-dev`): its one reader is the status endpoint. A
/// site's owner reads the row on `/b/admin/settings/variables`.
#[cfg(feature = "block-dev")]
pub async fn last_failure(ctx: &dyn Context) -> Result<Option<String>, wafer_run::WaferError> {
    Ok(variables::get_by_key(ctx, SEED_ERROR_KEY)
        .await?
        .map(|row| row.value)
        .filter(|message| !message.is_empty()))
}

/// Store one verified file's bytes and record it in the workspace under
/// construction.
///
/// Charges [`Workspace::record_blob_stored`] only when the store actually
/// grew, exactly as the files API does — two seed paths carrying the same
/// asset cost one blob and must be counted once.
async fn store(
    ctx: &dyn Context,
    ws: &mut Workspace,
    workspace_path: &str,
    bytes: &[u8],
) -> Result<(), String> {
    if ws.files.len() >= paths::MAX_FILES {
        return Err(format!(
            "the seed bundle carries more than the {} files a workspace holds",
            paths::MAX_FILES
        ));
    }
    // The same file/directory rule the files API enforces. A bundle is a set
    // of paths from another instance, and nothing about crossing the wire
    // makes a pair of them agree about whether a name is a directory — while
    // a bundle that got in would wedge this instance's publisher for good.
    if let Some(clash) = ws.path_collision(workspace_path) {
        return Err(format!(
            "the seed bundle carries both {workspace_path:?} and {clash:?}; one name cannot be \
             a file in one entry and a directory in the other"
        ));
    }
    let sha = blobs::sha256_hex(bytes);
    let grows_by = if ws.references(&sha) {
        0
    } else {
        bytes.len() as u64
    };
    if ws.blob_bytes.saturating_add(grows_by) > paths::MAX_WORKSPACE_BYTES {
        return Err(format!(
            "the seed bundle is larger than the {}-byte workspace quota",
            paths::MAX_WORKSPACE_BYTES
        ));
    }
    match blobs::put_hashed(ctx, &sha, bytes)
        .await
        .map_err(|e| e.message)?
    {
        blobs::Stored::New => ws.record_blob_stored(bytes.len() as u64),
        blobs::Stored::Deduplicated => {}
    }
    ws.insert(workspace_path, sha, bytes.len() as u64);
    Ok(())
}
