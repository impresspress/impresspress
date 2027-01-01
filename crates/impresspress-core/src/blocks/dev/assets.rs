//! The `/b/dev` page's own static assets — its script, its stylesheet and the
//! compiler adapter that script imports — the scripts of the pages with a site's
//! messages, about going online, for opening a zip and for changing a site that
//! is online, and the script of the bar over a site of pages.
//!
//! They live with the block rather than in [`crate::ui::assets`] because they
//! are the sandbox's, not the admin chrome's: a build without `block-dev`
//! must not carry them, and a page other than `/b/dev` has no use for any of
//! them. That is also why they are served from `/b/dev/static/*` at the
//! block's own `Admin` tier instead of the public, content-hashed
//! `/b/static/*` bundle.
//!
//! The bar's script is the exception to the tier and to nothing else. The
//! pages of the site ask for it, and whoever looks at those has not signed in.
//! It stays out of the bundle because its address has to be the same in every
//! build: a browser can hold a page that names it for longer than a build
//! lasts.
//!
//! Only the first half of that generalises, and two blocks deliberately took
//! only the first half: `blocks::llm::assets` and `blocks::files::assets`
//! (named in prose, not as intra-doc links, because neither module exists on
//! a build without its own `block-*` feature) declare their own files the way
//! this module does, but keep serving them from the shared, content-hashed
//! `/b/static/*` manifest. Their assets are public page assets rather than
//! `Admin`-tier ones, and the manifest is what lets an `embed-assets`-off
//! build stream them from object storage instead of compiling them in. So
//! "assets live with their block" is the rule; "and the block serves them
//! itself" is this module's own consequence of being `Admin`-gated, not part
//! of it. Both of those module headers say the same thing from their side.

use std::sync::{LazyLock, OnceLock};

use super::{change, online, Offer};

/// The workspace page's script, authored as a TAIL: no IIFE, no
/// `'use strict'`, exactly like `ui/assets/webmcp.js`. It is only ever served
/// through [`dev_js`], which composes it with the shared `webmcp-core.js`
/// fragment — reading this file on its own, a top-level `return` or a call to
/// `toolOptions` looks unbound; it is not, because the composition below is
/// the only form in which the bytes exist on the wire.
const DEV_JS_TAIL: &str = include_str!("assets/dev.js");

/// The module imports [`dev_js`] emits ahead of the IIFE, in a sandbox that
/// compiles blocks ([`Offer::compiles`]). One that does not serves no adapter,
/// and a module whose import is a 404 does not run at all, so there the
/// script has no imports. It asks the host for a toolchain only where it was
/// given the adapter.
///
/// `import` declarations may only stand at a module's top level, so they
/// cannot be written inside the tail — the tail is a function body once the
/// wrapper closes around it. Keeping them here also keeps the fact that
/// `/b/dev/static/dev.js` is a MODULE in one place: this constant, the
/// [`crate::ui::assets::compose_webmcp_module`] call below, and the
/// `type="module"` on the page's script tag are the three halves of that
/// single decision, and a test in `tests/dev_page.rs` pins them together.
///
/// A static import rather than a `import()` at first use: the adapter is part
/// of this page's contract, not an optional extra, so a build that shipped a
/// broken one should fail when the workspace loads — where the failure is
/// visible and attributable — rather than the first time somebody presses
/// Compile.
const DEV_JS_IMPORTS: &str =
    "import { BrowserRustCompiler } from '/b/dev/static/compiler-adapter.js';";

/// The workspace page's stylesheet.
const DEV_CSS: &str = include_str!("assets/dev.css");

/// The page half of the compiler protocol: a standalone ES module exporting
/// `BrowserRustCompiler`.
///
/// Served as-is — it is not a WebMCP tail and composes with nothing. It is a
/// module because the worker it creates is a module worker and because a
/// class sealed inside `dev.js`'s IIFE could not be driven by a test; see the
/// file's own header for the rest of the reasoning.
const COMPILER_ADAPTER_JS: &str = include_str!("assets/compiler-adapter.js");

/// The bar at the end of a site's pages ([`super::site_frame`]): a classic
/// script, served as it is.
const BAR_JS: &str = include_str!("assets/bar.js");

/// The script of the page with a site's messages ([`super::messages`]): a
/// classic script, served as it is.
const MESSAGES_JS: &str = include_str!("assets/messages.js");

/// The script of the page about going online ([`super::online`]): a module,
/// served as it is, like the ones it imports.
pub(super) const ONLINE_JS: &str = include_str!("assets/online.js");

/// The script of the page that opens a zip ([`super::open`]): a module, served
/// as it is. It imports two of [`MODULES`].
const OPEN_JS: &str = include_str!("assets/open.js");

/// The scripts of the pages about going online and that take a site which is
/// online ([`super::change`]), and the modules that they import, by the address
/// of each. Those that read a zip and take pages are the site block's too.
const MODULES: [(&str, &str); 7] = [
    (online::SCRIPT_PATH, ONLINE_JS),
    (
        online::ADDRESS_SCRIPT_PATH,
        include_str!("assets/address.js"),
    ),
    (
        online::HANDOVER_SCRIPT_PATH,
        include_str!("assets/handover.js"),
    ),
    (
        online::UNZIP_SCRIPT_PATH,
        include_str!("../../ui/assets/unzip.js"),
    ),
    (change::SCRIPT_PATH, include_str!("assets/change.js")),
    (
        change::REPLACE_SCRIPT_PATH,
        include_str!("assets/replace.js"),
    ),
    (
        change::INCOMING_SCRIPT_PATH,
        include_str!("../../ui/assets/incoming.js"),
    ),
];

/// A composed `dev.js` with its content hash.
struct Script {
    source: String,
    hash: String,
}

impl Script {
    fn with_imports(imports: &'static str) -> Self {
        let source = crate::ui::assets::compose_webmcp_module(imports, DEV_JS_TAIL);
        let hash = crate::ui::assets::short_hash(source.as_bytes());
        Self { source, hash }
    }
}

/// The `dev.js` of a sandbox that offers `offer`. Cached, so repeat requests
/// neither compose nor hash it again.
fn script(offer: Offer) -> &'static Script {
    static WITH_THE_ADAPTER: LazyLock<Script> =
        LazyLock::new(|| Script::with_imports(DEV_JS_IMPORTS));
    static WITHOUT: LazyLock<Script> = LazyLock::new(|| Script::with_imports(""));
    if offer.compiles() {
        &WITH_THE_ADAPTER
    } else {
        &WITHOUT
    }
}

/// The composed `/b/dev/static/dev.js`: the module imports, where there are
/// any, then `webmcp-core.js` plus [`DEV_JS_TAIL`] inside one IIFE.
///
/// Composed through [`crate::ui::assets::compose_webmcp_module`] — the module
/// sibling of the function `webmcp_js()` uses — so both WebMCP scripts this
/// crate serves are wrapped identically inside the IIFE and
/// `buildRequest`/`toolOptions` behave the same in each.
pub fn dev_js(offer: Offer) -> &'static str {
    &script(offer).source
}

/// The `/b/dev/static/dev.css` stylesheet.
pub fn dev_css() -> &'static str {
    DEV_CSS
}

/// Short content hash of [`dev_js`], for `page.rs::asset`'s `ETag`, so a
/// rebuilt binary with different script bytes — or a bundle with another
/// offer at the same address — invalidates a repeat visitor's
/// cached copy instead of serving a `304` for content that changed.
///
/// Hashed here rather than read off a manifest entry because these assets are
/// deliberately block-local: they are served from `/b/dev/static/*` at this
/// block's own `Admin` tier, never from the public `/b/static/` bundle, so
/// there is no manifest entry to read. `ui::assets::short_hash` is the same
/// projection `build.rs` applies to manifest assets, so a hash means the same
/// thing on both sides.
pub fn dev_js_hash(offer: Offer) -> &'static str {
    &script(offer).hash
}

/// Short content hash of [`dev_css`], for `page.rs::asset`'s `ETag`.
pub fn dev_css_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| crate::ui::assets::short_hash(dev_css().as_bytes()))
}

/// The `/b/dev/static/compiler-adapter.js` module.
pub fn compiler_adapter_js() -> &'static str {
    COMPILER_ADAPTER_JS
}

/// Short content hash of [`compiler_adapter_js`], for `page.rs::asset`'s
/// `ETag`.
pub fn compiler_adapter_js_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| crate::ui::assets::short_hash(compiler_adapter_js().as_bytes()))
}

/// The [`super::site_frame::BAR_SCRIPT_PATH`] script.
pub fn bar_js() -> &'static str {
    BAR_JS
}

/// Short content hash of [`bar_js`], for `page.rs::asset`'s `ETag`.
pub fn bar_js_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| crate::ui::assets::short_hash(bar_js().as_bytes()))
}

/// The [`super::messages::SCRIPT_PATH`] script.
pub fn messages_js() -> &'static str {
    MESSAGES_JS
}

/// Short content hash of [`messages_js`], for `page.rs::asset`'s `ETag`.
pub fn messages_js_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| crate::ui::assets::short_hash(messages_js().as_bytes()))
}

/// The [`super::open::SCRIPT_PATH`] script.
pub fn open_js() -> &'static str {
    OPEN_JS
}

/// Short content hash of [`open_js`], for `page.rs::asset`'s `ETag`.
pub fn open_js_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| crate::ui::assets::short_hash(open_js().as_bytes()))
}

/// The one of [`MODULES`] at `path`, with its content hash.
pub fn module(path: &str) -> Option<(&'static str, &'static str)> {
    static HASHES: LazyLock<[String; MODULES.len()]> = LazyLock::new(|| {
        MODULES.map(|(_, source)| crate::ui::assets::short_hash(source.as_bytes()))
    });
    let at = MODULES.iter().position(|(its, _)| *its == path)?;
    Some((MODULES[at].1, HASHES[at].as_str()))
}
