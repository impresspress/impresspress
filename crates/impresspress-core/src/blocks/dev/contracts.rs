//! Typed request/response contracts for the `/b/dev` JSON API.
//!
//! Every `///` doc comment here is published: the derived schema carries it
//! into `/openapi.json` and, through that, into the agent tool descriptions
//! the `/b/dev` page registers. Write them for the agent, not for the reader
//! of this file.

use serde::{Deserialize, Serialize};

use super::{
    activation::ProgressStep,
    control::{DynamicBlockSpec, DynamicRoute},
    generation::{GenerationDiff, GenerationManifest, GenerationSummary},
    paths::MAX_BATCH_FILES,
    repo::runtime_state::ActivationPhase,
    scaffold::Template,
    validation::Diagnostic,
    workspace::FileEntry,
};

/// Response of `GET /b/dev/api/status`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusResponse {
    /// What this sandbox offers: `everything` (files of any kind, backend
    /// blocks, the shop), or `pages` (a site's pages, styles, pictures, fonts
    /// and documents, with nothing behind them to write).
    pub offer: String,
    /// How much this sandbox keeps.
    pub limits: StatusLimits,
    /// The active generation, or null on a fresh instance.
    pub active_generation: Option<GenerationSummary>,
    /// Bumped on every runtime rebuild; the page refreshes tool registrations
    /// when it changes.
    pub runtime_generation: u64,
    /// Blocks in the active generation.
    pub blocks: Vec<ActiveBlockView>,
    /// The activation in progress, or one that failed and is still to be put
    /// back; null when there is neither.
    pub activation: Option<ActivationView>,
    /// What the sandbox's content stores hold right now.
    pub storage: StorageUsage,
    /// `WAFER_GUEST_VERSION` of the `wafer_guest` crate that a sandbox with
    /// backend blocks serves (`GET /b/dev/api/guest`) and compiles them
    /// against.
    pub wafer_guest_version: u32,
    // `site_runtime::install` logs a refused seed and carries on, because a
    // sandbox that refuses to boot is one whose `/b/dev` page — the only thing
    // that could fix it — never comes up; this field is what makes the cause
    // readable without the service worker's console. Read from the variable
    // `seed::SEED_ERROR_KEY`, which is the only surface an exported site has
    // (it has no `/b/dev`). `dev.js` does not render it: the page polls
    // this endpoint several times a second, so a log line would need its own
    // "said this already" state, and the agent that would act on a refused
    // seed reads `dev_status` rather than the log.
    /// Why the seed its origin serves is not live on this instance, if it is not.
    ///
    /// Null once the seed is live, and where the origin serves none. A sandbox
    /// whose seed was refused boots with an empty site and no other sign of
    /// it, so this is where the cause is read. The next load tries a missed or
    /// refused import again, until the sandbox is in use.
    pub seed_error: Option<String>,
    /// The template this sandbox was seeded from, or null when the seed
    /// carried no sandbox block and while another site is here. What an agent
    /// reads to know which guide `dev_read_reference.site_markdown` will be.
    pub template: Option<String>,
    /// Where the site is online, when it is the real one of your user: then
    /// change only what they ask for. They put each change online themselves, on
    /// the page `/b/dev/online` with "Publish the change". Null while nothing of it
    /// is online.
    pub online: Option<Publication>,
}

/// How much a sandbox keeps. A write that goes past one of these is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusLimits {
    /// Most files.
    pub files: u32,
    /// Most bytes in one file.
    pub file_bytes: u64,
    /// Most bytes in the site's files together, or null where only what the
    /// sandbox stores in all is limited.
    pub site_bytes: Option<u64>,
}

/// What the sandbox's two content stores, its workspace and its ledger hold.
///
/// Read from the workspace's own counters and the builds table on every
/// request, never by walking the stores — see [`super::gc::storage_usage`],
/// which owns that decision and the reason for it (a storage `list` is
/// `O(folder)` on the OPFS backend, and the page polls this three times a
/// second while a tool call is outstanding). The one full listing belongs to
/// the collector, which runs once per activation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StorageUsage {
    /// How many content-addressed blobs are stored. Includes blobs no file
    /// names any more but a retained generation still does.
    pub blobs: u32,
    /// Total size of those blobs, in bytes.
    pub blobs_bytes: u64,
    /// How many compiled block artifacts are stored.
    pub artifacts: u32,
    /// Total size of those artifacts, in bytes.
    pub artifacts_bytes: u64,
    /// How many files the workspace currently holds.
    pub workspace_files: u32,
    /// How many generations the ledger is keeping: the retention window, plus
    /// anything older that is still serving or still in flight.
    pub retained_generations: u32,
}

/// A block serving in the active generation.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActiveBlockView {
    /// Registered block name.
    pub name: String,
    /// SHA-256 of the artifact the block was loaded from, hex-encoded.
    pub artifact_sha256: String,
    /// Route prefixes the block serves, with the access tier the router
    /// enforces for each.
    pub routes: Vec<DynamicRoute>,
}

/// An activation the sandbox is working through right now, or one that failed
/// and is still to be put back (phase `failed`).
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivationView {
    /// The generation being activated.
    pub generation_id: String,
    /// Which phase it has reached.
    pub phase: ActivationPhase,
    /// Human-readable detail for the progress panel: why it failed, for phase
    /// `failed`, and empty for every other.
    pub detail: String,
}

impl ActiveBlockView {
    /// Project a block manifest entry into the view. The manifest entry and
    /// the spec the runtime is built from are the same type
    /// ([`DynamicBlockSpec`]), so this is the only place the wire view drops
    /// fields — capabilities and the guest ABI version are not published.
    pub fn from_spec(spec: &DynamicBlockSpec) -> Self {
        Self {
            name: spec.name.clone(),
            artifact_sha256: spec.artifact_sha256.clone(),
            routes: spec.routes.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// The generations API (`/b/dev/api/generations*`)
// ---------------------------------------------------------------------------

/// Query parameters of `GET /b/dev/api/generations`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GenerationListQuery {
    /// How many generations to return, newest first. Defaults to the
    /// retention window (20) and is capped at 200.
    pub limit: Option<u32>,
}

impl GenerationListQuery {
    /// Read the query off a request.
    ///
    /// The one place `?limit=` is parsed, so the published schema and the
    /// handler cannot describe different parameters. A value that is not a
    /// number is `None` — the default — rather than a `400`: a listing is a
    /// read, and refusing it teaches a caller nothing it could not see from
    /// the page size it got back.
    pub fn from_message(msg: &wafer_run::Message) -> Self {
        Self {
            limit: msg.query("limit").parse().ok(),
        }
    }
}

/// Path parameters of every `/b/dev/api/generations/{id}*` route.
///
/// Declared as a type rather than a hand-written schema so the published
/// parameter and the `{id}` the router binds cannot describe different things:
/// `wafer_core::discovery` cross-checks the declared names against the path
/// template's placeholders when it builds the agent tool for the endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GenerationPathParams {
    /// The generation's id, as `GET /b/dev/api/generations` reports it.
    pub id: String,
}

/// Response of `GET /b/dev/api/generations`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GenerationListResponse {
    /// Matching generations, newest first.
    pub generations: Vec<GenerationSummary>,
}

/// Response of `GET /b/dev/api/generations/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GenerationDetail {
    /// The ledger entry.
    pub summary: GenerationSummary,
    /// The manifest the generation publishes: its site files and its blocks.
    pub manifest: GenerationManifest,
    /// What this generation changed relative to the one it was derived from.
    /// A generation with no parent adds everything it holds.
    pub diff_from_parent: GenerationDiff,
}

/// Response of every endpoint whose whole job is to activate a generation.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivationResponse {
    /// The generation that went live.
    pub generation: GenerationSummary,
    /// One entry per phase the activation passed through, with how long it
    /// took. The last is always `active`.
    pub progress: Vec<ProgressStep>,
}

// ---------------------------------------------------------------------------
// The files API (`/b/dev/api/files*`)
// ---------------------------------------------------------------------------

/// Query parameters of `GET /b/dev/api/files`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileListQuery {
    /// List only files whose workspace path starts with this prefix, e.g.
    /// `site/`. Omit to list the whole workspace.
    pub prefix: Option<String>,
}

impl FileListQuery {
    /// Read the query off a request.
    ///
    /// The type has a runtime user, not just a published schema: this is the
    /// one place `?prefix=` is parsed, so the schema and the handler cannot
    /// describe different parameters.
    pub fn from_message(msg: &wafer_run::Message) -> Self {
        let prefix = msg.query("prefix");
        Self {
            prefix: (!prefix.is_empty()).then(|| prefix.to_string()),
        }
    }
}

/// Response of `GET /b/dev/api/files`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileListResponse {
    /// Matching files, in path order.
    pub files: Vec<FileEntry>,
}

/// How a file's bytes are carried in a JSON body.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum FileEncoding {
    /// `content` is the file's text. The default.
    #[default]
    Utf8,
    /// `content` is the file's bytes, standard base64 with padding.
    Base64,
}

/// Request of `POST /b/dev/api/files/read`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileReadRequest {
    /// Workspace-relative path, e.g. `site/index.html`.
    pub path: String,
}

/// Response of `POST /b/dev/api/files/read`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReadResponse {
    /// Workspace-relative path that was read.
    pub path: String,
    /// SHA-256 of the content, hex-encoded. Pass it back as
    /// `expected_sha256` to write over what you just read.
    pub sha256: String,
    /// Size in bytes of the decoded content.
    pub size: u64,
    /// How `content` is encoded. Text files come back as `utf8`; anything
    /// else, including text that is not valid UTF-8, comes back as `base64`.
    pub encoding: FileEncoding,
    /// The file's content, in `encoding`.
    pub content: String,
}

/// Request of `POST /b/dev/api/files/write`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(transform = require_expected_sha256)]
pub struct FileWriteRequest {
    /// Workspace-relative path under `site/`, or under `blocks/<name>/` where
    /// the sandbox offers backend blocks.
    pub path: String,
    /// The file's content, in `encoding`.
    pub content: String,
    /// How `content` is encoded. Defaults to `utf8`.
    #[serde(default)]
    pub encoding: FileEncoding,
    /// Required. The SHA-256 the file has now — as `dev_list_files`,
    /// `dev_read_file` or your last write reported it — or `null` to say the
    /// file does not exist yet. A seeded sandbox starts with files of its own
    /// (usually `site/index.html`), so look a path up in `dev_list_files`
    /// before writing `null` to it. A hash that no longer matches, or `null`
    /// for a path that holds a file, is refused with `409` and the file's
    /// current hash; nothing is written. Leaving the key out is a `400`
    /// naming each such file with its current hash, or saying it does not
    /// exist yet; send that hash only if it is the one you read.
    //
    // Absent used to mean `null`, so a caller that forgot the hash of a file
    // it meant to replace was taken to be creating it and got a 409 for a
    // write it never meant as a create.
    //
    // The outer `Option` is whether the key was sent at all: `None` absent,
    // `Some(None)` an explicit `null`, `Some(Some(hash))` a hash. serde's
    // `default` gives `None` for an absent key, and `deserialize_present`
    // wraps any value that is there — `null` included — in `Some`. The
    // handlers refuse `None` themselves rather than leaving it to serde, so
    // the refusal can name each file and the hash it needs; a serde error
    // knows only a byte column.
    //
    // The published schema is `string | null` (`with`) and lists the key as
    // required (`require_expected_sha256`): the key is lenient on the way in
    // only so the refusal can be specific, not because it is optional.
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub expected_sha256: Option<Option<String>>,
}

/// Deserialize a key that is present — whatever its value, `null` included —
/// as `Some`. Paired with `#[serde(default)]`, which supplies `None` when the
/// key is absent, it tells "left out" apart from "sent as `null`".
fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// List `expected_sha256` as required in `FileWriteRequest`'s schema.
///
/// schemars marks a field with `#[serde(default)]` optional, and no field
/// attribute overrides that: `#[schemars(required)]` is ignored beside
/// `default`, and on an `Option` it would drop the `null` the key must
/// accept. So the struct's schema adds the key to `required` itself.
fn require_expected_sha256(schema: &mut schemars::Schema) {
    let required = schema
        .ensure_object()
        .entry("required")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if let Some(list) = required.as_array_mut() {
        if !list.iter().any(|name| name == "expected_sha256") {
            list.push("expected_sha256".into());
        }
    }
}

/// Response of `POST /b/dev/api/files/write`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileWriteResponse {
    /// Workspace-relative path that was written.
    pub path: String,
    /// SHA-256 of the stored content, hex-encoded. Pass it as the next
    /// write's `expected_sha256`.
    pub sha256: String,
    /// Size in bytes.
    pub size: u64,
    /// The generation this write published, when it published one. A write
    /// under `site/` publishes; a write under `blocks/` does not — only a
    /// compile turns block source into a published block.
    pub generation: Option<GenerationSummary>,
    /// One entry per phase the write's activation passed through, with how
    /// long it took. The last is `active`. Empty when nothing was published.
    pub progress: Vec<ProgressStep>,
    /// How many of the oldest generations went to make room for this change.
    /// Not there when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_generations: Option<usize>,
}

/// Request of `POST /b/dev/api/files/write-batch`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileWriteBatchRequest {
    /// The files to write, 1 to 64, all under `site/`, or all under one
    /// `blocks/<name>/` where the sandbox offers backend blocks. Each entry is
    /// exactly a `dev_write_file` request.
    #[schemars(length(min = 1, max = MAX_BATCH_FILES))]
    pub files: Vec<FileWriteRequest>,
}

/// Response of `POST /b/dev/api/files/write-batch`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileWriteBatchResponse {
    /// Every file written, in path order, each with the hash to pass as its
    /// next `expected_sha256`.
    pub files: Vec<FileEntry>,
    /// The one generation the batch published, or null for a `blocks/`
    /// batch — only a compile turns block source into a published block.
    pub generation: Option<GenerationSummary>,
    /// One entry per phase the batch's activation passed through, with how
    /// long it took. The last is `active`. Empty when nothing was published.
    pub progress: Vec<ProgressStep>,
    /// How many of the oldest generations went to make room for this change.
    /// Not there when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_generations: Option<usize>,
}

/// The `409` of a batch: every entry whose `expected_sha256` did not
/// describe the file as it stands. Nothing was written.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileWriteBatchConflict {
    /// In request order.
    pub conflicts: Vec<FileConflict>,
}

/// Request of `POST /b/dev/api/files/delete`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileDeleteRequest {
    /// Workspace-relative path to remove.
    pub path: String,
    /// The SHA-256 you expect the file to have right now. A mismatch — a
    /// file that changed, or is already gone — is a `409`.
    pub expected_sha256: String,
}

/// Response of `POST /b/dev/api/files/delete`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDeleteResponse {
    /// Workspace-relative path that was removed.
    pub path: String,
    /// The generation this delete published, when it published one. A delete
    /// under `site/` publishes; a delete under `blocks/` does not.
    pub generation: Option<GenerationSummary>,
    /// One entry per phase the delete's activation passed through, with how
    /// long it took. The last is `active`. Empty when nothing was published.
    pub progress: Vec<ProgressStep>,
}

/// Body of the `409` a write or delete answers when `expected_sha256` does not
/// describe the file as it stands.
///
/// It reports the *current* state so a caller can re-read, merge and retry
/// without a second round trip. Both fields are `null` when the path holds no
/// file at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileConflict {
    /// Workspace-relative path the conflict is about.
    pub path: String,
    /// SHA-256 the file currently has, or `null` when there is no file.
    pub current_sha256: Option<String>,
    /// Size the file currently has, or `null` when there is no file.
    pub current_size: Option<u64>,
}

impl FileConflict {
    /// Describe `path` given the entry it currently holds, if any.
    pub fn new(path: &str, current: Option<&FileEntry>) -> Self {
        Self {
            path: path.to_string(),
            current_sha256: current.map(|entry| entry.sha256.clone()),
            current_size: current.map(|entry| entry.size),
        }
    }
}

// ---------------------------------------------------------------------------
// Staging and removing blocks (`/b/dev/api/builds/stage`, `/b/dev/api/blocks*`)
// ---------------------------------------------------------------------------

/// Request of `POST /b/dev/api/builds/stage`.
///
/// One compiled `wasm32-wasip1` module, with everything needed to explain it
/// afterwards. Staging validates the artifact and, if it passes, activates a
/// new generation carrying it — there is no separate "activate" call.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StageBuildRequest {
    /// The block's short name, e.g. `hello` for the sources under
    /// `blocks/hello/`. It is registered as `site/hello` and serves
    /// `/b/hello/`; do not send either of those longer forms.
    pub block_name: String,
    /// The compiled module, standard base64 with padding. At most 4 MiB
    /// decoded.
    pub artifact_base64: String,
    /// SHA-256 of the source manifest the compile ran against, so a stored
    /// build can be traced back to the exact sources. Omit if the compiler
    /// did not report one.
    #[serde(default)]
    pub source_manifest_sha256: Option<String>,
    /// Pinned toolchain revision that produced the artifact.
    pub compiler_version: String,
    /// Diagnostics the compiler produced, warnings included. They are stored
    /// with the build and returned alongside any the validator adds.
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
    /// The `WAFER_GUEST_VERSION` of the `wafer_guest` crate the compiler
    /// session was started with: `version` from `GET /b/dev/api/guest`.
    ///
    /// A value that is not the sandbox's own is refused with a
    /// `wafer-guest-version` diagnostic: the guest crate IS the ABI, so a
    /// block built against an older copy is talking a contract this runtime
    /// no longer speaks. Reload the workspace page (a fresh compiler session
    /// fetches and builds the current crate) and compile again.
    ///
    /// Omit it only if the compiler session has no guest crate. It is then
    /// recorded as `0` — "unknown" — and nothing is checked.
    #[serde(default)]
    pub wafer_guest_version: Option<u32>,
}

/// Response of `POST /b/dev/api/builds/stage`.
///
/// A refused block is a result, not a transport failure: the status is `200`
/// with `success: false` and the reasons in `diagnostics`. Only a malformed
/// request — bad JSON, or `artifact_base64` that is not base64 — is a `4xx`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StageBuildResponse {
    /// The stored build's id, or null when the request was refused before a
    /// build could be recorded (an artifact over the size limit is never
    /// stored, so there is no build record to point at).
    pub build_id: Option<String>,
    /// Whether the block was accepted and activated.
    pub success: bool,
    /// Everything known about this build: the diagnostics the compiler
    /// reported, then any the validator added. `severity` tells them apart —
    /// a refusal is always an `error`.
    pub diagnostics: Vec<Diagnostic>,
    /// The generation the accepted block went live in, or null when the
    /// build was refused.
    pub generation: Option<GenerationSummary>,
    /// One entry per phase the activation passed through, with how long it
    /// took. Empty when nothing was activated.
    pub progress: Vec<ProgressStep>,
}

/// Path parameters of every `/b/dev/api/blocks/{name}*` route.
///
/// Declared as a type rather than a hand-written schema for the same reason
/// [`GenerationPathParams`] is: `wafer_core::discovery` cross-checks the
/// declared names against the path template's placeholders when it builds the
/// agent tool for the endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlockPathParams {
    /// The block's short name, e.g. `hello` for the block registered as
    /// `site/hello`.
    pub name: String,
}

// ---------------------------------------------------------------------------
// Scaffolding a block (`/b/dev/api/blocks`, `/b/dev/api/reference`)
// ---------------------------------------------------------------------------

/// Request of `POST /b/dev/api/blocks`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBlockRequest {
    /// The block's short name, e.g. `newsletter`. It becomes the directory
    /// `blocks/<name>/`, the crate name, the block id `site/<name>`, the
    /// route prefix `/b/<name>/` and the collection prefix `site__<name>__`
    /// (a hyphen spelled `_` there). 2 to 32 characters: a lowercase letter
    /// followed by lowercase letters, digits and hyphens, with no doubled
    /// hyphen and no trailing hyphen.
    pub name: String,
    /// Which starting point to write. `hello` is one public `GET` and
    /// nothing else; `table` is a newsletter block with a database table, an
    /// agent tool and two admin reads — start there for anything that stores
    /// data.
    pub template: Template,
}

/// Response of `POST /b/dev/api/blocks`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBlockResponse {
    /// The block's short name, as written.
    pub name: String,
    /// The files that were written, in path order. Read or edit them through
    /// the files API; the block does not serve until it is compiled.
    pub files: Vec<FileEntry>,
    /// How many of the oldest generations went to make room for this change.
    /// Not there when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_generations: Option<usize>,
}

/// Response of `GET /b/dev/api/reference`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceResponse {
    /// The `WAFER_GUEST_VERSION` of the guest SDK crate that every backend
    /// block depends on.
    pub wafer_guest_version: u32,
    /// The guide for what this sandbox offers, as Markdown. Where backend
    /// blocks are offered, how to write one in Rust: the API, the host
    /// services, the namespace rules, the limits, the diagnostic codes, and
    /// both templates in full. Where only a site's pages are: which files are
    /// kept, how much of them, and what a page may load.
    pub markdown: String,
    /// The template this sandbox was seeded from (`dev_status.template`), or
    /// null when the seed carried no sandbox block and while another site is
    /// here.
    pub template: Option<String>,
    /// The task this template was designed to walk an agent through, as the
    /// workspace page suggests it. Empty when the template suggests none,
    /// the sandbox carries no seed, or another site is here.
    pub suggested_prompt: String,
    /// The guide of the site this sandbox started with, as Markdown: the CSS
    /// framework it ships, the page skeleton, what a write refuses, and,
    /// where there is a shop, the storefront element and the catalog API.
    /// Read it before writing under `site/`. Null when the seed carried none
    /// and while another site is here.
    pub site_markdown: Option<String>,
}

/// Response of `GET /b/dev/api/guest`.
///
/// Everything the compiler session needs before the first compile: the
/// guest crate a block depends on, and a block to build it with.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuestResponse {
    /// `WAFER_GUEST_VERSION` of the crate below. A block compiled in a
    /// session started from this response reports this number to
    /// `POST /b/dev/api/builds/stage`.
    pub version: u32,
    /// The `wafer_guest` crate, crate-relative: `Cargo.toml`, `src/lib.rs`.
    pub files: std::collections::BTreeMap<String, String>,
    /// The `hello` template scaffolded as `hello`: what the compiler builds
    /// once at start-up so the crate above is compiled before any real block.
    pub warmup: WarmupCrate,
}

/// A block crate the compiler builds to warm its target directory.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WarmupCrate {
    /// Cargo's package name, which names the artifact and the VFS directory:
    /// the crate is built at `blocks/<crate_name>/`, with `blocks/` beside
    /// `wafer_guest/`, which is the layout its `../../wafer_guest` dependency
    /// needs.
    pub crate_name: String,
    /// Crate-relative paths: `Cargo.toml`, `src/lib.rs`.
    pub files: std::collections::BTreeMap<String, String>,
}

/// One entry of the export bundle: where it lands in the zip, and how big it
/// is.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportFile {
    /// Path inside the archive (`sw.js` and `seed/site/index.html` in a bundle
    /// that runs, `index.html` in a download of a site's pages).
    pub path: String,
    /// The entry's uncompressed size in bytes: what it unpacks to. The
    /// archive DEFLATEs an entry when that makes it smaller and stores it
    /// otherwise, so this is the most it costs in the zip.
    pub bytes: u64,
}

/// Response of `GET /b/dev/api/export/manifest` — what
/// `GET /b/dev/api/export` would produce, without producing it.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportManifest {
    /// The generation the export is a snapshot of — the one that is live now.
    /// The downloaded file is named after its first eight characters.
    pub generation_id: String,
    /// Every entry of the archive, in the order it is written.
    pub files: Vec<ExportFile>,
    /// Total size of every entry's content, unpacked. The archive itself is
    /// usually much smaller, because entries are DEFLATEd where that helps
    /// (the runtime wasm to about a third). Only when nothing compresses is
    /// it slightly larger: each entry carries a local header and a central
    /// directory record naming it.
    pub total_bytes: u64,
    /// How many of `files` are the runtime shell (the service worker, the
    /// wasm, the loader — everything that makes the folder runnable). Zero in
    /// a download of a site's pages.
    pub shell_files: u32,
    /// How many are the site's own files: under `seed/site/` in a bundle that
    /// runs, at their own paths in a download of a site's pages.
    pub site_files: u32,
    /// How many compiled blocks the export carries. Each contributes its
    /// `.wasm` plus its whole source tree.
    pub blocks: u32,
    /// Rows the data snapshot carries, per table — products, offers,
    /// settings and accounts (`seed/data.json`). Empty in a download of a
    /// site's pages, which has no data snapshot.
    pub tables: std::collections::BTreeMap<String, usize>,
}

/// What a download has in the place of the contact form.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportedForm {
    /// The form itself, which works only on a server with ImpressPress.
    Keep,
    /// Nothing.
    LeaveOut,
    /// A link that begins an e-mail to the address in `mail`.
    Mail,
}

/// Body of `POST /b/dev/api/export`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// What the pages have in the place of the contact form.
    pub form: ExportedForm,
    /// The e-mail address that `mail` needs. Every visitor of the site sees
    /// it. Not used with another choice.
    pub mail: Option<String>,
}

/// Response of `GET /b/dev/api/export/form`: where the contact form is in the
/// site as it is now.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportForm {
    /// The pages where the form can be replaced or left out. Empty when there
    /// is nothing to choose.
    pub pages: Vec<String>,
    /// The pages where the form cannot be replaced or left out, because its end
    /// is missing or the page is not UTF-8.
    pub stays: Vec<String>,
    /// The other pages that still speak of the form when it is replaced or left
    /// out, for example with a link of their own to it.
    pub look_at: Vec<String>,
}

/// Response of `GET /b/dev/api/places`: this site, and each place where it can
/// go online.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SitePlaces {
    /// What was counted about the site as it is now.
    pub site: SiteFacts,
    /// Where the site is online: your user put it there from here, or brought it
    /// here from there to change it. What is changed here is not there until
    /// your user publishes the change. Null when neither was so, or when they took
    /// a download to a web host, which nobody here knows of.
    pub online: Option<Publication>,
    /// Every place there is, the one that fits this site best first.
    pub places: Vec<PlaceFit>,
}

/// Response of `GET` and `PATCH /b/dev/api/project`: which site the workspace
/// holds, and where it went online from here.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// When the site was begun. A workspace that starts anew has another one.
    pub started_at: String,
    /// Where it is online, and the version its pages follow: the last one that
    /// went there from here, or the one that came from there. Null when neither
    /// did.
    pub online: Option<Publication>,
}

/// Request of `PATCH /b/dev/api/project`: pages that were handed over are online.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WentOnline {
    /// When the site was begun that the pages are of.
    pub started_at: String,
    /// What they are online as.
    pub online: Publication,
    /// What [`Project::online`] was when they were handed over.
    pub after: Option<Publication>,
    /// The fingerprint of the site that was handed over, as the download of it
    /// named it (`X-Site-Sha256`).
    pub site_sha256: String,
}

/// A version of a site that runs on its owner's computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    /// The address of that site.
    pub address: String,
    /// The number that the site gave the version. The pages here started from it
    /// or went online as it. Only the site knows whether a newer one is online
    /// now.
    pub version: i64,
    /// When that was, as the site says it.
    pub published_at: String,
}

/// Body of `POST /b/dev/api/site/replace`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplaceSiteRequest {
    /// Which site may be replaced: the fingerprint that the page had of it when
    /// your user said yes.
    pub expected_site_sha256: String,
    /// Every file of the site that takes its place.
    pub files: Vec<NewSiteFile>,
    /// Where that site is online, when it was handed over from there. Null for
    /// any other.
    pub from: Option<Publication>,
}

/// One file of a site that takes the place of the one that is here.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSiteFile {
    /// Where the file is in the site, such as `index.html`.
    pub path: String,
    /// The SHA-256 under which its content was stored.
    pub sha256: String,
    /// Size in bytes.
    pub size: u64,
}

/// What was counted about the site as it is now.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteFacts {
    /// How many files it has.
    pub files: u64,
    /// The size of all files together.
    pub bytes: u64,
    /// The size of the largest file.
    pub largest_file: u64,
    /// Whether a page has the contact form so that a download can replace it:
    /// it asks your user what to have in its place. The form needs ImpressPress
    /// behind the site.
    pub has_contact_form: bool,
    /// The pages where a download leaves the contact form or a link to it as it
    /// is. Where there is no ImpressPress that leads nowhere, so there the
    /// pages have to be changed first.
    pub leads_to_contact_form: Vec<String>,
    /// The limits this site comes close to, such as "81 of 100 files". Empty
    /// when there is room.
    pub near_a_limit: Vec<String>,
}

/// One place where the site can go online, in words you can give your user.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceFit {
    /// Which place it is.
    pub place: PlaceId,
    /// What the page calls it.
    pub name: String,
    /// Whether this site works there.
    pub fits: Fits,
    /// What works there and what does not.
    pub why: String,
    /// What your user needs for it.
    pub needs: Vec<String>,
    /// How it goes on from here.
    pub next: String,
}

/// A place where a site can go online.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlaceId {
    /// A computer of the user's own that runs ImpressPress.
    OwnServer,
    /// The files, for any web host.
    Download,
}

/// Whether a site works at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fits {
    /// All of it does.
    Yes,
    /// Something does not; `why` says what.
    WithALoss,
    /// It does not.
    No,
}
