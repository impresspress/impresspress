//! `impresspress/dev` — the browser development sandbox's block.
//!
//! The block owns the publication ledger (generations, builds, the activation
//! journal), validates and activates generations — the seed a deployment
//! boots from and, in a workspace, whatever the `/b/dev` page produces — and
//! publishes the resulting site into `wafer-run/web/site`. It does **not** own
//! the runtime: building and swapping a `Wafer` is the host's job, reached
//! through the [`control::RuntimeControl`] seam.
//!
//! # Two halves, two features
//!
//! The module list below is the one place the split is stated.
//!
//! * The **runtime half** (`site-runtime`): the ledger and its migrations,
//!   seed import with its data snapshot, activation and boot convergence, the
//!   publisher, and the stores and maintenance behind them. It is what a site
//!   exported from the sandbox needs to boot, converge and run its blocks.
//! * The **workspace half** (`block-dev`, which implies `site-runtime`): the
//!   block's whole HTTP surface — `ROUTES`, `Route`, `WORKSPACE_ROUTES`,
//!   `ENTER_PATH`, the `/b/dev` page and its assets, the JSON API handlers
//!   and their contracts, the page-scoped tool manifest, and the export. A
//!   build without `block-dev` compiles none of it: its
//!   [`DevBlock`] declares no endpoint and answers every request it is handed
//!   with a 404, because it has no dispatch table to look one up in.
//!
//! # Why this block is hand-written
//!
//! Every other impresspress feature block goes through
//! [`crate::impresspress_feature_block!`], which generates a zero-argument
//! `new()`. This block's workspace build (`block-dev`) takes the shared
//! state its handlers serve in [`DevBlock::new`], and its `info()` and
//! `handle()` differ by build, so the struct and `impl Block` are written out
//! in the same shape the macro would produce (as `impresspress/llm` already
//! is).
//!
//! # Why it is not in the block manifest
//!
//! Registration happens from the consumer, via `ImpresspressBuilder::extra_block`
//! and `add_route`, gated on `impresspress-web`'s `browser-site-runtime`
//! feature (which its `browser-devtools` implies) — the block is registered
//! wherever that is compiled in, and only its `/b/dev` ROUTE is keyed on the
//! build being a workspace (`browser-devtools`, which compiles `block-dev`)
//! rather than an exported site (`crate::sandbox_mode::SandboxMode`, spec
//! amendment 23) — never on a stored variable. `feature_block_manifest!` only
//! enumerates blocks whose constructors take no arguments, and — more to the
//! point — the sandbox's
//! security model (design §13) depends on this block being absent from every
//! normal deployment, not merely disabled in one.

// The runtime half (`site-runtime`, this module's own gate).
pub mod activation;
pub mod artifacts;
pub mod blobs;
pub mod bypass;
pub mod control;
pub mod data_snapshot;
pub mod gc;
pub mod generation;
pub mod lost_list;
pub mod migrations;
pub mod offer;
pub mod paths;
pub mod publisher;
pub mod repo;
pub mod retention;
pub mod seed;
pub mod stored_types;
pub mod validation;
pub mod workspace;

// The workspace half: the HTTP surface and everything only it reaches.
#[cfg(feature = "block-dev")]
pub mod assets;
#[cfg(feature = "block-dev")]
pub mod blocks_api;
#[cfg(feature = "block-dev")]
pub mod change;
#[cfg(feature = "block-dev")]
pub mod contracts;
#[cfg(feature = "block-dev")]
pub mod enter;
#[cfg(feature = "block-dev")]
pub mod export;
#[cfg(feature = "block-dev")]
pub mod files;
#[cfg(feature = "block-dev")]
pub mod generations_api;
#[cfg(feature = "block-dev")]
pub mod messages;
#[cfg(feature = "block-dev")]
pub mod online;
#[cfg(feature = "block-dev")]
pub mod open;
#[cfg(feature = "block-dev")]
pub mod page;
#[cfg(feature = "block-dev")]
pub mod places;
#[cfg(feature = "block-dev")]
pub mod project;
#[cfg(feature = "block-dev")]
pub mod replace;
#[cfg(feature = "block-dev")]
mod room;
#[cfg(feature = "block-dev")]
pub mod scaffold;
#[cfg(feature = "block-dev")]
pub mod site_frame;
#[cfg(feature = "block-dev")]
pub mod status;
#[cfg(feature = "block-dev")]
pub mod tools;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(all(test, feature = "block-dev"))]
mod error_mapping_tests;

use std::sync::Arc;

#[cfg(feature = "block-dev")]
use wafer_run::HttpMethod;
use wafer_run::{
    context::Context, Block, BlockInfo, CollectionSchema, InputStream, InstanceMode,
    LifecycleEvent, Message, OutputStream, WaferError,
};

#[cfg(feature = "block-dev")]
pub use self::control::{ShellListing, ShellSource, WorkspaceControl};
pub use self::{
    bypass::{BypassRule, BypassRules},
    control::{
        DynamicBlockSpec, DynamicRoute, RouteAccessKind, RuntimeControl, ValidationFailure,
        ValidationStage,
    },
    offer::Offer,
};
#[cfg(feature = "block-dev")]
use crate::{
    endpoint_match::{self, request_schema_of, response_schema_of, EndpointRoute},
    http::ResponseBuilder,
};

/// Registered block name.
pub const BLOCK_NAME: &str = "impresspress/dev";

/// The block's `info()` summary: what this build compiled in.
#[cfg(feature = "block-dev")]
const SUMMARY: &str = "Browser development sandbox control plane";
#[cfg(not(feature = "block-dev"))]
const SUMMARY: &str = "Site generation ledger and seed import";

/// The route prefix the workspace is served under. Registered as a
/// [`crate::routing::ExtraRoute`] at `Admin`, so the router — not any handler
/// in this module — is what keeps the sandbox admin-only.
///
/// Defined in a `site-runtime` build as well, where nothing routes it,
/// because validation reserves it there too
/// ([`validation::builtin_route_prefixes`]).
pub const ROUTE_PREFIX: &str = "/b/dev";

/// The one-click entry page (2026-10-02 amendment to design §4): the one page
/// under [`ROUTE_PREFIX`] an anonymous visitor can reach. See [`enter`].
#[cfg(feature = "block-dev")]
pub const ENTER_PATH: &str = "/b/dev/enter";

/// Every route a **workspace** registers for this block, in the order the
/// router must be given them.
///
/// The order is the point, and is why the list is stated once here rather
/// than at each registration site (the browser runtime factory and the test
/// fixture): `routing::route_to_block` takes the FIRST extra route whose
/// prefix matches, and `/b/dev/enter` also matches `/b/dev`. The two `Public`
/// rows have to come first, or the `Admin` prefix would claim them: the page
/// whose whole purpose is to sign a visitor in would demand a session, and so
/// would the script that the pages of the site ask for. The messages page, the
/// one about going online and the one that opens a zip have rows for their own
/// way back after a sign-in ([`workspace_route`]).
///
/// A build without `block-dev` has no such list, and registers none of them.
#[cfg(feature = "block-dev")]
pub const WORKSPACE_ROUTES: &[(&str, crate::routing::RouteAccess)] = &[
    (ENTER_PATH, crate::routing::RouteAccess::Public),
    (
        site_frame::BAR_SCRIPT_PATH,
        crate::routing::RouteAccess::Public,
    ),
    (messages::PATH, crate::routing::RouteAccess::Admin),
    (online::PATH, crate::routing::RouteAccess::Admin),
    (open::PATH, crate::routing::RouteAccess::Admin),
    (change::PATH, crate::routing::RouteAccess::Admin),
    (ROUTE_PREFIX, crate::routing::RouteAccess::Admin),
];

/// One row of [`WORKSPACE_ROUTES`] as the router takes it, in a sandbox that
/// offers `offer`. In one of pages, whoever opens a page of it without a session
/// goes through the entry page ([`enter::page_for`]).
#[cfg(feature = "block-dev")]
pub fn workspace_route(
    (prefix, access): &(&str, crate::routing::RouteAccess),
    offer: Offer,
) -> crate::routing::ExtraRoute {
    let route = crate::routing::ExtraRoute::new(*prefix, BLOCK_NAME, *access);
    match enter::page_for(prefix, offer) {
        Some(page) => route.signing_in_at(page),
        None => route,
    }
}

/// ABI version of the guest SDK crate (`crates/wafer-guest`) that scaffolded
/// blocks depend on. Must equal `wafer_guest::WAFER_GUEST_VERSION`, which the
/// parity test asserts. Published in the status response so the page can
/// tell whether a block it compiled earlier was built against an older SDK.
pub const WAFER_GUEST_VERSION: u32 = 2;

/// In-block dispatch targets, one per declared HTTP endpoint.
#[cfg(feature = "block-dev")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `GET /b/dev` — the workspace document.
    Page,
    /// `GET /b/dev/enter` — the one-click entry page.
    Enter,
    /// `GET /b/dev/static/dev.js`
    PageScript,
    /// `GET /b/dev/static/dev.css`
    PageStylesheet,
    /// `GET /b/dev/static/compiler-adapter.js`
    PageCompilerAdapter,
    /// `GET /b/dev/static/bar.js` — the bar at the end of the site's pages.
    BarScript,
    /// `GET /b/dev/messages` — the messages sent with the site's contact form.
    Messages,
    /// `GET /b/dev/static/messages.js`
    MessagesScript,
    /// `GET /b/dev/online` — where the site can go online, and how.
    Online,
    /// `GET /b/dev/static/online.js` and `change.js`, and the modules they import.
    Module,
    /// `GET /b/dev/open` — a zip of a site is opened here.
    Open,
    /// `GET /b/dev/static/open.js`
    OpenScript,
    /// `GET /b/dev/change` — a site that is online is taken here, to change it.
    Change,
    /// `GET /b/dev/api/status`
    ApiStatus,
    /// `GET /b/dev/api/files`
    ApiFilesList,
    /// `POST /b/dev/api/files/read`
    ApiFilesRead,
    /// `POST /b/dev/api/files/write`
    ApiFilesWrite,
    /// `POST /b/dev/api/files/write-batch`
    ApiFilesWriteBatch,
    /// `POST /b/dev/api/files/delete`
    ApiFilesDelete,
    /// `GET /b/dev/api/generations`
    ApiGenerations,
    /// `GET /b/dev/api/generations/{id}`
    ApiGenerationDetail,
    /// `POST /b/dev/api/generations/{id}/rollback`
    ApiGenerationRollback,
    /// `POST /b/dev/api/builds/stage`
    ApiBuildStage,
    /// `POST /b/dev/api/blocks`
    ApiBlockCreate,
    /// `POST /b/dev/api/blocks/{name}/remove`
    ApiBlockRemove,
    /// `GET /b/dev/api/reference`
    ApiReference,
    /// `GET /b/dev/api/guest`
    ApiGuest,
    /// `GET /b/dev/api/tools.json`
    ApiToolsJson,
    /// `GET /b/dev/api/export/manifest`
    ApiExportManifest,
    /// `GET /b/dev/api/export`
    ApiExport,
    /// `GET /b/dev/api/export/form` — where the contact form is
    /// ([`export::handle_form`]).
    ApiExportForm,
    /// `POST /b/dev/api/export` — the zip, with a choice about the form.
    ApiExportWithChoice,
    /// `GET /b/dev/api/places` — the same as [`Self::Online`], for an agent.
    ApiPlaces,
    /// `GET /b/dev/api/project` — where the site last went online from here.
    ApiProject,
    /// `PATCH /b/dev/api/project` — it went online.
    ApiProjectWentOnline,
    /// `POST /b/dev/api/site/files/{sha256}` — a file of another site.
    ApiSiteFile,
    /// `POST /b/dev/api/site/replace` — that one takes the place of this.
    ApiSiteReplace,
}

/// The block's HTTP surface: what `handle()` dispatches on and what the
/// workspace `info()` generates its endpoints from, each leaving out the rows
/// the sandbox does not offer (`Offer::serves`). A build without
/// `block-dev` has no such table, and its [`DevBlock`] declares none of it.
/// Every row but two is `Admin` (design §13); the router is the sole gate, so
/// the declaration is what pins that tier where the router can enforce it.
/// The two are the entry page, because signing the visitor in is its job
/// ([`enter`]), and the bar's script, which is for whoever looks at the site
/// ([`site_frame`]). The matcher binds
/// `{id}` / `{name}` into `req.param.*` for the handlers' `msg.var` readers.
///
/// Reading and deleting are `POST`s, not a `GET` with a query and a `DELETE`
/// with one: a workspace path is a `/`-separated string with its own
/// separators, and putting it in the URL would mean every client had to
/// percent-encode it correctly to name a file in a subdirectory. The path
/// travels in the JSON body, where it needs no encoding at all.
#[cfg(feature = "block-dev")]
pub const ROUTES: &[EndpointRoute<Route>] = &[
    // The two documents, their scripts and stylesheet and the bar's script
    // carry no schemas — there is no JSON contract to describe, and
    // `has_schema()` therefore keeps them all out of `/openapi.json` exactly
    // as it keeps the HTML pages of every other block out.
    EndpointRoute::admin(HttpMethod::Get, "/b/dev", Route::Page)
        .summary("The workspace document")
        .description(
            "The sandbox's HTML workspace: file tree and editor, the live site in a \
             sandboxed iframe, the activation progress panel, and the page-scoped agent \
             tools registered from /b/dev/api/tools.json.",
        ),
    // `Public`: this page is what turns an anonymous visitor into the
    // signed-in sandbox admin, so it cannot ask for a session. It is
    // reachable without one only because `WORKSPACE_ROUTES` registers its path
    // ahead of the `Admin` prefix.
    EndpointRoute::public(HttpMethod::Get, ENTER_PATH, Route::Enter)
        .summary("One-click entry to the workspace")
        .description(
            "Signs the visitor in as this browser-local sandbox's bootstrap admin, \
             through the auth block's own login endpoint, and opens /b/dev. Exists \
             only in a sandbox workspace; an exported site has no such page.",
        ),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/static/dev.js", Route::PageScript)
        .summary("The workspace page's script"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/static/dev.css",
        Route::PageStylesheet,
    )
    .summary("The workspace page's stylesheet"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/static/compiler-adapter.js",
        Route::PageCompilerAdapter,
    )
    .summary("The page half of the in-browser compiler protocol"),
    // `Public`, and registered ahead of the prefix, like the entry page: the
    // pages of the site ask for it, and it holds nothing but links.
    EndpointRoute::public(
        HttpMethod::Get,
        site_frame::BAR_SCRIPT_PATH,
        Route::BarScript,
    )
    .summary("The bar at the end of the site's pages"),
    EndpointRoute::admin(HttpMethod::Get, messages::PATH, Route::Messages)
        .summary("The messages sent with the site's contact form, as a page"),
    EndpointRoute::admin(
        HttpMethod::Get,
        messages::SCRIPT_PATH,
        Route::MessagesScript,
    )
    .summary("The messages page's script"),
    EndpointRoute::admin(HttpMethod::Get, online::PATH, Route::Online)
        .summary("Where the site can go online, and how, as a page"),
    EndpointRoute::admin(HttpMethod::Get, online::SCRIPT_PATH, Route::Module)
        .summary("The script of the page about going online"),
    EndpointRoute::admin(HttpMethod::Get, online::ADDRESS_SCRIPT_PATH, Route::Module)
        .summary("What that page takes as the address of a site"),
    EndpointRoute::admin(HttpMethod::Get, online::HANDOVER_SCRIPT_PATH, Route::Module)
        .summary("How that page hands the site over"),
    EndpointRoute::admin(HttpMethod::Get, online::UNZIP_SCRIPT_PATH, Route::Module)
        .summary("How that page reads the site's files"),
    EndpointRoute::admin(HttpMethod::Get, open::PATH, Route::Open)
        .summary("Open a zip of a site here, as a page"),
    EndpointRoute::admin(HttpMethod::Get, open::SCRIPT_PATH, Route::OpenScript)
        .summary("The script of the page that opens a zip"),
    EndpointRoute::admin(HttpMethod::Get, change::PATH, Route::Change)
        .summary("Take a site that is online here to change it, as a page"),
    EndpointRoute::admin(HttpMethod::Get, change::SCRIPT_PATH, Route::Module)
        .summary("The script of the page that takes a site"),
    EndpointRoute::admin(HttpMethod::Get, change::REPLACE_SCRIPT_PATH, Route::Module)
        .summary("How a site takes the place of the one that is here"),
    EndpointRoute::admin(HttpMethod::Get, change::INCOMING_SCRIPT_PATH, Route::Module)
        .summary("How a page takes what another tab hands over"),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/status", Route::ApiStatus)
        .summary("Sandbox status")
        .output(response_schema_of::<contracts::StatusResponse>),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/files", Route::ApiFilesList)
        .summary("List workspace files")
        .query_params(request_schema_of::<contracts::FileListQuery>)
        .output(response_schema_of::<contracts::FileListResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/files/read",
        Route::ApiFilesRead,
    )
    .summary("Read a workspace file")
    .input(request_schema_of::<contracts::FileReadRequest>)
    .output(response_schema_of::<contracts::FileReadResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/files/write",
        Route::ApiFilesWrite,
    )
    .summary("Write a workspace file")
    .input(request_schema_of::<contracts::FileWriteRequest>)
    .output(response_schema_of::<contracts::FileWriteResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/files/write-batch",
        Route::ApiFilesWriteBatch,
    )
    .summary("Write several workspace files as one change")
    .input(request_schema_of::<contracts::FileWriteBatchRequest>)
    .output(response_schema_of::<contracts::FileWriteBatchResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/files/delete",
        Route::ApiFilesDelete,
    )
    .summary("Delete a workspace file")
    .input(request_schema_of::<contracts::FileDeleteRequest>)
    .output(response_schema_of::<contracts::FileDeleteResponse>),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/api/generations",
        Route::ApiGenerations,
    )
    .summary("List generations")
    .query_params(request_schema_of::<contracts::GenerationListQuery>)
    .output(response_schema_of::<contracts::GenerationListResponse>),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/api/generations/{id}",
        Route::ApiGenerationDetail,
    )
    .summary("Read one generation")
    .path_params(request_schema_of::<contracts::GenerationPathParams>)
    .output(response_schema_of::<contracts::GenerationDetail>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/generations/{id}/rollback",
        Route::ApiGenerationRollback,
    )
    .summary("Republish an earlier generation")
    .path_params(request_schema_of::<contracts::GenerationPathParams>)
    .output(response_schema_of::<contracts::ActivationResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/builds/stage",
        Route::ApiBuildStage,
    )
    .summary("Stage and activate a compiled block")
    .input(request_schema_of::<contracts::StageBuildRequest>)
    .output(response_schema_of::<contracts::StageBuildResponse>),
    EndpointRoute::admin(HttpMethod::Post, "/b/dev/api/blocks", Route::ApiBlockCreate)
        .summary("Scaffold a new block from a template")
        .description(
            "Writes blocks/<name>/{Cargo.toml, src/lib.rs}, instantiated from the \
             template. The manifest depends on the guest SDK crate by path \
             (`../../wafer_guest`), which the sandbox provides; the block never \
             contains the SDK. Writing source activates nothing; compile the block to \
             make it serve.",
        )
        .input(request_schema_of::<contracts::CreateBlockRequest>)
        .output(response_schema_of::<contracts::CreateBlockResponse>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/blocks/{name}/remove",
        Route::ApiBlockRemove,
    )
    .summary("Remove a block from the runtime")
    .path_params(request_schema_of::<contracts::BlockPathParams>)
    .output(response_schema_of::<contracts::ActivationResponse>),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/reference", Route::ApiReference)
        .summary("The authoring guides")
        .description(
            "What to read before writing. Where backend blocks can be written: the \
             wafer_guest crate's API, the database / storage / config services, the \
             namespace and capability rules, the limits, the diagnostic codes, and both \
             templates in full. Where only a site's pages are kept: which files, how much \
             of them, and what a page may load. With either, the guide of the site the \
             sandbox started with.",
        )
        .output(response_schema_of::<contracts::ReferenceResponse>),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/guest", Route::ApiGuest)
        .summary("The guest SDK crate the compiler builds against")
        .description(
            "The `wafer_guest` crate every block depends on by path, plus the block the \
             compiler builds once at session start to warm it. The page fetches this before \
             starting the toolchain; an agent only needs it to read the SDK's source.",
        )
        .output(response_schema_of::<contracts::GuestResponse>),
    // Deliberately carries no `.agent_tool(..)`: this endpoint IS a tool
    // manifest, and a tool that named itself in its own output is exactly
    // the leak `dev_tools_manifest.rs`'s
    // `no_dev_or_shop_tool_leaks_into_the_global_manifest` exists to catch.
    // See `tools` for what it publishes instead.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/api/tools.json",
        Route::ApiToolsJson,
    )
    .summary("Page-scoped WebMCP tool manifest")
    .description(
        "The curated `dev_*` and `shop_*` tools the /b/dev page registers for its \
         in-page agent — a page-scoped WebMCP manifest, not the deployment-wide one \
         at /b/webmcp/manifest.json.",
    ),
    // `/export/manifest` BEFORE `/export`: `endpoint_match` walks this table
    // in order and `/b/dev/api/export` is a literal template, not a prefix,
    // so the order is not load-bearing today — it is written this way so the
    // more specific path stays first if either ever gains a `{…}` segment.
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/api/export/manifest",
        Route::ApiExportManifest,
    )
    .summary("Preview the export bundle")
    .description(
        "What `GET /b/dev/api/export` would produce, without producing it: every \
         entry of the zip with its size, the totals, and the rows of each data \
         table the snapshot carries. Read it to see what an export would contain \
         before downloading one.",
    )
    .output(response_schema_of::<contracts::ExportManifest>),
    // No `.output(..)`: the body is a zip, not JSON. Declared all the same,
    // because the declaration is what pins its `Admin` tier where the router
    // can enforce it.
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/export", Route::ApiExport)
        .summary("Export the site as a zip")
        .description(
            "Where backend blocks can be written, a runnable static bundle: the site \
             runtime's shell (the deployment's export shell: no workspace compiled in), the \
             site files, every compiled block and its source, and a data snapshot — \
             re-importable as a seed. A static host serves it: each visitor runs a copy of \
             their own, and no order or message reaches the owner. Where only a \
             site's pages are kept, those files at their own paths, a README.txt, and an \
             impresspress-site.json for a site that opens the zip.",
        ),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/dev/api/export/form",
        Route::ApiExportForm,
    )
    .summary("Where the contact form is in the site")
    .output(response_schema_of::<contracts::ExportForm>),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/dev/api/export",
        Route::ApiExportWithChoice,
    )
    .summary("Download the site with a choice about its contact form")
    .description(
        "The zip that `GET /b/dev/api/export` gives, with what the body says in the place of \
         the contact form: the form does not work on ordinary hosting.",
    )
    .input(request_schema_of::<contracts::ExportRequest>),
    EndpointRoute::admin(HttpMethod::Get, "/b/dev/api/places", Route::ApiPlaces)
        .summary("Where the site can go online")
        .output(response_schema_of::<contracts::SitePlaces>),
    EndpointRoute::admin(HttpMethod::Get, project::PATH, Route::ApiProject)
        .summary("Where the site last went online from this workspace")
        .output(response_schema_of::<contracts::Project>),
    EndpointRoute::admin(
        HttpMethod::Patch,
        project::PATH,
        Route::ApiProjectWentOnline,
    )
    .summary("Remember where the site went online")
    .description(
        "For the page `/b/dev/online`, once the site says that the pages are online. Answers \
             what is remembered then, which is a later publication when this is no news. A 409 \
             says that the workspace holds another site by now.",
    )
    .input(request_schema_of::<contracts::Project>)
    .output(response_schema_of::<contracts::Project>),
    // No `.input(..)`: the body is the file.
    EndpointRoute::admin(HttpMethod::Post, replace::FILE_PATH, Route::ApiSiteFile)
        .summary("Store a file for another site")
        .description(
            "For the page `/b/dev/open`. The body is the file, and the address ends with its \
             SHA-256. Nothing of the site changes.",
        ),
    EndpointRoute::admin(HttpMethod::Post, replace::PATH, Route::ApiSiteReplace)
        .summary("Put another site in the place of the one that is here")
        .description(
            "For the page `/b/dev/open`, once somebody has said yes to it. All of it is one \
             generation, and none of it is done where one file cannot be. A 409 names the files \
             that are not stored, or says that the site was changed meanwhile.",
        )
        .input(request_schema_of::<contracts::ReplaceSiteRequest>)
        .output(response_schema_of::<contracts::Project>),
];

/// A response builder pre-seeded with `Cache-Control: no-store`.
///
/// Design §12 requires every `/b/dev` response to be `no-store`. Seeding it at
/// construction — rather than post-filtering the returned `OutputStream` — is
/// what makes that unconditional: an `OutputStream`'s meta is fixed when it is
/// built, so a wrapper would have to buffer the whole (possibly streaming)
/// response to change it.
#[cfg(feature = "block-dev")]
pub(crate) fn no_store() -> ResponseBuilder {
    ResponseBuilder::new().set_header("Cache-Control", "no-store")
}

/// The error-terminal counterpart of [`no_store`].
///
/// An error terminal is still a response on the wire: the HTTP boundary turns
/// `WaferError::meta` into headers before rendering the
/// `{"error", "message"}` body (`wafer_block::http_codec`'s
/// `collect_http_response`). So a refusal from this block can carry the header
/// too, which is what keeps "every `/b/dev` response is `no-store`" true for
/// the 404 as well as the 200 — a cached 404 for a route a later generation
/// adds would look permanently missing.
///
/// The one deliberate exception is [`crate::http::err_internal`]: it owns the
/// correlation-id logging and message sanitizing that must not be reproduced
/// here, and returns an already-sealed `OutputStream`. A 5xx is not cached by
/// any client without explicit headers, so the block keeps the shared
/// sanitizer rather than hand-rolling a header-carrying copy of it.
pub(crate) fn no_store_error(code: wafer_run::ErrorCode, message: &str) -> OutputStream {
    OutputStream::error(no_store_wafer_error(code, message))
}

/// [`no_store_error`] for a refusal whose HTTP status is not the one its
/// [`wafer_run::ErrorCode`] maps to.
///
/// The quota refusals in [`files`] are `413`s, and `ErrorCode` has no
/// payload-too-large member. `wafer_block::http_codec::resolve_error_status`
/// lets an explicit `resp.status` on the error's meta win over the
/// code-derived default, which is how a status outside the enum is expressed
/// without inventing a code the rest of the runtime would not understand.
#[cfg(feature = "block-dev")]
pub(crate) fn no_store_error_status(
    code: wafer_run::ErrorCode,
    status: u16,
    message: &str,
) -> OutputStream {
    let mut error = no_store_wafer_error(code, message);
    error.meta.push(wafer_run::MetaEntry {
        key: wafer_block::meta::META_RESP_STATUS.to_string(),
        value: status.to_string(),
    });
    OutputStream::error(error)
}

/// [`crate::blocks::crud::db_error`] for a `/b/dev` response.
///
/// The classification is not re-derived here — `crud::classify_db_error` is
/// the one place that decides what a failed database call means, and a
/// second copy is exactly what `tests/error_door.rs` exists to stop. What
/// this adds is the sealing: every `/b/dev` response carries
/// `Cache-Control: no-store` (design §12), and an `OutputStream`'s meta is
/// fixed when it is built, so the header has to go on the error *before* it
/// is sealed. The `Internal` arm still goes through
/// [`crate::http::err_internal`], the one deliberate exception
/// [`no_store_error`] already documents.
#[cfg(feature = "block-dev")]
pub(crate) fn no_store_db_error(error: WaferError, not_found: &str, context: &str) -> OutputStream {
    if let Some(answer) = no_store_storage_full(&error, context) {
        return answer;
    }
    seal_no_store(
        crate::blocks::crud::classify_db_error(error, Some(not_found), context),
        context,
    )
}

/// [`no_store_db_error`] for a call whose `NotFound` is NOT the client's row
/// — the [`crate::blocks::crud::db_error_internal`] of this pair, and split
/// for the same reason: a `NotFound` from a listing the block addressed
/// itself names no generation of the caller's.
#[cfg(feature = "block-dev")]
pub(crate) fn no_store_db_error_internal(error: WaferError, context: &str) -> OutputStream {
    if let Some(answer) = no_store_storage_full(&error, context) {
        return answer;
    }
    seal_no_store(
        crate::blocks::crud::classify_db_error(error, None, context),
        context,
    )
}

/// The answer where `error` says that what the sandbox is stored on is full: a
/// `507`, because trying again does not help.
#[cfg(feature = "block-dev")]
fn no_store_storage_full(error: &WaferError, context: &str) -> Option<OutputStream> {
    use wafer_block::wire::storage::STORAGE_FULL;
    (error.detail_code() == Some(STORAGE_FULL)).then(|| {
        tracing::warn!(context = %context, error = %error, "the storage is full");
        let code = wafer_run::ErrorCode::ResourceExhausted;
        no_store_error_status(code, 507, "The storage is full")
    })
}

/// Seal a [`crate::blocks::crud::DbFailure`] as a `/b/dev` response.
#[cfg(feature = "block-dev")]
fn seal_no_store(failure: crate::blocks::crud::DbFailure, context: &str) -> OutputStream {
    match failure {
        crate::blocks::crud::DbFailure::Refused(refusal) => {
            OutputStream::error(with_no_store(refusal.into_error()))
        }
        crate::blocks::crud::DbFailure::Internal(fault) => {
            crate::http::err_internal(context, fault.into_error())
        }
    }
}

/// A [`WaferError`] carrying the block-wide `Cache-Control: no-store`.
fn no_store_wafer_error(code: wafer_run::ErrorCode, message: &str) -> WaferError {
    with_no_store(WaferError::new(code, message))
}

/// `error` with the block-wide `Cache-Control: no-store` header attached.
fn with_no_store(mut error: WaferError) -> WaferError {
    error.meta.push(wafer_run::MetaEntry {
        key: format!(
            "{}Cache-Control",
            wafer_block::meta::META_RESP_HEADER_PREFIX
        ),
        value: "no-store".to_string(),
    });
    error
}

/// The WRAP grants the sandbox needs beyond its own namespace.
///
/// The dev block's tables (`impresspress__dev__*`) self-admit under the
/// own-namespace rule, and its blobs and artifacts live under its own storage
/// prefix. Two kinds of resource it must be *granted* instead, because it
/// does not own them — so neither grant can be declared in
/// `BlockInfo::grants` (a block may only grant what it owns) and both are
/// handed to the runtime by whoever registers the block:
///
/// - the published site, which `wafer-run/web` owns;
/// - every [`data_snapshot::TABLE_ALLOWLIST`] table, one exact grant each
///   (never a `{org}__{block}__*` prefix) so the grant set says exactly what
///   `data_snapshot::export`/[`data_snapshot::import_writes`] actually touch — the
///   same closed-list discipline the allowlist itself exists for. This is
///   the dev block's own control-plane logic reading and writing another
///   block's rows directly, not a delegated call through that block's own
///   authorized handler, so WRAP has no other way to see it as legitimate.
pub fn wrap_grants() -> Vec<wafer_run::ResourceGrant> {
    let mut grants = vec![wafer_run::ResourceGrant::read_write(
        BLOCK_NAME,
        &format!("{}/*", crate::flows::SITE_STORAGE_FOLDER),
    )
    .typed(wafer_run::ResourceType::Storage)];
    grants.extend(data_snapshot::TABLE_ALLOWLIST.iter().map(|(table, _mode)| {
        wafer_run::ResourceGrant::read_write(BLOCK_NAME, table).typed(wafer_run::ResourceType::Db)
    }));
    grants
}

/// State shared by the block, the host's boot and every activation.
///
/// Held behind an `Arc` because the activation queue is shared mutable state
/// that outlives any one request — and outlives the runtime an activation
/// rebuilds.
pub struct DevShared {
    /// The host's half of activation: builds and swaps the live runtime.
    ///
    /// In a `block-dev` build this is the same host object as
    /// `Workspace::control`, held through its supertrait.
    pub control: Arc<dyn RuntimeControl>,
    /// The paths the service worker in front of this runtime leaves to the
    /// static host — what it handed `initialize({ bypass })`, kept for the
    /// worker's life. A site file at one of them would never be shown, so
    /// every site write and the seed import refuse it ([`bypass`]).
    ///
    /// Fixed at construction because the worker that handed them over is the
    /// one that routes every request this runtime ever sees: a redeploy
    /// brings a new worker, and a new worker boots a new runtime.
    pub bypass: BypassRules,
    /// The one serialized path from a desired state to a live one.
    ///
    /// On the shared state rather than on [`DevBlock`] because activation is
    /// what re-instantiates the block: a queue owned by the block would be
    /// dropped halfway through the operation that dropped it.
    pub activation: activation::ActivationQueue,
    /// Serializes the read-modify-write of `workspace.json`.
    ///
    /// Every workspace mutation is load-whole-manifest, change one entry,
    /// save-whole-manifest. Two of those interleaving between the load and the
    /// save would each save a manifest built from a snapshot that predates the
    /// other, and the later save would drop the earlier writer's entry — even
    /// though both passed their own per-path `expected_sha256` check, because
    /// that check is about the path each writer names and says nothing about
    /// the rest of the file.
    ///
    /// An **async** mutex, because the critical section spans storage calls;
    /// a `std::sync::Mutex` cannot be held across an `await` at all. It guards
    /// the manifest only: a mutation releases it before the activation it
    /// requests, so ordinary editing does not wait behind a publish. The
    /// holders that keep it past the save are a rollback and a site that takes
    /// the place of this one, which replace the manifest's site before they
    /// commit: until the commit, or until they have put back what they
    /// changed (`activation::Run`), an edit would be made to
    /// a site that may not go live. If that cannot be put back, the journal
    /// says so before the lock is released, and the next edit of the site
    /// tries again first (`activation::lock_for_site_edit`).
    ///
    /// In every build, not only with the workspace: the store is the runtime
    /// half's (the seed import writes it and the collector reads it), and an
    /// activation holds this through its staged row's insert, so a
    /// collection (`gc`) never runs between a manifest and the row that
    /// keeps its content reachable. A `block-dev` build's site-write intents
    /// also compose from the store under it (`activation::workspace_site`).
    pub workspace_manifest: futures::lock::Mutex<()>,
    /// Serializes `activation::maintain` — retention's prune and the
    /// collector — against itself.
    ///
    /// Scheduled after a request's reply, maintenance runs outside the
    /// activation queue, so two of them can overlap: the tasks one request
    /// left behind run together, and the next request's can start before
    /// they finish. Two prunes would delete the same rows and two
    /// collections the same objects, and the slower one would fail on what
    /// the faster one had already removed. One at a time, each pass reads
    /// what the previous one left.
    ///
    /// Taken first and held for the whole pass; the prune and the collector take
    /// [`Self::workspace_manifest`] inside it, one after the other, and nothing takes this while
    /// holding that, or while waiting on the activation queue.
    pub maintenance: futures::lock::Mutex<()>,
    /// The versions that a rollback or a download reads at the moment. None of
    /// them is dropped, for its age or for the room a change needs.
    pub reading: retention::Reading,
    /// What only the workspace half uses: the host's workspace calls, the
    /// export shell the export copies, and the compile lock.
    ///
    /// No `Option`: a `block-dev` build is always a workspace, and a build
    /// without `block-dev` has no field to fill.
    #[cfg(feature = "block-dev")]
    pub workspace: Workspace,
}

/// The workspace half of [`DevShared`] (`block-dev` only).
#[cfg(feature = "block-dev")]
pub struct Workspace {
    /// The host's workspace calls: the staging path's dry-run `probe`, the
    /// status endpoint's runtime counter, and the announcement the `/b/dev`
    /// page listens for. The same host object as [`DevShared::control`].
    pub control: Arc<dyn WorkspaceControl>,
    /// What this sandbox offers: everything a workspace has, or a site's
    /// pages alone ([`Offer`]).
    ///
    /// Fixed at construction for the reason [`DevShared::bypass`] is: the
    /// worker in front of this runtime was rendered for it.
    pub offer: Offer,
    /// The export shell this deployment carries — the site runtime's own
    /// bundle, which [`export`] copies into the bundle it hands the user — or
    /// `None` when its service worker handed `initialize()` none (a
    /// deployment built without `[sandbox] export_shell`). An export that has
    /// to run ([`Offer::compiles`]) refuses then, naming the missing shell: it
    /// never ships the sandbox's own shell, whose wasm carries the whole
    /// workspace.
    ///
    /// Beside `control` rather than inside it because the two answer
    /// different questions — one builds a runtime, the other reads files the
    /// host was shipped with.
    pub export_shell: Option<Arc<dyn ShellSource>>,
    /// Whether the login this instance came with still opens its account.
    login_check: enter::LoginCheck,
    /// Serializes every change to the *block* set.
    ///
    /// A block change is resolved as a whole desired set —
    /// `ActivationIntent::BlockSet` carries every block the generation runs,
    /// not a delta — from the set that is active when the request is made.
    /// Two of those interleaving between their read and their
    /// `activation::request` would each compose a set from a snapshot that
    /// predates the other, and the later one would drop the earlier block
    /// without anything having failed.
    ///
    /// Design §6.6 allows one compile at a time, and this is what upholds it.
    /// A future that lifts the restriction has to carry the block *delta* in
    /// the intent instead; the lock is the cheaper half of that trade while
    /// the sandbox has one agent and one page.
    ///
    /// An **async** mutex for the same reason
    /// [`DevShared::workspace_manifest`] is: the critical section spans
    /// storage, the ledger and the runtime rebuild. It is a separate lock
    /// because it guards a different thing — a site write must never wait
    /// behind a compile, and `ActivationIntent::SiteOnly` composes its block
    /// half at dequeue precisely so it does not have to.
    pub compile: futures::lock::Mutex<()>,
    /// The site files that were saved since they were last published, by the
    /// path the site has them at.
    ///
    /// Whoever saves a file has its content, so afterwards what is stored and
    /// what is published are that content, also when the site had the file
    /// already and nothing else about it changes. The activation that follows
    /// looks at the published copies of these files
    /// ([`publisher::as_published`]) and takes them out of here once it has
    /// committed; one that fails leaves them for the next.
    ///
    /// A `std` mutex, held for one operation on the set and never across an
    /// `await`.
    saved: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

#[cfg(feature = "block-dev")]
impl Workspace {
    /// [`Self::saved`], for one operation on it.
    fn saved(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeSet<String>> {
        self.saved.lock().expect("saved files mutex")
    }

    /// `file` was saved: to be called once the manifest that names it is
    /// stored, before the publish that follows. A block's source is not
    /// published, and is left out.
    fn was_saved(&self, file: &workspace::FileEntry) {
        if let Some(path) = file.path.strip_prefix(workspace::SITE_PREFIX) {
            self.saved().insert(path.to_string());
        }
    }
}

impl DevShared {
    /// Build the shared state around the host's runtime control and the
    /// service worker's bypass rules — all a build without `block-dev` has.
    ///
    /// [`RuntimeControl`] is bounded on `MaybeSend + MaybeSync`, which is
    /// unbounded on wasm32 — that is what lets the browser control hold the
    /// live `Rc<Wafer>` and its factory. The `Arc` this returns is therefore
    /// not `Send`/`Sync` on that target, and on a single-threaded one it does
    /// not need to be; see the crate-level
    /// `expect(clippy::arc_with_non_send_sync)` in `lib.rs` for why the lint
    /// that says so is off for wasm32 only.
    #[cfg(not(feature = "block-dev"))]
    pub fn new(control: Arc<dyn RuntimeControl>, bypass: BypassRules) -> Arc<Self> {
        Arc::new(Self {
            control,
            bypass,
            activation: activation::ActivationQueue::new(),
            workspace_manifest: futures::lock::Mutex::new(()),
            maintenance: futures::lock::Mutex::new(()),
            reading: retention::Reading::default(),
        })
    }

    /// Build the shared state with its workspace half. `control` is held
    /// twice: as itself for the workspace's calls and, upcast, as the
    /// [`RuntimeControl`] every activation uses. `export_shell` is the
    /// export shell the export reads, if the deployment carries one
    /// ([`Workspace::export_shell`]), and `offer` is what the workspace
    /// offers ([`Workspace::offer`]).
    ///
    /// The `Arc` is not `Send`/`Sync` on wasm32, for the reason the site
    /// build's constructor gives.
    #[cfg(feature = "block-dev")]
    pub fn new(
        control: Arc<dyn WorkspaceControl>,
        bypass: BypassRules,
        export_shell: Option<Arc<dyn ShellSource>>,
        offer: Offer,
    ) -> Arc<Self> {
        Arc::new(Self {
            control: control.clone(),
            bypass,
            activation: activation::ActivationQueue::new(),
            workspace_manifest: futures::lock::Mutex::new(()),
            maintenance: futures::lock::Mutex::new(()),
            reading: retention::Reading::default(),
            workspace: Workspace {
                control,
                offer,
                export_shell,
                compile: futures::lock::Mutex::new(()),
                saved: std::sync::Mutex::default(),
                login_check: Default::default(),
            },
        })
    }
}

/// The browser development sandbox's block (`impresspress/dev`).
///
/// Only the workspace reads the shared state (to dispatch, and to declare
/// and check what it offers), so a build without `block-dev` has no field.
/// Each build has one form, and it is the form that build's runtime
/// registers — a `block-dev` build always routes `/b/dev`
/// ([`WORKSPACE_ROUTES`]), and a build without it never does.
#[cfg_attr(not(feature = "block-dev"), derive(Default))]
pub struct DevBlock {
    /// The shared state the workspace's handlers serve.
    #[cfg(feature = "block-dev")]
    shared: Arc<DevShared>,
}

impl DevBlock {
    /// The sandbox with its workspace half: the runtime routes
    /// [`ROUTE_PREFIX`], so the endpoints [`Block::info`] declares are real
    /// and `/b/dev` is where an admin goes to reach them.
    #[cfg(feature = "block-dev")]
    pub fn new(shared: Arc<DevShared>) -> Self {
        Self { shared }
    }

    /// The runtime half alone — **an exported site**.
    ///
    /// Registered for its migrations, its ledger and its seed import, with no
    /// `/b/dev` route (design amendment 23). It declares no endpoint and no
    /// `admin_url`: declaring them anyway would publish a dozen 404s in the
    /// exported site's `/openapi.json` and put an "Open" link to a page that
    /// does not exist on its admin's own blocks page.
    ///
    /// Takes nothing: the shared state the host built is the host's to hold
    /// (the activation queue and the boot run on it), and nothing this block
    /// does without a route reads it.
    #[cfg(not(feature = "block-dev"))]
    pub fn new() -> Self {
        Self {}
    }
}

#[wafer_block::wafer_async_trait]
impl Block for DevBlock {
    fn info(&self) -> BlockInfo {
        // The half that is true in both builds: the block exists, it owns
        // these tables, and its migrations ran. An exported site's ledger is
        // as real as a workspace's.
        let base = BlockInfo::new(BLOCK_NAME, "0.1.0", "http-handler@v1", SUMMARY)
            .instance_mode(InstanceMode::Singleton)
            .requires(vec![
                "wafer-run/database".into(),
                "wafer-run/storage".into(),
                "wafer-run/config".into(),
                "wafer-run/crypto".into(),
                // The styles and scripts of its public pages.
                "impresspress/system".into(),
            ])
            // Advisory table list — the schema itself lives solely in
            // `migrations/001_dev_schema.{sqlite,postgres}.sql`.
            .collections(vec![
                CollectionSchema::new(repo::generations::TABLE),
                CollectionSchema::new(repo::builds::TABLE),
                CollectionSchema::new(repo::runtime_state::TABLE),
            ])
            .category(wafer_run::BlockCategory::Feature)
            // The sandbox is registered only where it is meant to exist; a
            // deployment turns it off by not building it, not by an admin
            // toggle that would leave a half-live control plane behind.
            .can_disable(false);

        // The half that depends on a route existing, which only the
        // workspace build has. A build without `block-dev` has no route table
        // to declare it from, and an exported site none of it.
        // It declares what it answers: a row the sandbox does not offer would
        // be a 404 in `/openapi.json`.
        #[cfg(feature = "block-dev")]
        let base = {
            let offer = self.shared.workspace.offer;
            let served = ROUTES.iter().filter(|row| offer.serves(row.handler));
            // As the page that reads them.
            let config_keys = match offer.serves(Route::Online) {
                true => online::config_vars(),
                false => Vec::new(),
            };
            base.endpoints(endpoint_match::declare(served))
                .config_keys(config_keys)
                .admin_url(ROUTE_PREFIX)
        };
        base
    }

    #[cfg(feature = "block-dev")]
    async fn handle(
        &self,
        ctx: &dyn Context,
        mut msg: Message,
        input: InputStream,
    ) -> OutputStream {
        let shared = &self.shared;
        let route = endpoint_match::dispatch(&mut msg, ROUTES)
            .filter(|route| shared.workspace.offer.serves(*route));
        let Some(route) = route else {
            return no_store_error(wafer_run::ErrorCode::NotFound, "endpoint not found");
        };
        // Every route but `Enter` and `BarScript` is `RouteAccess::Admin` at
        // the router; handlers do not re-check the caller's role.
        match route {
            Route::Page => page::handle(ctx, shared, &msg).await,
            Route::Enter => enter::handle(ctx, shared.workspace.offer, &msg).await,
            Route::PageScript => page::handle_script(shared, &msg),
            Route::PageStylesheet => page::handle_stylesheet(&msg),
            Route::PageCompilerAdapter => page::handle_compiler_adapter(&msg),
            Route::BarScript => page::handle_bar_script(&msg),
            Route::Messages => messages::handle(ctx, &msg).await,
            Route::MessagesScript => page::handle_messages_script(&msg),
            Route::Online => online::handle(ctx, shared, &msg).await,
            Route::Module => page::handle_module(&msg),
            Route::Open => open::handle(ctx, &msg).await,
            Route::OpenScript => page::handle_open_script(&msg),
            Route::Change => change::handle(ctx, &msg).await,
            Route::ApiStatus => status::handle(ctx, shared).await,
            Route::ApiFilesList => files::handle_list(ctx, shared, &msg).await,
            Route::ApiFilesRead => files::handle_read(ctx, shared, input).await,
            Route::ApiFilesWrite => files::handle_write(ctx, shared, input).await,
            Route::ApiFilesWriteBatch => files::handle_write_batch(ctx, shared, input).await,
            Route::ApiFilesDelete => files::handle_delete(ctx, shared, input).await,
            Route::ApiGenerations => generations_api::handle_list(ctx, &msg).await,
            Route::ApiGenerationDetail => generations_api::handle_detail(ctx, &msg).await,
            Route::ApiGenerationRollback => {
                generations_api::handle_rollback(ctx, shared, &msg).await
            }
            Route::ApiBuildStage => blocks_api::handle_stage(ctx, shared, input).await,
            Route::ApiBlockCreate => scaffold::handle_create(ctx, shared, input).await,
            Route::ApiBlockRemove => blocks_api::handle_remove(ctx, shared, &msg).await,
            Route::ApiReference => scaffold::handle_reference(ctx, shared).await,
            Route::ApiGuest => scaffold::handle_guest(ctx).await,
            Route::ApiToolsJson => tools::handle(ctx, shared).await,
            Route::ApiExportManifest => export::handle_manifest(ctx, shared).await,
            Route::ApiExport => export::handle_export(ctx, shared).await,
            Route::ApiExportForm => export::handle_form(ctx, shared).await,
            Route::ApiExportWithChoice => {
                export::handle_export_with_choice(ctx, shared, input).await
            }
            Route::ApiPlaces => places::handle(ctx, shared).await,
            Route::ApiProject => project::handle_read(ctx).await,
            Route::ApiProjectWentOnline => project::handle_went_online(ctx, input).await,
            Route::ApiSiteFile => replace::handle_file(ctx, shared, &msg, input).await,
            Route::ApiSiteReplace => replace::handle(ctx, shared, input).await,
        }
    }

    /// A build without `block-dev` — an exported site — has no HTTP surface
    /// at all: no dispatch table, no handler, no route registered for it.
    /// Anything that reaches the block anyway is answered as a route that
    /// does not exist. A `Public` row of the workspace's `ROUTES`, the entry
    /// page, hands out a session; on a site build that page is not one stray
    /// route registration away from existing, because its code is not there.
    #[cfg(not(feature = "block-dev"))]
    async fn handle(&self, _ctx: &dyn Context, _msg: Message, _input: InputStream) -> OutputStream {
        no_store_error(wafer_run::ErrorCode::NotFound, "endpoint not found")
    }

    async fn lifecycle(&self, ctx: &dyn Context, event: LifecycleEvent) -> Result<(), WaferError> {
        let started =
            crate::migration_helper::lifecycle_init(ctx, &event, &migrations::MIGRATIONS).await?;
        #[cfg(feature = "block-dev")]
        if started.is_some() {
            tools::log_selection_refusals(self.shared.workspace.offer, ctx.registered_blocks());
        }
        #[cfg(not(feature = "block-dev"))]
        let _ = started;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        control::{RouteAccessKind, ValidationStage},
        repo::{
            builds::BuildStatus,
            generations::{GenerationCause, GenerationStatus},
            runtime_state::ActivationPhase,
        },
        *,
    };

    // Every closed enum below must round-trip through `as_str` / `parse`,
    // **and** `as_str` must be the same spelling serde uses.
    //
    // The two halves are the point: `as_str` is what the SQL `CHECK`
    // constraints and the stored columns see, serde is what the HTTP
    // contracts and the generation manifest see. A value with two spellings
    // is exactly the implicit mapping layer this repo forbids, and it would
    // stay invisible until a stored row failed to load or a manifest failed
    // to match.

    #[test]
    fn activation_phase_spellings_agree() {
        for phase in [
            ActivationPhase::Idle,
            ActivationPhase::Validating,
            ActivationPhase::BuildingRuntime,
            ActivationPhase::Publishing,
            ActivationPhase::Active,
            ActivationPhase::Failed,
        ] {
            assert_eq!(ActivationPhase::parse(phase.as_str()), Some(phase));
            assert_eq!(
                serde_json::to_value(phase).expect("serialize"),
                serde_json::json!(phase.as_str()),
            );
        }
        assert_eq!(ActivationPhase::parse("Idle"), None);
        assert_eq!(ActivationPhase::parse(""), None);
    }

    #[test]
    fn generation_status_spellings_agree() {
        for status in [
            GenerationStatus::Staged,
            GenerationStatus::Validating,
            GenerationStatus::Activating,
            GenerationStatus::Active,
            GenerationStatus::Failed,
            GenerationStatus::Superseded,
        ] {
            assert_eq!(GenerationStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                serde_json::to_value(status).expect("serialize"),
                serde_json::json!(status.as_str()),
            );
        }
        assert_eq!(GenerationStatus::parse("archived"), None);
    }

    #[test]
    fn generation_cause_spellings_agree_and_classify_rebuilds() {
        for cause in [
            GenerationCause::SiteWrite,
            GenerationCause::SiteDelete,
            GenerationCause::BlockCompile,
            GenerationCause::BlockRemove,
            GenerationCause::Rollback,
            GenerationCause::Seed,
        ] {
            assert_eq!(GenerationCause::parse(cause.as_str()), Some(cause));
            assert_eq!(
                serde_json::to_value(cause).expect("serialize"),
                serde_json::json!(cause.as_str()),
            );
        }
        // Site edits republish without touching the runtime (design §7.2);
        // everything else changes the block set.
        assert!(!GenerationCause::SiteWrite.rebuilds_runtime());
        assert!(!GenerationCause::SiteDelete.rebuilds_runtime());
        assert!(GenerationCause::BlockCompile.rebuilds_runtime());
        assert!(GenerationCause::BlockRemove.rebuilds_runtime());
        assert!(GenerationCause::Rollback.rebuilds_runtime());
        assert!(GenerationCause::Seed.rebuilds_runtime());
    }

    #[test]
    fn build_status_and_validation_stage_spellings_agree() {
        for status in [
            BuildStatus::Staged,
            BuildStatus::Valid,
            BuildStatus::Invalid,
        ] {
            assert_eq!(BuildStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                serde_json::to_value(status).expect("serialize"),
                serde_json::json!(status.as_str()),
            );
        }
        for stage in [
            ValidationStage::Load,
            ValidationStage::Info,
            ValidationStage::Init,
            ValidationStage::Start,
            ValidationStage::Probe,
        ] {
            assert_eq!(ValidationStage::parse(stage.as_str()), Some(stage));
            assert_eq!(
                serde_json::to_value(stage).expect("serialize"),
                serde_json::json!(stage.as_str()),
            );
        }
    }

    #[test]
    fn route_access_kind_matches_the_manifest_spelling_and_the_router_tier() {
        // Design §11.3 writes `"access": "Public"` — PascalCase, unlike the
        // snake_case status/cause columns. Pin it: a rename would silently
        // invalidate every stored manifest.
        for (kind, spelling, tier) in [
            (
                RouteAccessKind::Public,
                "Public",
                crate::routing::RouteAccess::Public,
            ),
            (
                RouteAccessKind::Authenticated,
                "Authenticated",
                crate::routing::RouteAccess::Authenticated,
            ),
            (
                RouteAccessKind::Admin,
                "Admin",
                crate::routing::RouteAccess::Admin,
            ),
        ] {
            assert_eq!(kind.as_str(), spelling);
            assert_eq!(RouteAccessKind::parse(spelling), Some(kind));
            assert_eq!(
                serde_json::to_value(kind).expect("serialize"),
                serde_json::json!(spelling),
            );
            assert_eq!(kind.to_route_access(), tier);
        }
    }

    #[test]
    fn wrap_grants_cover_the_published_site_and_the_data_snapshot_allowlist() {
        let grants = wrap_grants();
        let site_grant = &grants[0];
        assert_eq!(site_grant.grantee, BLOCK_NAME);
        assert_eq!(site_grant.resource, "wafer-run/web/site/*");
        assert_eq!(site_grant.write, wafer_block::GrantWrite::Full);
        // Typed to Storage: an untyped grant would also admit a database
        // collection or config key that happened to match the pattern.
        assert_eq!(
            site_grant.resource_type,
            Some(wafer_run::ResourceType::Storage)
        );

        // Every other grant is one exact, `Db`-typed, read-write entry per
        // `TABLE_ALLOWLIST` table — never a `{org}__{block}__*` prefix, which
        // would also admit a table `TABLE_EXCLUDED` deliberately keeps this
        // block off, and never untyped, which would also admit a Config key
        // or Vector collection that happened to share the name.
        let db_grants = &grants[1..];
        assert_eq!(db_grants.len(), data_snapshot::TABLE_ALLOWLIST.len());
        for grant in db_grants {
            assert_eq!(grant.grantee, BLOCK_NAME);
            assert_eq!(grant.write, wafer_block::GrantWrite::Full);
            assert_eq!(grant.resource_type, Some(wafer_run::ResourceType::Db));
            assert!(
                !grant.resource.ends_with('*'),
                "{:?} is a prefix grant, not an exact table name",
                grant.resource
            );
            assert!(
                data_snapshot::TABLE_ALLOWLIST
                    .iter()
                    .any(|(table, _)| *table == grant.resource),
                "{:?} is not on TABLE_ALLOWLIST",
                grant.resource
            );
        }
    }

    /// `info().endpoints` is generated from `ROUTES`; nothing else declares
    /// an endpoint for this block. Nearly every row and every declaration is
    /// `Admin`, so the summary is compared too: it is what proves the rows
    /// carry the declaration rather than merely matching it.
    #[cfg(feature = "block-dev")]
    #[test]
    fn info_endpoints_come_from_the_table() {
        use wafer_run::Block as _;

        for offer in Offer::ALL {
            let control = test_support::FakeControl::new();
            let declared = DevBlock::new(test_support::fake_shared(control, offer))
                .info()
                .endpoints;
            let rows: Vec<_> = ROUTES
                .iter()
                .filter(|row| offer.serves(row.handler))
                .collect();
            assert_eq!(declared.len(), rows.len(), "{offer:?}");
            for (ep, row) in declared.iter().zip(rows) {
                assert_eq!(ep.method, row.method, "{}", row.template);
                assert_eq!(ep.path, row.template);
                assert_eq!(ep.auth, row.auth, "{}", row.template);
                assert_eq!(ep.summary, row.summary, "{}", row.template);
            }
        }
    }

    /// Exactly two rows are reachable without a session: the entry page, and
    /// the script the site's pages ask for. Another `Public` row would be an
    /// unauthenticated door into the control plane, so they are named here
    /// rather than left to review.
    #[cfg(feature = "block-dev")]
    #[test]
    fn the_entry_page_and_the_bars_script_are_the_only_public_rows() {
        let public: Vec<&str> = ROUTES
            .iter()
            .filter(|row| row.auth != wafer_run::AuthLevel::Admin)
            .map(|row| row.template)
            .collect();
        assert_eq!(public, [ENTER_PATH, site_frame::BAR_SCRIPT_PATH]);
        // And the router is handed their paths before the `Admin` prefix that
        // would otherwise claim them (first match wins).
        let registered: Vec<&str> = WORKSPACE_ROUTES.iter().map(|(path, _)| *path).collect();
        assert_eq!(
            registered,
            [
                ENTER_PATH,
                site_frame::BAR_SCRIPT_PATH,
                messages::PATH,
                online::PATH,
                open::PATH,
                change::PATH,
                ROUTE_PREFIX
            ]
        );
        for path in public {
            assert!(path.starts_with(ROUTE_PREFIX), "{path}");
        }
    }

    #[cfg(feature = "block-dev")]
    #[tokio::test]
    async fn every_response_the_block_builds_is_no_store() {
        let buf = no_store()
            .json(&serde_json::json!({}))
            .collect_buffered()
            .await
            .expect("respond");
        assert_eq!(
            wafer_run::MetaGet::get(&buf.meta, "resp.header.Cache-Control"),
            Some("no-store"),
        );
    }
}
