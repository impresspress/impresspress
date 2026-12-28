//! Embedded static assets — CSS and JS.
//!
//! Asset URLs include a content hash for cache busting:
//! `/b/static/app-{hash}.css` and `/b/static/htmx-{hash}.min.js`

use std::sync::OnceLock;

use crate::routing::STATIC_PREFIX;

include!(concat!(env!("OUT_DIR"), "/asset_manifest.rs"));

/// Look up a manifest entry by logical key. Panics on an unknown key: every
/// call site passes a literal that `build.rs` also knows, so a miss is a build
/// mismatch, not a runtime condition.
pub fn entry(logical: &str) -> &'static AssetEntry {
    ASSETS
        .iter()
        .find(|e| e.logical == logical)
        .unwrap_or_else(|| panic!("asset not in manifest: {logical}"))
}

/// Where assets are fetched from when no explicit base is configured.
/// Version-pinned so publishing a new release never breaks a deployment
/// still running an older one.
pub const DEFAULT_CDN_BASE_TEMPLATE: &str = concat!(
    "https://cdn.impresspress.org/ui/v",
    env!("CARGO_PKG_VERSION"),
    "/"
);

/// Worker var / process env var name resolved by [`base_url`]. Shared
/// single source of truth between the writer (the CLI's `wrangler.toml`
/// generator — `impresspress::cli::helpers::cloudflare::wrangler`) and every
/// reader, so the name can never drift out from under either side.
pub const ASSET_BASE_URL_VAR: &str = "IMPRESSPRESS_ASSET_BASE_URL";

/// Platform-pushed override for [`base_url`], for adapters that cannot rely
/// on `std::env` to see [`ASSET_BASE_URL_VAR`]. Cloudflare Workers stub
/// `std::env` to always-empty on `wasm32-unknown-unknown` — the only channel
/// that carries a Worker `[vars]` entry into Rust is `worker::Env::var`, which
/// requires a live per-request `Env` handle `base_url()` doesn't have. The
/// Cloudflare adapter (`impresspress-cloudflare::run_with_config`) reads the
/// var itself and calls this once per isolate, before dispatching any
/// request, so by the time a page render calls `base_url()` the value is
/// already resolved. Native targets never call this: `std::env::var` already
/// reads the real process environment there.
static BASE_URL_OVERRIDE: OnceLock<Option<String>> = OnceLock::new();

/// Register the platform override described on [`BASE_URL_OVERRIDE`]. Must
/// be called, if at all, before the first call to [`base_url`] — `base_url`
/// caches its resolved value forever after its first call. Idempotent: later
/// calls are silently ignored rather than panicking, because a Cloudflare
/// isolate can build the runtime more than once per isolate lifetime (e.g.
/// the `/_deploy/init` funnel always builds a fresh runtime); every call in
/// a given isolate reads the same fixed Worker var, so only the first one
/// needs to land.
pub fn set_base_url_override(value: Option<String>) {
    let _ = BASE_URL_OVERRIDE.set(value);
}

/// Resolve the asset base URL once.
///
/// 1. `IMPRESSPRESS_ASSET_BASE_URL` (infrastructure config — `IMPRESSPRESS_*`,
///    no `__`, never stored in the DB) wins outright. The deployer sets this
///    when assets live somewhere other than this origin. Read via
///    [`BASE_URL_OVERRIDE`] when a platform adapter pushed one in, otherwise
///    via `std::env::var` directly (the native target's real channel).
/// 2. Otherwise `/b/static/`, served by the system block — from memory when
///    `embed-assets` is on, streamed from R2 when it is off.
///
/// Whether R2 is configured is deploy-time knowledge, so the CLI writes that
/// decision into the env var rather than the runtime sniffing for a backend.
pub fn base_url() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        let from_override = BASE_URL_OVERRIDE.get().cloned().flatten();
        let resolved = from_override.or_else(|| std::env::var(ASSET_BASE_URL_VAR).ok());
        match resolved {
            Some(v) if !v.trim().is_empty() => {
                let v = v.trim().to_string();
                if v.ends_with('/') {
                    v
                } else {
                    format!("{v}/")
                }
            }
            _ => STATIC_PREFIX.to_string(),
        }
    })
}

/// Full URL for a logical asset key, e.g. `url("app.css")`.
pub fn url(logical: &str) -> String {
    format!("{}{}", base_url(), entry(logical).filename)
}

/// The single embed point for every asset's bytes.
///
/// Two halves, because assets have two owners. [`shared_bytes`] below carries
/// everything the shared chrome owns — one `include_*!` per file, exactly as
/// before. Everything else is a *block's* asset, and its bytes are declared
/// by that block ([`crate::blocks::static_asset_bytes`]), so this module names
/// no block and carries no `block-*` feature gate of its own: adding an asset
/// to the LLM block is a change inside `blocks/llm/`, not a new arm here.
///
/// The manifest stays one list either way (`build.rs` hashes every file on
/// disk regardless of features), so `url()` and `/b/static/{filename}` behave
/// identically whichever half owns the bytes.
#[cfg(feature = "embed-assets")]
pub fn bytes(logical: &str) -> Option<&'static [u8]> {
    shared_bytes(logical).or_else(|| crate::blocks::static_asset_bytes(logical))
}

/// Bytes for the assets the shared chrome itself owns.
///
/// Each arm is either the asset's own `include_str!`/`include_bytes!` literal
/// or (for `app.css`) delegates to `css()`, itself an `include_str!` of the
/// `build.rs`-assembled bundle — either way, exactly one `include_*!` per
/// source file, so asset content has one source-level truth.
#[cfg(feature = "embed-assets")]
fn shared_bytes(logical: &str) -> Option<&'static [u8]> {
    Some(match logical {
        "app.css" => css().as_bytes(),
        // htmx 2.x minified JS.
        "htmx.min.js" => include_str!("assets/htmx.min.js").as_bytes(),
        // The shared chrome's own behaviour — command palette, mobile
        // drawer, toasts, modals — in one file. See `chrome_js`.
        "chrome.js" => chrome_js().as_bytes(),
        // The COMPOSED WebMCP script, assembled by `build.rs` from
        // `webmcp-core.js` and `webmcp.js` — see `webmcp_js`.
        "webmcp.js" => webmcp_js().as_bytes(),
        // Itim font binaries, sourced from `impresspress/site-kit`'s
        // `/fonts/` mirror and committed here so every impresspress
        // deployment ships its own glyphs (no cross-origin runtime
        // dependency, no `https://impresspress.org/fonts/` 404).
        "itim-latin.woff2" => include_bytes!("assets/fonts/itim-latin.woff2"),
        "itim-latin-ext.woff2" => include_bytes!("assets/fonts/itim-latin-ext.woff2"),
        // Square Impresspress mark used as the sidebar/login icon. Bundled
        // locally so the admin renders correctly without internet (the
        // previous default pointed at `https://impresspress.org/images/logo.png`
        // which 404s offline). The clay character impresspress.org shows,
        // Lanczos-downscaled to 32x32 from the 1254px master,
        // `brand/clay/logo-mark.png` in the `impresspress/site` repo, by
        // `scripts/brand/make-clay-mark.py` (which makes every file of the
        // mark: these two, `favicon.ico`, and the web manifest's icons). It is
        // painted, anti-aliased art, so it scales smoothly like any image;
        // the 32/64 pair exists for sharpness on 1x and 2x screens, not for a
        // whole-factor scaling contract.
        "impresspress-logo.png" => include_bytes!("assets/impresspress-logo.png"),
        // The same mark at 64x64, downscaled from the same master rather than
        // upscaled from the 32 -- served as the `2x` `srcset` candidate so a
        // high-DPI screen gets real detail.
        // There is no raster wordmark: brand text is rendered
        // as text next to the mark (the sidebar and `components::auth_panel`) -- the
        // old `impresspress-logo-long.png` wordmark was dark-ink artwork
        // illegible on the navy chrome and has been removed outright; rows
        // still pointing at it are repaired by `seed_defaults` via
        // `is_stale_builtin_asset_url`.
        "impresspress-logo-2x.png" => include_bytes!("assets/impresspress-logo-2x.png"),
        // Impresspress favicon — bundled so every deployment ships its own
        // `<link rel="icon">` target without depending on a per-deployment
        // external URL or the implicit browser fallback to `/favicon.ico`
        // (which 404s by default).
        "favicon.ico" => include_bytes!("assets/favicon.ico"),
        _ => return None,
    })
}

/// The built-in brand accent, as a hex literal for surfaces that can't use
/// CSS variables (email inline styles). Must match `--primary-color` in
/// `styles/tokens.css` — the `brand_accent_matches_tokens_css` test pins the
/// two together so they can't drift.
///
/// Kept at this branch's own value (not origin/main's `#f0480f`) — this is
/// the redesign's chosen accent, already wired through `tokens.css` and the
/// value-based contrast guard (`text_or_background_in_primary_danger_family_
/// meets_wcag_aa`); main's value was mid-fix on a documented WCAG-AA
/// shortfall this branch already resolved differently.
pub const BRAND_ACCENT_HEX: &str = "#fd3534";

/// Square logo URL with content hash, e.g. `/b/static/impresspress-logo-a1b2c3d4.png`.
pub fn logo_icon_url() -> String {
    url("impresspress-logo.png")
}

/// 2x square logo URL with content hash, e.g. `/b/static/impresspress-logo-2x-a1b2c3d4.png`.
/// Retina candidate for [`templates::brand_icon`]'s `srcset`, so a 2x screen
/// draws the 32px icon from 64 real pixels instead of upscaling the 32.
pub fn logo_icon_2x_url() -> String {
    url("impresspress-logo-2x.png")
}

/// Favicon URL with content hash, e.g. `/b/static/favicon-a1b2c3d4.ico`.
pub fn favicon_url() -> String {
    url("favicon.ico")
}

/// True when `value` points at this deployment's own `/b/static/` route but
/// names a file this build does not serve.
///
/// Every built-in asset URL carries a content hash, so changing the artwork
/// changes the URL. Those URLs are also *seeded into the database* as config
/// defaults (`LOGO_ICON_URL`, `FAVICON_URL`, historically `LOGO_URL`), which
/// means an upgrade that touches an asset leaves every existing deployment
/// pointing at a hash that 404s — a broken image on every page showing the
/// brand. `seed_defaults` uses this to repair those rows back to the current
/// default.
///
/// The manifest is the oracle rather than a per-asset prefix list: a URL
/// under our own static route naming a file we do not serve is dead by
/// definition, whatever asset it once referred to. Scoped to `STATIC_PREFIX`,
/// so an operator's white-labelled URL — any absolute URL, or a CDN base,
/// which is version-pinned and therefore never goes stale — is never touched.
pub fn is_stale_builtin_asset_url(value: &str) -> bool {
    match value.strip_prefix(STATIC_PREFIX) {
        Some(filename) => !filename.is_empty() && !ASSETS.iter().any(|e| e.filename == filename),
        None => false,
    }
}

/// The assembled CSS bundle, built by `build.rs` from `CSS_ORDER`.
///
/// Gated on `embed-assets` like [`bytes`]: without it, this `include_str!`
/// would still compile the ~75 KB bundle into every binary that links this
/// crate (including a lean Cloudflare Worker), relying on the linker to
/// notice nothing calls it and garbage-collect it -- "very likely" GC'd is
/// exactly the gap a `#[cfg]` closes outright. See `bytes`'s doc for why
/// `embed-assets` is the feature that governs asset bytes at all.
#[cfg(feature = "embed-assets")]
pub fn css() -> &'static str {
    include_str!(concat!(env!("OUT_DIR"), "/app.css"))
}

/// CSS URL with content hash, e.g. `/b/static/app-a1b2c3d4.css`
pub fn css_url() -> String {
    url("app.css")
}

/// htmx JS URL with content hash, e.g. `/b/static/htmx-a1b2c3d4.min.js`
pub fn htmx_js_url() -> String {
    url("htmx.min.js")
}

/// WebMCP script URL with content hash, e.g. `/b/static/webmcp-a1b2c3d4.js`
pub fn webmcp_js_url() -> String {
    url("webmcp.js")
}

/// The composed WebMCP tool-registration script, served on every page.
///
/// Fetches the auth-filtered manifest at `/b/webmcp/manifest.json` and
/// registers each tool on every WebMCP registry the browser provides —
/// `navigator.modelContext` (Chrome) and `document.modelContext` (the Codex /
/// ChatGPT in-app browser) — through `webmcpRegistrar` in `webmcp-core.js`
/// (no-ops on browsers without WebMCP, and on insecure pages). On a
/// service-worker build the first fetch waits for the worker to take control
/// of the page (see `assets/webmcp.js`); `window.__impresspressWebmcp.refresh()`
/// re-fetches the manifest and swaps out whatever this script previously
/// registered.
///
/// `build.rs` composes it from `assets/webmcp-core.js` (the shared
/// `webmcpRegistrar`/`buildRequest`/`toolOptions` fragment) and `assets/webmcp.js` (the tail),
/// so this is one `include_str!` of a finished artifact rather than a runtime
/// `format!` — the same shape `css()` has, and for the same reason: the
/// manifest hash has to describe the bytes that are actually served, and
/// without `embed-assets` there are no runtime bytes to compose from.
///
/// UNGATED, unlike every other asset's bytes. This one is the deployment's
/// agent entry point: [`WEBMCP_JS_STABLE_PATH`] promises a URL that never
/// moves and always resolves, and a page that hardcodes it is by definition
/// one this pipeline does not render and cannot inject anything into. Making
/// those bytes conditional would make the promise conditional too — the
/// browser bundle and the sandbox's own generated shop both load exactly that
/// path, and a detached build would leave them with a script that never
/// arrives. Roughly 10 KB, against the ~326 KB the detachable set saves; the
/// content-hashed `/b/static/` copy stays detachable for rendered pages.
pub fn webmcp_js() -> &'static str {
    include_str!(concat!(env!("OUT_DIR"), "/webmcp.js"))
}

/// Short content hash of the composed WebMCP script.
///
/// Read straight off the manifest rather than hashed here, so the `ETag` at
/// [`WEBMCP_JS_STABLE_PATH`] and the hash embedded in [`webmcp_js_url`] are
/// the same string by construction and cannot drift. Ungated on purpose:
/// identity is manifest knowledge, so it still answers in a build that
/// carries no asset bytes at all.
pub fn webmcp_js_hash() -> &'static str {
    entry("webmcp.js").hash
}

/// Stable (non-content-hashed) path for the WebMCP script, served by
/// `pipeline.rs` at `GET /b/webmcp/webmcp.js` — right beside
/// `/b/webmcp/manifest.json`.
///
/// This is the path anything that is NOT server-rendered by this pipeline
/// hardcodes in a `<script>` tag: a page under `site/` (served by
/// `wafer-run/web`), an agent-written page, a user-built block. Those never
/// get `ui::layout`'s injection and have no way to discover the current
/// content hash, so they need one URL that never moves between deploys.
///
/// It resolves in every build configuration, by serving [`webmcp_js`]'s bytes
/// directly. A redirect to the content-hashed URL was tried instead, to keep
/// the bytes detachable, and it does not hold: the browser bundle serves this
/// pipeline's responses from inside a service worker, where a cross-route
/// redirect is one more thing that has to work before an agent's page gets
/// any tools at all. A path whose entire purpose is "hardcode me" must not
/// depend on the asset base being reachable.
pub const WEBMCP_JS_STABLE_PATH: &str = "/b/webmcp/webmcp.js";

/// The shared `buildRequest`/`toolOptions` fragment.
///
/// A fragment, not a script: no IIFE, no `'use strict'`. The classic script
/// is composed from it by `build.rs`; this runtime copy exists only for the
/// sandbox's module variant below, which cannot be a manifest asset because
/// it is served from the block's own `/b/dev/static/` tier. Gated with its
/// only caller so a build without the sandbox does not carry it.
#[cfg(feature = "block-dev")]
const WEBMCP_CORE: &str = include_str!("assets/webmcp-core.js");

/// Compose the shared core and a `tail` into an ES **module**.
///
/// `imports` is emitted verbatim ahead of the IIFE — the only place an
/// `import` declaration may stand, since it must be at a module's top level.
/// Everything after it is byte-identical to what `build.rs` produces for the
/// classic script: the same IIFE, the same `'use strict'`, the same core, the
/// same tail. The tail is therefore written once and reads the same whichever
/// wrapper it goes through; what changes is only that the bindings `imports`
/// introduces are in scope inside the closure.
///
/// Runtime rather than build-time because its caller's assets are block-local
/// by design (`blocks::dev::assets`): they are served from `/b/dev/static/*`
/// at the block's own `Admin` tier, never from the public content-hashed
/// manifest, and a build without `block-dev` must not carry them at all.
#[cfg(feature = "block-dev")]
pub(crate) fn compose_webmcp_module(imports: &'static str, tail: &'static str) -> String {
    format!("{imports}\n(function () {{\n  'use strict';\n{WEBMCP_CORE}\n{tail}\n}})();\n")
}

/// Short content hash (first 8 chars of hex SHA-256).
///
/// `pub(crate)` for `blocks::dev::assets`, which needs an `ETag` for its
/// block-local, stable-path assets and so has nothing in the manifest to read
/// a hash from. Manifest assets must NOT use this — their identity is
/// [`AssetEntry::hash`], fixed at build time. Same projection `build.rs`
/// applies, so a hash means the same thing on both sides of the build.
///
/// Gated with that caller: no manifest asset may use it, so a build without
/// the sandbox has nothing left to hash at runtime.
#[cfg(feature = "block-dev")]
pub(crate) fn short_hash(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(content);
    hash.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// The shared chrome's browser behaviour: command palette, mobile drawer,
/// toasts and modals, as one hashed `/b/static/chrome-{hash}.js`.
///
/// Was four Rust raw strings — `palette_js`, `drawer_js`, `toast_js`,
/// `modal_js` — inlined into the bottom of every rendered page, 196 lines
/// re-sent uncached on every request. They are now one file, concatenated in
/// exactly the order the page emitted them, loaded once and cached forever
/// (the filename carries a content hash, so a changed script is a changed
/// URL). See `assets/chrome.js`'s own header for the section order and for
/// why two of the four sections are deliberately not wrapped in an IIFE.
///
/// Gated on `embed-assets` like [`css`], and for the same reason: without it
/// these bytes are served from R2 or a CDN and must not be linked into the
/// binary at all.
#[cfg(feature = "embed-assets")]
pub fn chrome_js() -> &'static str {
    include_str!("assets/chrome.js")
}

/// Chrome JS URL with content hash, e.g. `/b/static/chrome-a1b2c3d4.js`.
pub fn chrome_js_url() -> String {
    url("chrome.js")
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "embed-assets")]
    #[test]
    fn toast_messages_are_rendered_as_text_not_html() {
        let js = super::chrome_js();
        assert!(
            !js.contains("innerHTML"),
            "toast content must not use an HTML sink"
        );
        assert!(js.contains("message.textContent"));
        assert!(js.contains("createElement(\"button\")"));
        assert!(js.contains("addEventListener(\"click\""));
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn brand_accent_matches_tokens_css() {
        // BRAND_ACCENT_HEX exists for CSS-var-less surfaces (emails). It must
        // stay byte-identical to the stylesheet's --primary-color default.
        assert!(
            super::css().contains(&format!("--primary-color: {}", super::BRAND_ACCENT_HEX)),
            "BRAND_ACCENT_HEX ({}) does not match --primary-color in tokens.css",
            super::BRAND_ACCENT_HEX
        );
    }

    /// PNG width/height from the IHDR chunk (big-endian u32 at bytes 16/20).
    #[cfg(feature = "embed-assets")]
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[1..4], b"PNG", "not a PNG");
        let be = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
        (be(16), be(20))
    }

    // `templates::brand_icon` draws the mark at 32px from the 32 file on a
    // 1x screen and the 64 file on a 2x one, so each file must be exactly
    // the size its `srcset` descriptor claims.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn logo_icon_png_is_32px() {
        assert_eq!(
            png_size(super::bytes("impresspress-logo.png").unwrap()),
            (32, 32)
        );
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn logo_icon_2x_png_is_64px() {
        assert_eq!(
            png_size(super::bytes("impresspress-logo-2x.png").unwrap()),
            (64, 64)
        );
    }

    #[test]
    fn logo_icon_2x_url_has_content_hash() {
        let url = super::logo_icon_2x_url();
        assert!(url.starts_with("/b/static/impresspress-logo-2x-"), "{url}");
        assert!(url.ends_with(".png"));
        let hash = url
            .trim_start_matches("/b/static/impresspress-logo-2x-")
            .trim_end_matches(".png");
        assert_eq!(hash.len(), 8, "expected 8-char short hash, got: {hash}");
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn favicon_ico_frames_are_16_32_48_at_native_size() {
        let ico = super::bytes("favicon.ico").unwrap();
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1, "ICO type");
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        let sizes: Vec<u8> = (0..count).map(|i| ico[6 + i * 16]).collect();
        assert_eq!(sizes, vec![16, 32, 48]);
        for (i, &size) in sizes.iter().enumerate() {
            let e = 6 + i * 16;
            let len =
                u32::from_le_bytes([ico[e + 8], ico[e + 9], ico[e + 10], ico[e + 11]]) as usize;
            let off =
                u32::from_le_bytes([ico[e + 12], ico[e + 13], ico[e + 14], ico[e + 15]]) as usize;
            let frame = &ico[off..off + len];
            assert_eq!(
                png_size(frame),
                (u32::from(size), u32::from(size)),
                "frame {i} is a 1:1 PNG"
            );
        }
    }

    #[test]
    fn stale_builtin_asset_url_matches_only_dead_local_assets() {
        // The URL this build actually serves is current, not stale.
        assert!(!super::is_stale_builtin_asset_url(&super::logo_icon_url()));
        assert!(!super::is_stale_builtin_asset_url(&super::favicon_url()));
        // A prior release's content hash under our own route is dead.
        assert!(super::is_stale_builtin_asset_url(
            "/b/static/impresspress-logo-5e884a3a.png"
        ));
        // The removed raster wordmark: route gone entirely.
        assert!(super::is_stale_builtin_asset_url(
            "/b/static/impresspress-logo-long-1f4c8ab2.png"
        ));
        // An operator's white-labelled artwork is their data.
        assert!(!super::is_stale_builtin_asset_url(
            "https://acme.example/wordmark.png"
        ));
        // Blank (the "no wordmark" default) and the bare route are not URLs
        // at a missing file.
        assert!(!super::is_stale_builtin_asset_url(""));
        assert!(!super::is_stale_builtin_asset_url("/b/static/"));
    }

    #[test]
    fn favicon_url_has_content_hash() {
        let url = super::favicon_url();
        assert!(url.starts_with("/b/static/favicon-"));
        assert!(url.ends_with(".ico"));
        let hash = url
            .trim_start_matches("/b/static/favicon-")
            .trim_end_matches(".ico");
        assert_eq!(hash.len(), 8, "expected 8-char short hash, got: {hash}");
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn tokens_include_new_scale() {
        let s = super::css();
        for tok in [
            "--text-base",
            "--text-2xl",
            "--space-12",
            "--surface-1",
            "--primary-button",
            "--focus-ring",
        ] {
            assert!(s.contains(tok), "missing token: {tok}");
        }
    }

    /// A focus ring drawn as the `--focus-ring` box-shadow is invisible in
    /// forced-colors mode (Windows High Contrast drops box-shadows), so every
    /// rule that draws one also carries the transparent outline that mode
    /// paints, and no `:focus-visible` rule removes the outline. Covers the
    /// shared bundle and every block-owned stylesheet (`all_stylesheets`).
    #[cfg(feature = "embed-assets")]
    #[test]
    fn every_box_shadow_focus_ring_keeps_a_forced_colors_outline() {
        let mut rings = 0;
        for (name, sheet) in all_stylesheets() {
            for (selector, body) in css_leaf_blocks(&sheet) {
                let decls: Vec<String> = body
                    .split(';')
                    .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect();
                let has = |d: &str| decls.iter().any(|x| x == d);
                if has("box-shadow: var(--focus-ring)")
                    || has("box-shadow: var(--focus-ring-inset)")
                {
                    rings += 1;
                    assert!(
                        has("outline: 2px solid transparent") && has("outline-offset: -2px"),
                        "{name}: `{selector}` draws a box-shadow focus ring with no transparent outline"
                    );
                }
                if selector.contains(":focus-visible") {
                    assert!(
                        !has("outline: none") && !has("outline: 0"),
                        "{name}: `{selector}` removes the focus outline"
                    );
                }
            }
        }
        assert!(
            rings >= 2,
            "expected the shared ring rule and dev.css's, found {rings}"
        );
    }

    /// A fold card's summary (`admin::pages::group_fold`) meets the edge of a
    /// flush card, which clips its overflow: an outer ring there was cut off
    /// on three sides, so the summary's ring is drawn inside it.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn a_fold_summarys_focus_ring_is_drawn_inside_it() {
        let rings: Vec<String> = css_leaf_blocks(super::css())
            .into_iter()
            .filter(|(selector, _)| {
                selector
                    .split(',')
                    .any(|s| s.trim() == ".group-fold__summary:focus-visible")
            })
            .flat_map(|(_, body)| {
                body.split(';')
                    .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "))
                    .filter(|d| d.starts_with("box-shadow:"))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(rings, ["box-shadow: var(--focus-ring-inset)"]);
    }

    /// Target sizes follow the pointer (PLAN D4, refined): a finger gets
    /// 44px, a mouse keeps the compact controls with WCAG 2.5.8's 24px
    /// floor. Both values live in ONE token, `--target-min`, which tokens.css
    /// sets to 24px in `:root` and to 44px under `@media (any-pointer:
    /// coarse)` -- the only pointer or hover query anywhere. A control states
    /// its size through that token or the row heights built on it
    /// (`--control-height`, `--control-height-sm`), never as a number: a
    /// 44px floor written out (or behind a width query, where it misses a
    /// tablet in landscape and burdens a narrow desktop window) is what this
    /// replaced. Covers the shared bundle and every block stylesheet.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn touch_target_floors_come_from_the_pointer_token() {
        let bundle = strip_css_comments(super::css());
        let normalise = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");

        let tokens = parse_root_tokens(super::css());
        for (token, value) in [
            ("--target-min", "24px"),
            ("--control-height", "max(2.5rem, var(--target-min))"),
            ("--control-height-sm", "max(2rem, var(--target-min))"),
        ] {
            assert_eq!(
                tokens.get(token).map(String::as_str),
                Some(value),
                "tokens.css :root must set {token}: {value}"
            );
        }
        const QUERY: &str = "@media (any-pointer: coarse)";
        let at = bundle
            .find(QUERY)
            .expect("tokens.css has no coarse-pointer query");
        let open = at + bundle[at..].find('{').expect("query has a body");
        let mut depth = 0;
        let close = bundle[open..]
            .char_indices()
            .find_map(|(i, c)| {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(open + i)
            })
            .expect("query body closes");
        assert_eq!(
            normalise(&bundle[open + 1..close]),
            ":root { --target-min: 44px; --field-text-min: 16px; }",
            "the coarse-pointer query sets the two tokens and nothing else"
        );

        let mut uses = 0;
        let mut violations = Vec::new();
        for (name, sheet) in all_stylesheets() {
            let allowed_queries = usize::from(name == "app.css");
            for v in touch_size_violations(&sheet, allowed_queries) {
                violations.push(format!("{name}: {v}"));
            }
            uses += strip_css_comments(&sheet)
                .matches("var(--target-min)")
                .count()
                + strip_css_comments(&sheet)
                    .matches("var(--control-height")
                    .count();
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
        assert_eq!(
            stale_tall_boxes(&all_stylesheets()),
            Vec::<String>::new(),
            "TALL_BOXES names a box no stylesheet sizes any more: drop the entry"
        );
        assert!(
            uses >= 30,
            "expected the controls to use the target tokens, found {uses} uses"
        );
    }

    /// The checker above catches a 44px size however it is spelled, and a
    /// pointer or hover query however it is spaced.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn touch_size_checker_sees_through_units_and_calc() {
        for bad in [
            ".btn { min-height: 2.75em; }",
            ".btn { min-height: calc(22px * 2); }",
            ".btn { height: 44px; }",
            ".tab { block-size: 2.75rem; }",
            "a.link { min-width: max(1rem, 3rem); }",
            ".item { min-height: clamp(44px, 5vh, 60px); }",
            ".btn { min-height: 44px !important; }",
            ".btn { min-height: 44PX; }",
            ".btn { min-height: 2.75REM; }",
            ".btn { min-height: 44pt; }",
            ".dev-file { min-height: 3rem; }",
            "@media (hover: none) { .btn { padding: 0; } }",
            "@media (any-pointer:coarse) { .btn { padding: 0; } }",
        ] {
            assert!(
                !touch_size_violations(bad, 0).is_empty(),
                "the checker passed `{bad}`"
            );
        }
        for good in [
            ".btn { min-height: var(--control-height); }",
            ".btn--sm { min-height: var(--control-height-sm); }",
            ".toast-dismiss { min-width: var(--target-min); }",
            ".btn--lg { min-height: 2.5rem; }",
            ".dev-file { min-height: max(36px, var(--target-min)); }",
            ".btn:hover:not(:disabled) { background: red; }",
            ".btn { min-height: 0; }",
            ".pane { min-height: calc(100dvh - 24rem); }",
            ".btn { min-height: 2rem !important; }",
        ] {
            assert_eq!(
                touch_size_violations(good, 0),
                Vec::<String>::new(),
                "the checker refused `{good}`"
            );
        }
    }

    /// Every way a stylesheet can size something to a touch target without
    /// the tokens, on any selector: a `min-height`, `height` or `block-size`
    /// of 44px or more (outside `TALL_BOXES`), or a 44-48px `min-width` (in
    /// px, rem or em, any case, bare or in `calc`/`max`/`min`/`clamp`, with
    /// or without `!important`) that does not go through `var(--target-min)`
    /// or `var(--control-height*)`; a sizing value this cannot resolve that
    /// is not relative (`var()`, %, a viewport unit, `auto`...); and any
    /// `pointer`/`hover` media query beyond `allowed_queries`.
    #[cfg(feature = "embed-assets")]
    fn touch_size_violations(sheet: &str, allowed_queries: usize) -> Vec<String> {
        let sheet = strip_css_comments(sheet);
        let mut out = Vec::new();
        let query = regex::Regex::new(r"\(\s*(any-)?(pointer|hover)\s*:").expect("valid regex");
        let queries = query.find_iter(&sheet).count();
        if queries != allowed_queries {
            out.push(format!(
                "{queries} pointer/hover media queries (allowed: {allowed_queries}); size controls with var(--target-min)"
            ));
        }
        for (selector, body) in css_leaf_blocks(&sheet) {
            for decl in body.split(';') {
                let Some((prop, value)) = decl.split_once(':') else {
                    continue;
                };
                let prop = prop.trim().to_ascii_lowercase();
                let value = value.trim().to_ascii_lowercase();
                let value = value.trim_end_matches("!important").trim();
                let sizing = prop.starts_with("min-") || prop == "height" || prop == "block-size";
                if !sizing
                    || value.contains("var(--target-min)")
                    || value.contains("var(--control-height")
                {
                    continue;
                }
                let Some(px) = css_length_px(value) else {
                    // What this cannot resolve must depend on the layout,
                    // not hide a fixed size.
                    let relative = value.contains("var(--")
                        || value.contains('%')
                        || ["vh", "vw", "vmin", "vmax"]
                            .iter()
                            .any(|u| value.contains(u))
                        || matches!(
                            value,
                            "auto"
                                | "none"
                                | "max-content"
                                | "min-content"
                                | "fit-content"
                                | "inherit"
                                | "initial"
                                | "unset"
                        );
                    if !relative {
                        out.push(format!(
                            "`{selector}`: cannot resolve `{prop}: {value}`; write a length, or size it with the target tokens"
                        ));
                    }
                    continue;
                };
                // Down: anything from 44px up is a touch floor in disguise,
                // bar the boxes in TALL_BOXES. Across: a field's width
                // legitimately runs to any size, so only a target-shaped
                // 44-48px is.
                let across = prop == "min-width" || prop == "min-inline-size";
                let tall_box = TALL_BOXES
                    .iter()
                    .any(|(s, p, _)| *s == selector && *p == prop);
                if px >= 44.0 && (if across { px <= 48.0 } else { !tall_box }) {
                    out.push(format!(
                        "`{selector}` sets `{prop}: {value}` ({px}px) without the target tokens"
                    ));
                }
            }
        }
        out
    }

    /// The boxes allowed a fixed height of 44px or more: content, not
    /// targets, each with the reason. (selector, property, why)
    #[cfg(feature = "embed-assets")]
    const TALL_BOXES: &[(&str, &str, &str)] = &[
        (
            ".form-textarea",
            "min-height",
            "a multi-line field: room for lines of text",
        ),
        (
            ".editor-textarea",
            "min-height",
            "the legal editor's page-height text field",
        ),
        (
            ".preview-content",
            "min-height",
            "the legal editor's page-height preview",
        ),
        (
            "#legal-editor:has(.callout) :is(.editor-textarea, .preview-content)",
            "min-height",
            "both of those panes, under the unpublished note",
        ),
        (".avatar--lg", "height", "a large avatar image"),
        (".chart", "height", "a chart's plot area"),
        (
            ".user-avatar--lg",
            "height",
            "the profile header's avatar image",
        ),
        (
            ".sidebar__brand",
            "height",
            "the sidebar header band holding the logo",
        ),
        (".page-body", "min-height", "a page's content area"),
        (
            ".auth-status__icon",
            "height",
            "a status illustration on the auth pages",
        ),
        (
            ".auth-split__brand",
            "min-height",
            "the auth pages' brand panel",
        ),
        (
            "#dev-console-args",
            "height",
            "the dev console's arguments editor",
        ),
        (
            "#dev-editor-text",
            "height",
            "the dev workspace's file editor",
        ),
        (
            "#dev-preview-frame",
            "height",
            "the dev workspace's live preview",
        ),
        ("#dev-log", "height", "the dev workspace's activity log"),
    ];

    /// The `TALL_BOXES` entries no rule declares any more: the selector has
    /// no rule setting that property in any of `sheets`. An exemption for a
    /// box that is gone is one a new rule of the same name would inherit
    /// unexamined (the page header lost its band in the frame change, and
    /// its entry with it).
    #[cfg(feature = "embed-assets")]
    fn stale_tall_boxes(sheets: &[(String, String)]) -> Vec<String> {
        TALL_BOXES
            .iter()
            .filter(|(selector, prop, _)| {
                !sheets.iter().any(|(_, sheet)| {
                    css_leaf_blocks(sheet).iter().any(|(s, body)| {
                        s == selector
                            && body.split(';').any(|decl| {
                                decl.split_once(':')
                                    .is_some_and(|(p, _)| p.trim().eq_ignore_ascii_case(prop))
                            })
                    })
                })
            })
            .map(|(selector, prop, _)| format!("{selector} {{ {prop} }}"))
            .collect()
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn a_tall_box_entry_is_stale_once_its_rule_is_gone() {
        let sheet = |css: &str| vec![("app.css".to_string(), css.to_string())];
        let all_but_chart: String = TALL_BOXES
            .iter()
            .filter(|(s, _, _)| *s != ".chart")
            .map(|(s, p, _)| format!("{s} {{ {p}: 50px; }}\n"))
            .collect();
        assert_eq!(
            stale_tall_boxes(&sheet(&all_but_chart)),
            vec![".chart { height }".to_string()]
        );
        // The same selector sizing a different property does not keep it.
        assert_eq!(
            stale_tall_boxes(&sheet(&format!(
                "{all_but_chart}.chart {{ min-height: 50px; }}"
            ))),
            vec![".chart { height }".to_string()]
        );
        assert!(stale_tall_boxes(&sheet(&format!(
            "{all_but_chart}.chart {{ height: 50px; }}"
        )))
        .is_empty());
    }

    /// The smallest a CSS length can resolve to, in px (1rem = 1em = 16px),
    /// through `calc`, `max`, `min` and `clamp`. `None` when it depends on
    /// something unknown here (%, viewport units, a custom property, auto).
    #[cfg(feature = "embed-assets")]
    fn css_length_px(value: &str) -> Option<f64> {
        fn args(inner: &str) -> Vec<&str> {
            split_top_level(inner)
        }
        fn eval(expr: &str) -> Option<f64> {
            let expr = expr.trim();
            for (func, combine) in [("max(", 0u8), ("min(", 1), ("clamp(", 2), ("calc(", 3)] {
                if let Some(inner) = expr.strip_prefix(func).and_then(|r| r.strip_suffix(')')) {
                    let parts = args(inner);
                    return match combine {
                        // At least as large as any argument that is known.
                        0 => parts.iter().filter_map(|p| eval(p)).reduce(f64::max),
                        1 => parts
                            .iter()
                            .map(|p| eval(p))
                            .collect::<Option<Vec<_>>>()?
                            .into_iter()
                            .reduce(f64::min),
                        2 => parts.first().and_then(|p| eval(p)),
                        _ => arith(inner),
                    };
                }
            }
            if expr.starts_with('(') && expr.ends_with(')') {
                return arith(&expr[1..expr.len() - 1]);
            }
            arith(expr)
        }
        // `a op b op c` with + - * /, left to right with * and / first.
        fn arith(expr: &str) -> Option<f64> {
            let mut terms = Vec::new();
            let mut ops = Vec::new();
            let mut depth = 0;
            let mut start = 0;
            let bytes: Vec<char> = expr.chars().collect();
            for (i, c) in bytes.iter().enumerate() {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    '+' | '-' | '*' | '/' if depth == 0 && i > start => {
                        let prev = bytes[..i].iter().rev().find(|c| !c.is_whitespace());
                        // A sign, not an operator, after another operator.
                        if (*c == '-' || *c == '+') && matches!(prev, Some('*' | '/' | '+' | '-')) {
                            continue;
                        }
                        // `-` inside a token like `1e-3` is not used here.
                        terms.push(bytes[start..i].iter().collect::<String>());
                        ops.push(*c);
                        start = i + 1;
                    }
                    _ => {}
                }
            }
            terms.push(bytes[start..].iter().collect::<String>());
            let mut values: Vec<f64> = Vec::new();
            let mut pending: Vec<char> = Vec::new();
            for (i, term) in terms.iter().enumerate() {
                let v = atom(term)?;
                if i > 0 && matches!(ops[i - 1], '*' | '/') {
                    let last = values.pop()?;
                    values.push(if ops[i - 1] == '*' {
                        last * v
                    } else {
                        last / v
                    });
                } else {
                    if i > 0 {
                        pending.push(ops[i - 1]);
                    }
                    values.push(v);
                }
            }
            let mut total = values[0];
            for (op, v) in pending.iter().zip(&values[1..]) {
                total = if *op == '+' { total + v } else { total - v };
            }
            Some(total)
        }
        fn atom(term: &str) -> Option<f64> {
            let term = term.trim();
            if term.contains('(') {
                // Any other function (`var`, `env`...) is not a length here.
                let known = ["max(", "min(", "clamp(", "calc(", "("]
                    .iter()
                    .any(|f| term.starts_with(f));
                return if known { eval(term) } else { None };
            }
            for (unit, scale) in [("px", 1.0), ("rem", 16.0), ("em", 16.0)] {
                if let Some(n) = term.strip_suffix(unit) {
                    return n.trim().parse::<f64>().ok().map(|n| n * scale);
                }
            }
            term.parse::<f64>().ok()
        }
        // A bare number is a multiplier, not a length -- except 0.
        let px = eval(value)?;
        let has_unit = ["px", "rem", "em"].iter().any(|u| value.contains(u));
        (has_unit || px == 0.0).then_some(px)
    }

    /// Relative luminance per WCAG 2.1.
    #[cfg(feature = "embed-assets")]
    fn luminance(hex: &str) -> f64 {
        let h = hex.trim_start_matches('#');
        let ch = |i| {
            let c = u8::from_str_radix(&h[i..i + 2], 16).unwrap() as f64 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(0) + 0.7152 * ch(2) + 0.0722 * ch(4)
    }

    #[cfg(feature = "embed-assets")]
    fn contrast(a: &str, b: &str) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Every value here is read from the LIVE token map rather than written
    /// as a frozen hex literal. It used to spell all four out -- and drifted:
    /// it asserted on `#64748b` while calling it "--text-muted" long after
    /// that token had moved to `#5d6b7f`, so the assertion still passed while
    /// describing a colour the stylesheet no longer used. A test naming a
    /// token must resolve that token, or it is a snapshot of a past build
    /// wearing the token's name.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn brand_tokens_meet_wcag_aa() {
        let tokens = parse_root_tokens(super::css());
        let hex = |name: &str| -> String {
            let raw = tokens
                .get(name)
                .unwrap_or_else(|| panic!("token {name} missing from :root"));
            let rgba = resolve_color(raw, &tokens, 0)
                .unwrap_or_else(|| panic!("token {name} ({raw}) did not resolve to a colour"));
            hex_of(composite_over(rgba, (255, 255, 255)))
        };

        let primary_button = hex("--primary-button");
        let sidebar_bg = hex("--bg-sidebar");
        let sidebar_muted = hex("--sidebar-text-muted");
        let text_muted = hex("--text-muted");

        // White-on-red button surfaces carry normal-size text: 4.5:1 required.
        assert!(
            contrast(&primary_button, "#ffffff") >= 4.5,
            "--primary-button ({primary_button}) fails AA under white text: {:.2}:1",
            contrast(&primary_button, "#ffffff")
        );
        // Sidebar foregrounds on the navy slab.
        assert!(
            contrast("#ffffff", &sidebar_bg) >= 4.5,
            "white on --bg-sidebar ({sidebar_bg}) fails AA"
        );
        assert!(
            contrast(&sidebar_muted, &sidebar_bg) >= 4.5,
            "--sidebar-text-muted ({sidebar_muted}) on --bg-sidebar ({sidebar_bg}) fails AA: {:.2}:1",
            contrast(&sidebar_muted, &sidebar_bg)
        );
        // The regression this guards: the page-level muted token is too dark
        // for the navy slab (3.47:1 as of --text-muted #5d6b7f), which is why
        // --sidebar-text-muted exists as a separate, lighter token. If this
        // ever passes, the two have converged and one of them is redundant.
        assert!(
            contrast(&text_muted, &sidebar_bg) < 4.5,
            "--text-muted ({text_muted}) now clears AA on --bg-sidebar ({sidebar_bg}) -- \
             the separate --sidebar-text-muted token may be redundant"
        );
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn tokens_css_declares_the_new_palette() {
        let s = super::css();
        for (name, value) in [
            ("--primary-color", "#fd3534"),
            ("--primary-button", "#d92320"),
            ("--primary-hover", "#e02523"),
            ("--navy-900", "#02112a"),
            ("--navy-800", "#0a1122"),
            ("--navy-700", "#172136"),
            ("--sidebar-text-muted", "#94a3b8"),
        ] {
            assert!(
                s.contains(&format!("{name}: {value}")),
                "missing {name}: {value}"
            );
        }
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn ui_font_stack_is_system_and_itim_is_wordmark_only() {
        let s = super::css();
        assert!(
            s.contains("--font-ui: system-ui"),
            "UI face must be the system stack"
        );
        assert!(
            s.contains(".brand__wordmark"),
            "Itim must be scoped to the wordmark"
        );
        // The body must not name Itim any more.
        let body_rule = s
            .split("body {")
            .nth(1)
            .expect("body rule")
            .split('}')
            .next()
            .unwrap();
        assert!(
            !body_rule.contains("Itim"),
            "Itim must not be the body face"
        );
    }

    /// Strips every `/* ... */` block comment from `s`. Shared by
    /// `css_leaf_blocks` and `parse_root_tokens` below: a comment sitting
    /// between two declarations (nothing but the comment separates it from
    /// the declaration after it -- no `;`/`{`/`}` to split on) otherwise
    /// gets swallowed into that following declaration's segment when a
    /// caller splits on `;`, silently hiding the declaration. (Found
    /// auditing `.login-button` for Task 15: its `background:
    /// var(--primary-button)` sat right after such a comment and was
    /// invisible to `body.split(';').find(|d| d.starts_with("background:"))`
    /// as a result -- not a bug in that rule, a latent bug in this shared
    /// parsing step.) Also needed because a comment containing literal
    /// `{`/`}` characters in prose (several exist in this bundle, e.g.
    /// base.css's "`hidden` attribute" comment) would otherwise corrupt
    /// `css_leaf_blocks`'s brace-depth scan.
    #[cfg(feature = "embed-assets")]
    fn strip_css_comments(s: &str) -> String {
        let mut without_comments = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(start) = rest.find("/*") {
            without_comments.push_str(&rest[..start]);
            rest = match rest[start + 2..].find("*/") {
                Some(end) => &rest[start + 2 + end + 2..],
                None => "",
            };
        }
        without_comments.push_str(rest);
        without_comments
    }

    /// Finds every leaf declaration block (`selector { decl; decl; }`) in a
    /// CSS bundle, including ones nested inside `@media` (comments stripped
    /// first via `strip_css_comments` above). A block whose body still
    /// contains `{` after being popped off the brace stack is a container
    /// (e.g. the `@media` wrapper itself) and is skipped -- its children
    /// are captured on their own pop.
    #[cfg(feature = "embed-assets")]
    fn css_leaf_blocks(s: &str) -> Vec<(String, String)> {
        let without_comments = strip_css_comments(s);
        let s = without_comments.as_str();

        let chars: Vec<char> = s.chars().collect();
        let mut stack: Vec<usize> = Vec::new();
        let mut blocks = Vec::new();
        for (i, c) in chars.iter().enumerate() {
            match c {
                '{' => stack.push(i),
                '}' => {
                    let Some(open) = stack.pop() else { continue };
                    let body: String = chars[open + 1..i].iter().collect();
                    if body.contains('{') {
                        continue; // container, not a leaf -- e.g. @media
                    }
                    let prefix: String = chars[..open].iter().collect();
                    let selector = prefix.rsplit(['{', '}']).next().unwrap_or(&prefix).trim();
                    blocks.push((selector.to_string(), body));
                }
                _ => {}
            }
        }
        blocks
    }

    // ===== Value-based contrast resolution (Task 15 follow-up) =====
    //
    // Two guards touched this exact bug and each missed it from a
    // different angle: `brand_tokens_meet_wcag_aa` asserted token VALUES in
    // isolation, never checking which rules actually paired them (missed
    // every primary button failing AA, Task 7). Its replacement here
    // originally matched `background: var(--primary-color)` + `color:
    // white` (Task 12a), then grew a second assertion for the reverse
    // `color: var(--primary-color)` direction (Task 15) -- but both worked
    // by matching a token's literal `var(--name)` spelling in the CSS
    // source text. That is structurally a blocklist: `--accent-info:
    // #fd3534` was a byte-identical alias of `--primary-color` under a
    // different name, and evaded it completely, as did every bare hex
    // literal (`#ef4444` in `.form-error`) equal to a tracked token's
    // value. The next alias would have evaded it again.
    //
    // The functions below resolve a CSS color expression -- a token
    // reference (`var(--x)`), a `var(--x, fallback)` with its fallback, a
    // `color-mix(in srgb, c1 p1%, c2 p2%)`, or a literal hex/`white`/
    // `black`/`transparent` -- to actual RGBA by walking `tokens.css`'s
    // live `:root` values, so the single test below computes real WCAG
    // contrast instead of matching names.
    #[cfg(feature = "embed-assets")]
    type Rgba = (u8, u8, u8, u8);

    /// Parses the assembled bundle's `:root { ... }` custom-property
    /// declarations into a `name -> raw value` map, e.g. `"--primary-color"
    /// -> "#fd3534"`. `styles/tokens.css` is first in build.rs's
    /// `CSS_FILES` order and the only file with a `:root` block.
    #[cfg(feature = "embed-assets")]
    fn parse_root_tokens(s: &str) -> std::collections::HashMap<String, String> {
        let without_comments = strip_css_comments(s);
        let s = without_comments.as_str();
        let start = s.find(":root").expect(":root block missing from bundle");
        let open = s[start..].find('{').expect(":root has no body") + start;
        let mut depth = 0i32;
        let mut end = open;
        for (i, c) in s[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &s[open + 1..end];
        let mut map = std::collections::HashMap::new();
        for decl in body.split(';') {
            let decl = decl.trim();
            if let Some(rest) = decl.strip_prefix("--") {
                if let Some((name, val)) = rest.split_once(':') {
                    map.insert(format!("--{}", name.trim()), val.trim().to_string());
                }
            }
        }
        map
    }

    /// Splits a function-argument string on top-level commas (i.e. not
    /// inside a nested `(...)`) -- needed because both a `var(--x,
    /// var(--y))` fallback and a `color-mix(in srgb, c1 p1%, c2 p2%)`
    /// argument list can contain commas one level deeper than the ones
    /// that actually separate arguments.
    #[cfg(feature = "embed-assets")]
    fn split_top_level(s: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        let mut depth = 0i32;
        let mut start = 0usize;
        for (i, c) in s.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(s[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        parts.push(s[start..].trim());
        parts
    }

    #[cfg(feature = "embed-assets")]
    fn hex_byte(s: &str) -> Option<u8> {
        u8::from_str_radix(s, 16).ok()
    }

    /// Parses a `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa` literal.
    #[cfg(feature = "embed-assets")]
    fn parse_hex(h: &str) -> Option<Rgba> {
        let h = h.trim_start_matches('#');
        let double = |c: char| -> Option<u8> { hex_byte(&format!("{c}{c}")) };
        match h.len() {
            3 => {
                let mut cs = h.chars();
                Some((
                    double(cs.next()?)?,
                    double(cs.next()?)?,
                    double(cs.next()?)?,
                    255,
                ))
            }
            4 => {
                let mut cs = h.chars();
                Some((
                    double(cs.next()?)?,
                    double(cs.next()?)?,
                    double(cs.next()?)?,
                    double(cs.next()?)?,
                ))
            }
            6 => Some((
                hex_byte(&h[0..2])?,
                hex_byte(&h[2..4])?,
                hex_byte(&h[4..6])?,
                255,
            )),
            8 => Some((
                hex_byte(&h[0..2])?,
                hex_byte(&h[2..4])?,
                hex_byte(&h[4..6])?,
                hex_byte(&h[6..8])?,
            )),
            _ => None,
        }
    }

    /// Resolves a CSS color expression to RGBA, following `var()` chains
    /// (including a `var(--x, fallback)`'s fallback when `--x` isn't
    /// declared) and `color-mix(in srgb, c1 [p1%], c2 [p2%])`. Returns
    /// `None` for anything else this test doesn't need to understand --
    /// `currentColor`, `inherit`, gradients, `rgb()`/`rgba()` (none of
    /// which appear on a `color:`/`background:` declaration anywhere in
    /// this bundle today, checked by grep while writing this) -- callers
    /// treat `None` as "can't verify this rule" and skip it rather than
    /// assuming compliance.
    #[cfg(feature = "embed-assets")]
    fn resolve_color(
        value: &str,
        tokens: &std::collections::HashMap<String, String>,
        depth: u8,
    ) -> Option<Rgba> {
        if depth > 12 {
            return None;
        }
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let lower = value.to_ascii_lowercase();
        match lower.as_str() {
            "white" => return Some((255, 255, 255, 255)),
            "black" => return Some((0, 0, 0, 255)),
            "transparent" => return Some((0, 0, 0, 0)),
            _ => {}
        }
        if let Some(hex) = value.strip_prefix('#') {
            return parse_hex(hex);
        }
        if lower.starts_with("var(") {
            let open = value.find('(')?;
            let close = value.rfind(')')?;
            let parts = split_top_level(&value[open + 1..close]);
            let name = parts.first()?.trim();
            if let Some(v) = tokens.get(name) {
                return resolve_color(v, tokens, depth + 1);
            }
            if parts.len() > 1 {
                return resolve_color(parts[1], tokens, depth + 1);
            }
            return None;
        }
        if lower.starts_with("color-mix(") {
            let open = value.find('(')?;
            let close = value.rfind(')')?;
            let parts = split_top_level(&value[open + 1..close]);
            if parts.len() < 3 {
                return None;
            }
            let split_pct = |p: &str| -> (String, Option<f64>) {
                match p.rsplit_once(' ') {
                    Some((color, pct)) if pct.ends_with('%') => {
                        match pct.trim_end_matches('%').parse::<f64>() {
                            Ok(v) => (color.trim().to_string(), Some(v)),
                            Err(_) => (p.to_string(), None),
                        }
                    }
                    _ => (p.to_string(), None),
                }
            };
            let (c1, p1) = split_pct(parts[1]);
            let (c2, p2) = split_pct(parts[2]);
            let (w1, w2) = match (p1, p2) {
                (None, None) => (50.0, 50.0),
                (Some(a), None) => (a, 100.0 - a),
                (None, Some(b)) => (100.0 - b, b),
                (Some(a), Some(b)) => (a, b),
            };
            let rgba1 = resolve_color(&c1, tokens, depth + 1)?;
            let rgba2 = resolve_color(&c2, tokens, depth + 1)?;
            let mix = |a: u8, b: u8| -> u8 {
                ((a as f64 * w1 / 100.0) + (b as f64 * w2 / 100.0)).round() as u8
            };
            return Some((
                mix(rgba1.0, rgba2.0),
                mix(rgba1.1, rgba2.1),
                mix(rgba1.2, rgba2.2),
                mix(rgba1.3, rgba2.3),
            ));
        }
        None
    }

    /// Alpha-composites `fg` over an opaque `base` -- e.g. a translucent
    /// tint like the old `--accent-info-bg`'s `#fd353419` over the page's
    /// white surface.
    #[cfg(feature = "embed-assets")]
    fn composite_over(fg: Rgba, base: (u8, u8, u8)) -> (u8, u8, u8) {
        let (r, g, b, a) = fg;
        if a == 255 {
            return (r, g, b);
        }
        if a == 0 {
            return base;
        }
        let af = a as f64 / 255.0;
        let mix = |f: u8, b: u8| -> u8 { (f as f64 * af + b as f64 * (1.0 - af)).round() as u8 };
        (mix(r, base.0), mix(g, base.1), mix(b, base.2))
    }

    #[cfg(feature = "embed-assets")]
    fn hex_of(rgb: (u8, u8, u8)) -> String {
        format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
    }

    /// Every stylesheet a block ships beside its own code -- each
    /// `src/blocks/**/*.css`, as `(path under src/blocks, contents)`, sorted.
    ///
    /// A block stylesheet (`blocks/dev/assets/dev.css` is one) is served by
    /// its block rather than bundled into `app.css`, so a guard that only
    /// reads `super::css()` never sees it: a token removed from tokens.css
    /// but still referenced there silently zeroes every padding, gap and
    /// margin that uses it. Discovered from the tree rather than listed, so
    /// a new block stylesheet is checked without editing this module.
    #[cfg(feature = "embed-assets")]
    fn block_stylesheets() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let entries = std::fs::read_dir(dir)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
            for entry in entries {
                let path = entry.expect("readable directory entry").path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "css") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/blocks");
        let mut paths = Vec::new();
        walk(&root, &mut paths);
        paths.sort();
        let sheets: Vec<(String, String)> = paths
            .into_iter()
            .map(|path| {
                let name = path
                    .strip_prefix(&root)
                    .expect("walked from root")
                    .display()
                    .to_string();
                let css = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
                (name, css)
            })
            .collect();
        // A walk that found nothing would make every guard below vacuous for
        // block CSS.
        assert!(
            sheets.iter().any(|(name, _)| name == "dev/assets/dev.css"),
            "block stylesheet discovery did not find dev/assets/dev.css: {:?}",
            sheets.iter().map(|(name, _)| name).collect::<Vec<_>>()
        );
        sheets
    }

    /// The shared bundle followed by every block stylesheet -- everything a
    /// page can load whose `var()` references resolve against tokens.css.
    #[cfg(feature = "embed-assets")]
    fn all_stylesheets() -> Vec<(String, String)> {
        let mut sheets = vec![("app.css".to_string(), super::css().to_string())];
        sheets.extend(block_stylesheets());
        sheets
    }

    /// Custom-property names referenced WITHOUT a fallback in `css`.
    ///
    /// Only these can break. `var(--x, #fff)` is valid whether or not `--x`
    /// exists -- the fallback renders -- so it is not a defect, just an
    /// undefined name. `var(--x)` with no fallback is the one that drops its
    /// whole declaration.
    #[cfg(feature = "embed-assets")]
    fn fallbackless_var_references(css: &str) -> std::collections::BTreeSet<String> {
        let css = strip_css_comments(css);
        let mut referenced = std::collections::BTreeSet::new();
        let mut rest = css.as_str();
        while let Some(i) = rest.find("var(--") {
            rest = &rest[i + "var(".len()..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if name.is_empty() {
                continue;
            }
            if rest[name.len()..].trim_start().starts_with(',') {
                continue; // has a fallback -- renders fine
            }
            referenced.insert(name);
        }
        referenced
    }

    /// Custom properties a stylesheet declares itself, on any selector -- a
    /// block may scope a property of its own to its own markup.
    #[cfg(feature = "embed-assets")]
    fn declared_custom_properties(css: &str) -> std::collections::BTreeSet<String> {
        css_leaf_blocks(css)
            .iter()
            .flat_map(|(_, body)| body.split(';'))
            .filter_map(|decl| decl.trim().split_once(':'))
            .map(|(name, _)| name.trim())
            .filter(|name| name.starts_with("--"))
            .map(str::to_string)
            .collect()
    }

    /// Every `var(--token)` referenced anywhere in the bundle, or in any
    /// block-owned stylesheet, must resolve to a declaration in `:root`.
    ///
    /// An unresolvable `var()` does not fall back to something sensible -- the
    /// whole declaration becomes invalid at computed-value time and the
    /// property reverts to whatever won before it, which in this bundle is the
    /// `*, *::before, *::after { margin: 0; padding: 0 }` reset in base.css.
    /// The element silently renders with NO padding rather than the wrong
    /// padding, and nothing in the build or the test suite notices.
    ///
    /// This is not hypothetical. `--space-1` went missing from `:root` because
    /// a prose comment in tokens.css contained the two characters that close a
    /// CSS comment, mid-word, in the token name `--spacing-` + star + slash.
    /// CSS comments do not nest and have no escape, so the comment ended
    /// there; the parser read the rest of the sentence as a declaration and,
    /// recovering, discarded everything up to the next semicolon -- the end of
    /// `--space-1: 0.25rem;`. All 55 `var(--space-1)` uses then fell back to
    /// the reset, so `.btn--sm` (`padding: var(--space-1) var(--space-3)`) and
    /// `.topbar__palette` rendered with zero padding: the "Open" button on the
    /// Blocks page was 15px tall with its label touching the pill edge.
    ///
    /// Only fallback-less references count. `var(--border, #e2e8f0)` renders
    /// its fallback and is fine (though this bundle has a few of those whose
    /// fallback is byte-identical to an existing token, which is its own small
    /// smell -- they were replaced with the token itself).
    ///
    /// The failure mode is what makes this worth a guard: a missing token is
    /// invisible in the source (the declaration is right there in tokens.css),
    /// invisible to the CSS bundler (it is valid CSS -- just not the CSS
    /// anyone wrote), and invisible to every screenshot test that has not been
    /// re-baselined. Only resolving references against definitions catches it.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn every_referenced_custom_property_is_defined_in_root() {
        let tokens = parse_root_tokens(super::css());
        // Tokens a caller may legitimately supply per-deployment or per-render,
        // which therefore have no `:root` default. Each is set from Rust via an
        // inline custom property on the element that consumes it.
        const CALLER_SUPPLIED: &[&str] = &[
            // ui/components/table.rs sets this per-column on the <th>.
            "--col-width",
            // ui/components/chart.rs sets these per-datapoint: the line
            // chart's endpoint-dot offset, each y-axis label's offset and
            // each bar's height fraction.
            "--dot-y",
            "--tick-y",
            "--size",
            // ui/components/chart.rs sets the series colour on the wrapper.
            "--chart-color",
            // blocks/files/pages_user/cloudstorage.rs sets the quota bar width.
            "--fill-pct",
            // ui/templates.rs lets a deployment theme its public pages.
            "--public-page-bg",
        ];

        let mut missing: Vec<String> = Vec::new();
        let mut shared_references = 0;
        for (sheet, css) in all_stylesheets() {
            let referenced = fallbackless_var_references(&css);
            // A block stylesheet may define a property of its own; the shared
            // bundle defines tokens in `:root` only.
            let own = if sheet == "app.css" {
                Default::default()
            } else {
                declared_custom_properties(&css)
            };
            if sheet == "app.css" {
                shared_references = referenced.len();
            }
            missing.extend(
                referenced
                    .iter()
                    .filter(|n| !tokens.contains_key(n.as_str()))
                    .filter(|n| !own.contains(n.as_str()))
                    .filter(|n| !CALLER_SUPPLIED.contains(&n.as_str()))
                    .map(|n| format!("{sheet}: {n}")),
            );
        }

        assert!(
            missing.is_empty(),
            "these custom properties are referenced by a stylesheet but never \
             defined in tokens.css's :root (nor by the block stylesheet itself), \
             so every declaration using them is dropped and the property falls \
             back to the `*` reset (usually to 0): {missing:#?}. \
             If one is deliberately supplied by a caller at render time, add it \
             to CALLER_SUPPLIED with a note saying who sets it."
        );

        // Sanity floor: the extractor must actually be finding references. If a
        // refactor changed `var()` spelling, the assertion above would pass
        // vacuously on an empty set.
        assert!(
            shared_references > 40,
            "only {shared_references} var() references found in app.css -- the \
             extractor has probably stopped matching, making the check above vacuous"
        );
    }

    /// Selectors this contrast guard does not hold to the 4.5:1 text floor,
    /// each with its own reason -- not a silent pass.
    #[cfg(feature = "embed-assets")]
    const CONTRAST_EXEMPT_SELECTORS: &[&str] = &[
        // Disabled form controls. WCAG 2.x SC 1.4.3 explicitly exempts text
        // in "inactive user interface components" from the contrast minimum,
        // and the muted look is what communicates the disabled state. 4.39:1
        // (computed) -- deliberately just under, not an oversight.
        ".form-input:disabled",
        ".form-select:disabled",
        ".form-textarea:disabled",
    ];

    /// Text whose background comes from an ANCESTOR rule rather than its own:
    /// (selector prefix, the ancestor rule that paints it). A single-rule
    /// scan cannot see the cascade, so without this table these selectors
    /// would be measured against the wrong surface. The ancestor's
    /// background is read from the stylesheet itself, not copied here, so
    /// the table cannot drift from what the ancestor paints, and an entry
    /// whose ancestor no longer paints a background fails the guard.
    #[cfg(feature = "embed-assets")]
    const ANCESTOR_BACKGROUNDS: &[(&str, &str)] = &[
        // The sidebar's navy slab (components/nav.css); every `.sidebar__*`
        // label, link and avatar caption renders on it.
        (".sidebar__", ".sidebar"),
        // The login page's left-hand brand panel (layouts/auth-split.css).
        (".auth-split__", ".auth-split__brand"),
        // The "Sign up" / "Sign in" line under the auth form. It sits on
        // `.auth-split__form` (login) or `.login-container` (signup, white);
        // it is measured on `.auth-split__form`, the darker of the two.
        (".signup-link", ".auth-split__form"),
        // The page header has no box of its own: it sits on the shell's
        // page background (layouts/shell.css). Every `.topbar*` crumb,
        // title, subtitle and palette label renders on it.
        (".topbar", ".shell"),
    ];

    /// The surfaces a rule with no background of its own and no
    /// `ANCESTOR_BACKGROUNDS` entry may be drawn on: a card (`--surface-1`)
    /// or the page background (`--surface-2`), since the shell draws no
    /// frame and a page puts text on either. Such a rule is measured on
    /// both, and must clear the floor on the worse.
    #[cfg(feature = "embed-assets")]
    const PAGE_SURFACES: &[&str] = &["--surface-1", "--surface-2"];

    /// Every text/background pair in `sheets` under 4.5:1, worst surface
    /// first, and how many pairs were resolvable: the measurement behind
    /// [`text_and_background_pairs_meet_wcag_aa`], over any stylesheets so
    /// a fixture can pin it.
    ///
    /// Background resolution, in order: the rule's own `background`/
    /// `background-color`, composited over its base; the base is the
    /// `ANCESTOR_BACKGROUNDS` token where the selector has one, else each of
    /// `PAGE_SURFACES`. Translucent tints are alpha-composited over the
    /// base before measuring.
    #[cfg(feature = "embed-assets")]
    fn contrast_offenders(
        sheets: &[(String, String)],
        tokens: &std::collections::HashMap<String, String>,
    ) -> (Vec<String>, usize) {
        let exempt = |selector: &str| -> bool {
            selector
                .split(',')
                .map(str::trim)
                .any(|part| CONTRAST_EXEMPT_SELECTORS.contains(&part))
        };
        let token = |name: &str| -> Option<Rgba> { resolve_color(tokens.get(name)?, tokens, 0) };
        let blocks: Vec<(String, String)> = sheets
            .iter()
            .flat_map(|(_, css)| css_leaf_blocks(css))
            .collect();
        // What the ancestor rule `ancestor` paints: its own `background`.
        let painted_by = |ancestor: &str| -> Rgba {
            blocks
                .iter()
                .filter(|(selector, _)| selector == ancestor)
                .flat_map(|(_, body)| body.split(';'))
                .filter_map(|decl| decl.split_once(':'))
                .find(|(prop, _)| matches!(prop.trim(), "background" | "background-color"))
                .and_then(|(_, value)| resolve_color(value, tokens, 0))
                .unwrap_or_else(|| {
                    panic!(
                        "ANCESTOR_BACKGROUNDS: no stylesheet rule `{ancestor}` paints a background"
                    )
                })
        };
        let ancestor_bg = |selector: &str| -> Option<Rgba> {
            ANCESTOR_BACKGROUNDS.iter().find_map(|(prefix, ancestor)| {
                selector
                    .split(',')
                    .map(str::trim)
                    .any(|part| part.starts_with(prefix))
                    .then(|| painted_by(ancestor))
            })
        };
        let page_surfaces: Vec<Rgba> = PAGE_SURFACES
            .iter()
            .map(|name| token(name).unwrap_or_else(|| panic!("tokens.css must set {name}")))
            .collect();

        let mut offenders: Vec<String> = Vec::new();
        let mut checked = 0usize;
        let rules = sheets.iter().flat_map(|(sheet, css)| {
            css_leaf_blocks(css)
                .into_iter()
                .map(move |(selector, body)| (sheet.as_str(), selector, body))
        });
        for (sheet, selector, body) in rules {
            if exempt(&selector) {
                continue;
            }
            let decls: Vec<&str> = body
                .split(';')
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .collect();
            let Some(color_decl) = decls.iter().find(|d| d.starts_with("color:")).copied() else {
                continue;
            };
            let Some(text_rgba) = resolve_color(&color_decl["color:".len()..], tokens, 0) else {
                continue; // unresolvable -- can't verify, skip (documented above)
            };
            if text_rgba.3 == 0 {
                continue; // fully transparent text, not visible
            }
            let bg_decl: Option<&str> = decls
                .iter()
                .find(|d| d.starts_with("background:") || d.starts_with("background-color:"))
                .copied();
            let own_bg = match bg_decl {
                Some(d) => {
                    let val = d.split_once(':').map(|x| x.1).unwrap_or_default();
                    match resolve_color(val, tokens, 0) {
                        Some(c) => Some(c),
                        None => continue, // declared but unresolvable -- can't verify
                    }
                }
                None => None,
            };

            // The surfaces this rule's own background (if any) paints onto:
            // its ancestor's where we know it, else both page surfaces.
            let bases: Vec<Rgba> = match ancestor_bg(&selector) {
                Some(ancestor) => vec![ancestor],
                None => page_surfaces.clone(),
            };
            // A declared background composites OVER the base rather than
            // replacing it, so `background: transparent` (and any
            // translucent tint) correctly shows the base through it.
            // Compositing against white unconditionally instead would have
            // reported `.sidebar__collapse-toggle` -- transparent over the
            // navy slab -- as 2.56:1 white-background text, a false failure.
            let worst = bases
                .iter()
                .map(|base| {
                    let base_rgb = composite_over(*base, (255, 255, 255));
                    let bg_rgb = own_bg.map_or(base_rgb, |c| composite_over(c, base_rgb));
                    let text_rgb = composite_over(text_rgba, bg_rgb);
                    (
                        contrast(&hex_of(text_rgb), &hex_of(bg_rgb)),
                        text_rgb,
                        bg_rgb,
                    )
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .expect("at least one base surface");
            checked += 1;
            let (ratio, text_rgb, bg_rgb) = worst;
            if ratio < 4.5 {
                offenders.push(format!(
                    "{sheet}: {}: {ratio:.2}:1 ({} text on {} background)",
                    selector.split(',').next().unwrap_or(&selector).trim(),
                    hex_of(text_rgb),
                    hex_of(bg_rgb)
                ));
            }
        }
        (offenders, checked)
    }

    /// Asserts every text/background pair the CSS bundle -- and every
    /// block-owned stylesheet (`all_stylesheets`) -- declares meets the 4.5:1
    /// WCAG AA floor for normal text, matching on RESOLVED COLOR VALUES
    /// rather than token names, on every surface the text can be drawn on
    /// (`contrast_offenders`).
    ///
    /// Value-matching is what closes the alias hole that let
    /// `--accent-info: #fd3534` -- and bare literals like `#ef4444` --
    /// evade the two earlier name-matching guards (Tasks 12a and 15): a new
    /// token, or a re-literalized hex, cannot rename its way past this.
    ///
    /// This guard used to be scoped to the primary/danger (brand-red) token
    /// family only. That scoping is why it never saw the success and warning
    /// families: `--accent-success` (#10b981) as text was 2.54:1 on white and
    /// 2.31:1 on its own tint, and `.badge-warning` was 1.99:1 -- the worst
    /// pair in the bundle -- both structurally invisible to a family-filtered
    /// check, and both shipped. The narrow scope was a deliberate, documented
    /// deferral of "a separate, larger, unbudgeted audit"; that audit has now
    /// been done (every failing pair fixed, `--accent-success-text` added to
    /// match the `-text` siblings danger and warning already had, and
    /// `--text-secondary`/`--text-muted` given tint headroom), so the filter
    /// is gone and this now evaluates EVERY rule with a resolvable text color.
    /// Scoping a guard to the family whose bug prompted it is exactly how the
    /// next family's copy of that bug survives.
    ///
    /// It also used to measure a rule with no background against white only,
    /// while the shell drew a white frame around every page. The frame is
    /// gone (the header and body sit on `--surface-2`), so such a rule is
    /// measured on both surfaces.
    ///
    /// What this still cannot see: a parent background paired with child text
    /// outside the `ANCESTOR_BACKGROUNDS` table; colors applied via inline
    /// `style` or JS; and values expressed through CSS functions the resolver
    /// does not parse. Such a rule is SKIPPED rather than assumed compliant --
    /// so the count below is asserted too, to catch a future refactor that
    /// silently drops rules out of coverage by making them unresolvable.
    // Depends on `css()`, so it needs the same `embed-assets` gate as every
    // other CSS-content test in this module -- a no-embed build has no CSS
    // bytes to check contrast on.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn text_and_background_pairs_meet_wcag_aa() {
        let tokens = parse_root_tokens(super::css());
        let (offenders, checked) = contrast_offenders(&all_stylesheets(), &tokens);
        assert!(
            offenders.is_empty(),
            "text/background pairs failing 4.5:1 AA (computed): {offenders:#?}"
        );
        // Coverage floor: the bundle currently resolves ~200 such pairs. If a
        // refactor makes colors unresolvable to this parser (moving them into
        // an unparsed CSS function, say), rules would drop out of coverage
        // silently and the assert above would pass vacuously. Deliberately
        // loose -- this catches a collapse, not normal drift.
        assert!(
            checked > 120,
            "only {checked} text/background pairs were resolvable -- expected >120; \
             the resolver has probably stopped understanding a common value form, \
             which would make the contrast assertion above vacuous"
        );
    }

    /// The entries of the contrast guard's two tables that no measured rule
    /// uses any more: an `ANCESTOR_BACKGROUNDS` prefix that starts no
    /// selector setting a text colour, and a `CONTRAST_EXEMPT_SELECTORS`
    /// entry that names no such selector. Either would quietly re-route or
    /// excuse the next rule that happened to match it.
    #[cfg(feature = "embed-assets")]
    fn stale_contrast_entries(sheets: &[(String, String)]) -> Vec<String> {
        let coloured: Vec<String> = sheets
            .iter()
            .flat_map(|(_, css)| css_leaf_blocks(css))
            .filter(|(_, body)| {
                body.split(';')
                    .any(|decl| decl.trim_start().starts_with("color:"))
            })
            .flat_map(|(selector, _)| {
                selector
                    .split(',')
                    .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut stale = Vec::new();
        for (prefix, _) in ANCESTOR_BACKGROUNDS {
            if !coloured.iter().any(|part| part.starts_with(prefix)) {
                stale.push(format!("ANCESTOR_BACKGROUNDS {prefix}"));
            }
        }
        for selector in CONTRAST_EXEMPT_SELECTORS {
            if !coloured.iter().any(|part| part == selector) {
                stale.push(format!("CONTRAST_EXEMPT_SELECTORS {selector}"));
            }
        }
        stale
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_contrast_tables_name_only_rules_that_exist() {
        let stale = stale_contrast_entries(&all_stylesheets());
        assert!(
            stale.is_empty(),
            "contrast table entries that match no rule setting a colour -- remove them: {stale:?}"
        );
        // Each kind of entry goes stale once its rule is gone.
        let sheet = |css: &str| vec![("t.css".to_string(), css.to_string())];
        let none = stale_contrast_entries(&sheet(".unrelated { color: red; }"));
        assert_eq!(
            none.len(),
            ANCESTOR_BACKGROUNDS.len() + CONTRAST_EXEMPT_SELECTORS.len(),
            "{none:?}"
        );
        let one_left = stale_contrast_entries(&sheet(".topbar__title { color: red; }"));
        assert!(
            !one_left.iter().any(|e| e == "ANCESTOR_BACKGROUNDS .topbar"),
            "{one_left:?}"
        );
    }

    /// The measurement holds a rule with no background to the worse of the
    /// two page surfaces, and the header's text to the page background it
    /// sits on: a grey that clears 4.5:1 on white (#737373, 4.74:1) but not
    /// on `--surface-2` (4.47:1) fails either way it is written.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn contrast_is_measured_on_the_surface_the_text_sits_on() {
        let tokens = parse_root_tokens(super::css());
        let shell = ".shell { background: var(--surface-2); }\n";
        let measure = |css: &str| {
            contrast_offenders(&[("t.css".to_string(), format!("{shell}{css}"))], &tokens)
        };
        let (bare, _) = measure(".probe { color: #737373; }");
        assert_eq!(bare.len(), 1, "{bare:?}");
        assert!(bare[0].contains("#f8f8f9 background"), "{bare:?}");
        let (header, _) = measure(".topbar__probe { color: #737373; background: transparent; }");
        assert_eq!(header.len(), 1, "{header:?}");
        // The header is measured on the page background alone, the ancestor
        // `.shell` paints: white text there is reported on grey, where a rule
        // with no known ancestor is reported on its worse surface, white.
        let (header_white, _) = measure(".topbar__probe { color: #ffffff; }");
        assert!(
            header_white[0].contains("#f8f8f9 background"),
            "{header_white:?}"
        );
        let (bare_white, _) = measure(".probe { color: #ffffff; }");
        assert!(
            bare_white[0].contains("#ffffff background"),
            "{bare_white:?}"
        );
        // On its own white background it passes.
        let (carded, checked) = measure(".probe { color: #737373; background: var(--surface-1); }");
        assert!(carded.is_empty(), "{carded:?}");
        assert_eq!(checked, 1);
    }

    /// Design rules 1 and 2: the page header and the body sit on the page
    /// background, so the shell paints no frame — no background, border or
    /// radius on `.topbar` or `.shell__body`, at any width — and a card a page
    /// draws is the first level of card. The one template whose panes need a
    /// frame, the chat, draws its own: `.page--chat` is a card-level surface.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_shell_paints_no_frame_and_the_chat_draws_its_own() {
        let frame_props = ["background", "border", "border-radius", "box-shadow"];
        let declares = |body: &str, props: &[&str]| -> Vec<String> {
            body.split(';')
                .filter_map(|decl| decl.split_once(':'))
                .map(|(prop, _)| prop.trim().to_ascii_lowercase())
                .filter(|prop| {
                    props
                        .iter()
                        .any(|p| prop == p || prop.starts_with(&format!("{p}-")))
                })
                .collect()
        };
        let blocks = css_leaf_blocks(super::css());
        let mut framed = Vec::new();
        for (selector, body) in &blocks {
            let shell_frame = selector.split(',').map(str::trim).any(|part| {
                matches!(part, ".topbar" | ".shell__body" | ".shell__main")
                    || part.starts_with(".shell__body--")
            });
            if !shell_frame {
                continue;
            }
            for prop in declares(body, &frame_props) {
                framed.push(format!("{selector} {{ {prop} }}"));
            }
        }
        assert!(
            framed.is_empty(),
            "the shell draws a frame around the page again: {framed:?}"
        );
        let chat = blocks
            .iter()
            .find(|(selector, _)| selector == ".page--chat")
            .map(|(_, body)| body.as_str())
            .expect("layouts/page.css has a `.page--chat` rule");
        let normalised = chat.split_whitespace().collect::<Vec<_>>().join(" ");
        for decl in [
            "background: var(--surface-1)",
            "border: 1px solid var(--border-color)",
            "border-radius: var(--radius-lg)",
            "overflow: hidden",
        ] {
            assert!(
                normalised.contains(decl),
                "the chat draws its own frame: `.page--chat` lacks `{decl}`: {chat}"
            );
        }
    }

    /// The body is the scroller, so it clips whatever its children paint
    /// outside it. It keeps room on every side: `--focus-reach` at the top
    /// (taken from the gap above it, so nothing moves) and `--shell-inset`
    /// at the sides and bottom. And the column's inset is ONE value: the
    /// column's padding, the body's counter-margin and the body's padding
    /// all read `--shell-inset` (redefined once for phones in tokens.css),
    /// so the content cannot drift off the title's edge at either width.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_body_keeps_room_for_a_focus_ring_on_every_side() {
        let normalise = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let blocks = css_leaf_blocks(super::css());
        // Every declaration of `props` on exactly `selector`, at any width.
        let decls = |selector: &str, props: &[&str]| -> Vec<(String, String)> {
            blocks
                .iter()
                .filter(|(s, _)| s == selector)
                .flat_map(|(_, body)| body.split(';'))
                .filter_map(|decl| decl.split_once(':'))
                .map(|(prop, value)| (prop.trim().to_ascii_lowercase(), normalise(value)))
                .filter(|(prop, _)| {
                    props
                        .iter()
                        .any(|p| prop == p || prop.starts_with(&format!("{p}-")))
                })
                .collect()
        };
        assert_eq!(
            decls(".shell__main", &["padding"]),
            vec![(
                "padding".to_string(),
                "var(--shell-inset) var(--shell-inset) 0".to_string()
            )],
            "the column's inset is --shell-inset, set once"
        );
        assert_eq!(
            decls(".shell__body", &["padding", "margin"]),
            vec![
                (
                    "margin".to_string(),
                    "calc(-1 * var(--focus-reach)) calc(-1 * var(--shell-inset)) 0".to_string()
                ),
                (
                    "padding".to_string(),
                    "var(--focus-reach) var(--shell-inset) var(--shell-inset)".to_string()
                ),
            ],
            "the body spans the column's padding and the gap's top --focus-reach, \
             and pads itself back by the same values"
        );

        // `--focus-reach` covers the shared keyboard ring: base.css's outline
        // width plus its offset.
        let tokens = parse_root_tokens(super::css());
        let reach = tokens
            .get("--focus-reach")
            .and_then(|v| css_length_px(v))
            .expect("tokens.css sets --focus-reach as a length");
        let ring = blocks
            .iter()
            .find(|(s, _)| s.starts_with(":where(") && s.ends_with(":focus-visible"))
            .map(|(_, body)| body.as_str())
            .expect("base.css has the shared :where(..):focus-visible ring");
        let px_of = |prop: &str| -> f64 {
            ring.split(';')
                .filter_map(|decl| decl.split_once(':'))
                .find(|(p, _)| p.trim() == prop)
                .and_then(|(_, v)| v.split_whitespace().find_map(css_length_px))
                .unwrap_or_else(|| panic!("the shared ring sets no {prop} length: {ring}"))
        };
        let needed = px_of("outline") + px_of("outline-offset");
        assert!(
            reach >= needed && reach > 0.0,
            "--focus-reach is {reach}px; the shared ring reaches {needed}px outside its element"
        );
    }

    /// The fields a page can put straight on the page background, and the
    /// palette trigger beside them. Each is the class itself, or the class
    /// with a state or modifier (`:hover`, `.error`), never a descendant.
    #[cfg(feature = "embed-assets")]
    const FIELD_CLASSES: &[&str] = &[
        ".form-input",
        ".form-select",
        ".form-textarea",
        ".topbar__palette",
    ];

    /// WCAG 1.4.11: a field's edge is what shows where it is, so it needs
    /// 3:1 against what surrounds it. The shell draws no white frame, so a
    /// field sits on a card (`--surface-1`) or straight on the page
    /// (`--surface-2`): every edge a field rule declares is measured on
    /// both, and every fill it declares is opaque. Disabled fields are
    /// exempt (1.4.11 excludes inactive components).
    #[cfg(feature = "embed-assets")]
    #[test]
    fn controls_are_visible_on_both_surfaces() {
        let tokens = parse_root_tokens(super::css());
        let surface = |name: &str| -> (u8, u8, u8) {
            let c = resolve_color(tokens.get(name).expect("surface token"), &tokens, 0)
                .expect("surface token resolves");
            composite_over(c, (255, 255, 255))
        };
        let surfaces = [
            ("--surface-1", surface("--surface-1")),
            ("--surface-2", surface("--surface-2")),
        ];
        let is_field = |part: &str| {
            FIELD_CLASSES.iter().any(|class| {
                part.strip_prefix(class).is_some_and(|rest| {
                    rest.is_empty()
                        || rest.starts_with(':')
                        || rest.starts_with('.')
                        || rest.starts_with('[')
                })
            })
        };
        let disabled = |part: &str| part.replace(":not(:disabled)", "").contains(":disabled");
        let mut wrong = Vec::new();
        let (mut edges, mut fills) = (0, 0);
        for (selector, body) in css_leaf_blocks(super::css()) {
            let parts: Vec<&str> = selector.split(',').map(str::trim).collect();
            if !parts.iter().all(|&p| is_field(p))
                || parts.iter().any(|&p| disabled(p) || p.contains("::"))
            {
                continue;
            }
            for decl in body.split(';') {
                let Some((prop, value)) = decl.split_once(':') else {
                    continue;
                };
                match prop.trim() {
                    "border" | "border-color" => {
                        let Some(edge) = value
                            .split_whitespace()
                            .rev()
                            .find_map(|t| resolve_color(t, &tokens, 0))
                        else {
                            wrong.push(format!("{selector}: cannot resolve `{}`", value.trim()));
                            continue;
                        };
                        edges += 1;
                        for (name, bg) in surfaces {
                            let ratio = contrast(&hex_of(composite_over(edge, bg)), &hex_of(bg));
                            if ratio < 3.0 {
                                wrong.push(format!(
                                    "{selector}: edge `{}` is {ratio:.2}:1 on {name}",
                                    value.trim()
                                ));
                            }
                        }
                    }
                    "background" | "background-color" => match resolve_color(value, &tokens, 0) {
                        Some(fill) if fill.3 == 255 => fills += 1,
                        Some(_) => wrong.push(format!(
                            "{selector}: a translucent fill shows the surface through it"
                        )),
                        None => {
                            wrong.push(format!("{selector}: cannot resolve `{}`", value.trim()))
                        }
                    },
                    _ => {}
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "fields that do not read on both surfaces:\n{}",
            wrong.join("\n")
        );
        assert!(
            edges >= 4 && fills >= 2,
            "only {edges} field edges and {fills} fills were measured; the selector match has drifted"
        );
    }

    /// The product wizard's footer is sticky over the scrolled steps, so it
    /// is opaque, and it paints the page background it sits on: the white it
    /// had matched the shell frame that is gone, and showed as a band.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_wizard_footer_paints_the_page_it_sticks_over() {
        let footer = css_leaf_blocks(super::css())
            .into_iter()
            .find(|(s, _)| s == ".product-wizard-actions")
            .map(|(_, body)| body.split_whitespace().collect::<Vec<_>>().join(" "))
            .expect("components/form.css has `.product-wizard-actions`");
        assert!(footer.contains("position: sticky"), "{footer}");
        assert!(footer.contains("background: var(--surface-2)"), "{footer}");
    }

    /// The declarations that change how a letter's case is drawn: any
    /// `text-transform`; the `font-variant` capitals (`small-caps`,
    /// `all-small-caps`, `petite-caps`, `all-petite-caps`, `unicase`,
    /// `titling-caps`), whether spelled through `font-variant-caps`,
    /// `font-variant` or the `font` shorthand; and the OpenType features
    /// that draw them (`font-feature-settings: "smcp"`, `"c2sc"`, `"pcap"`,
    /// `"c2pc"`, `"unic"`, `"titl"`). Each `(property, value)` is read with
    /// any `!important` stripped, case folded and its tokens resolved
    /// (`font-variant: var(--caps)`). A value that names a token nobody
    /// defines cannot be read, so it counts.
    #[cfg(feature = "embed-assets")]
    fn transforms_case(
        property: &str,
        value: &str,
        tokens: &std::collections::HashMap<String, String>,
    ) -> bool {
        const FEATURES: [&str; 6] = ["smcp", "c2sc", "pcap", "c2pc", "unic", "titl"];
        const CAPS: [&str; 6] = [
            "small-caps",
            "all-small-caps",
            "petite-caps",
            "all-petite-caps",
            "unicase",
            "titling-caps",
        ];
        let property = property.trim().to_ascii_lowercase();
        let value = value
            .split('!')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let reads_case = matches!(
            property.as_str(),
            "font-variant" | "font-variant-caps" | "font" | "font-feature-settings"
        );
        if property == "text-transform" {
            return true;
        }
        if !reads_case {
            return false;
        }
        let Some(value) = substitute_tokens(&value, tokens, 0) else {
            return true;
        };
        if property == "font-feature-settings" {
            return FEATURES.iter().any(|feature| value.contains(feature));
        }
        value
            .split_whitespace()
            .any(|word| CAPS.contains(&word.trim_matches(',')))
    }

    /// Every rule in `sheets` that draws case (see [`transforms_case`]),
    /// outside the sidebar.
    #[cfg(feature = "embed-assets")]
    fn case_transforms(sheets: &[(String, String)]) -> Vec<String> {
        let tokens = parse_root_tokens(super::css());
        let mut wrong = Vec::new();
        for (sheet, css) in sheets {
            for (selector, body) in css_leaf_blocks(css) {
                let transforms = body.split(';').any(|decl| {
                    decl.split_once(':')
                        .is_some_and(|(prop, value)| transforms_case(prop, value, &tokens))
                });
                let sidebar = selector
                    .split(',')
                    .all(|part| part.trim().starts_with(".sidebar__"));
                if transforms && !sidebar {
                    wrong.push(format!("{sheet}: {selector}"));
                }
            }
        }
        wrong
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_case_check_reads_every_way_css_draws_case() {
        let sheet = |css: &str| vec![("t.css".to_string(), css.to_string())];
        for css in [
            ".a { text-transform: uppercase; }",
            ".a { text-transform: capitalize; }",
            ".a { text-transform: lowercase; }",
            ".a { text-transform: none; }",
            ".a { TEXT-TRANSFORM: Uppercase !important; }",
            ".a { font-variant: small-caps; }",
            ".a { font-variant-caps: all-small-caps; }",
            ".a { font-variant: common-ligatures petite-caps; }",
            ".a { font: small-caps 600 1rem/1.2 sans-serif; }",
            r#".a { font-feature-settings: "smcp"; }"#,
            r#".a { font-feature-settings: "liga" 1, "c2sc" 1; }"#,
            ".a { font-variant: var(--nope); }",
            ".a { font-variant-caps: var(--nope, all-small-caps); }",
            "@media (min-width: 1px) { .a { text-transform: uppercase; } }",
            ".sidebar__x, .a { text-transform: uppercase; }",
        ] {
            assert_eq!(case_transforms(&sheet(css)).len(), 1, "{css}");
        }
        for css in [
            ".a { font-variant-numeric: tabular-nums; }",
            r#".a { font-feature-settings: "tnum"; }"#,
            ".a { font-variant: var(--text-sm); }",
            ".a { font: 600 1rem/1.2 sans-serif; }",
            ".sidebar__group-label { text-transform: uppercase; }",
        ] {
            assert!(case_transforms(&sheet(css)).is_empty(), "{css}");
        }
    }

    /// Design rule 4: case is the source's, never the stylesheet's. A label
    /// whose case CSS draws hides how its string is written (and capitals
    /// read as shouting): the content column writes sentence case and shows
    /// it as written, so no rule outside the sidebar transforms case, by any
    /// spelling ([`transforms_case`]). The sidebar's group labels are the
    /// one exception: the sidebar is outside the redesign. Covers the shared
    /// bundle and every block stylesheet; the same spellings in a script or
    /// a Rust-embedded `<style>` are refused by
    /// `nothing_outside_a_stylesheet_draws_case` below.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn content_column_never_transforms_case() {
        let wrong = case_transforms(&all_stylesheets());
        assert!(
            wrong.is_empty(),
            "a rule outside the sidebar draws case; write the label in sentence case at \
             its source instead:\n{}",
            wrong.join("\n")
        );
    }

    /// The other places a page can set case: a script (`el.style.textTransform`,
    /// a `style` string it writes) and a stylesheet or `style` attribute
    /// embedded in a Rust string. Production sources only: test modules
    /// spell the property out to test this very rule.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn nothing_outside_a_stylesheet_draws_case() {
        use crate::test_support::source_scan as scan;
        const SPELLINGS: [&str; 8] = [
            "text-transform",
            "textTransform",
            "small-caps",
            "fontVariant",
            "font-variant-caps",
            "font-feature-settings",
            "fontFeatureSettings",
            "smcp",
        ];
        let mut wrong = Vec::new();
        for file in scan::production_rust_sources() {
            let text = crate::ui::test_support::mask_rust_comments(&file.text);
            for (n, line) in text.lines().enumerate() {
                if SPELLINGS.iter().any(|s| line.contains(s)) {
                    wrong.push(format!("{}:{}: {}", file.rel, n + 1, line.trim()));
                }
            }
        }
        let scripts: Vec<_> = scan::shipped_scripts()
            .into_iter()
            .filter(|file| !scan::is_vendored_bundle(file))
            .collect();
        for file in &scripts {
            for (n, line) in file.text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") || code.starts_with('*') || code.starts_with("/*") {
                    continue;
                }
                if SPELLINGS.iter().any(|s| line.contains(s)) {
                    wrong.push(format!("{}:{}: {}", file.rel, n + 1, line.trim()));
                }
            }
        }
        assert!(
            scripts.len() > 30,
            "only {} scripts were read",
            scripts.len()
        );
        assert!(
            wrong.is_empty(),
            "case drawn outside a stylesheet; write the label in sentence case at its \
             source instead:\n{}",
            wrong.join("\n")
        );
    }

    /// A token (`--text-sm`, `--caps`) is defined once, in `tokens.css`'s
    /// `:root`, which is where the case and size guards resolve it from. A
    /// custom property declared in any other rule (`.x { --text-sm: 11px }`),
    /// or in a `:root` of any other sheet (a block's `:root { --text-sm: 11px
    /// }`, which the bundle reads after the tokens), would change what
    /// `var(--text-sm)` draws while the guards still read the token sheet's
    /// value. Read per source file, so the sheet is known.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn tokens_are_defined_only_in_the_token_sheet() {
        let mut wrong = Vec::new();
        let mut defined = 0;
        for sheet in crate::test_support::source_scan::stylesheets() {
            for (selector, body) in css_leaf_blocks(&sheet.text) {
                let declares = body
                    .split(';')
                    .any(|decl| decl.trim_start().starts_with("--"));
                if !declares {
                    continue;
                }
                if selector.trim() == ":root" && sheet.rel == "ui/styles/tokens.css" {
                    defined += 1;
                } else {
                    wrong.push(format!("{}: {selector}", sheet.rel));
                }
            }
        }
        assert!(defined > 0, "no tokens found in ui/styles/tokens.css");
        assert!(
            wrong.is_empty(),
            "custom properties declared outside tokens.css's :root:\n{}",
            wrong.join("\n")
        );
    }

    /// What a `font-size` value does to the text under it.
    #[cfg(feature = "embed-assets")]
    #[derive(Debug, PartialEq)]
    enum FontSize {
        /// An absolute size, in px.
        Px(f64),
        /// No smaller than what it inherits: `inherit`, `1em`, `larger`, `100%`.
        NoSmaller,
        /// Smaller than what it inherits: `0.9em`, `85%`, `smaller`.
        Shrinks,
    }

    /// `value` with every `var(--x)` (and `var(--x, fallback)`) replaced by
    /// the token's own value, recursively; `None` when a token is unknown.
    #[cfg(feature = "embed-assets")]
    fn substitute_tokens(
        value: &str,
        tokens: &std::collections::HashMap<String, String>,
        depth: u8,
    ) -> Option<String> {
        if depth > 8 {
            return None;
        }
        let Some(start) = value.find("var(") else {
            return Some(value.to_string());
        };
        let mut level = 0;
        let mut end = None;
        for (i, c) in value[start + 4..].char_indices() {
            match c {
                '(' => level += 1,
                ')' if level == 0 => {
                    end = Some(start + 4 + i);
                    break;
                }
                ')' => level -= 1,
                _ => {}
            }
        }
        let end = end?;
        let args = split_top_level(&value[start + 4..end]);
        let name = args.first()?.trim();
        let resolved = match tokens.get(name) {
            Some(token) => substitute_tokens(token, tokens, depth + 1)?,
            None => substitute_tokens(args.get(1)?, tokens, depth + 1)?,
        };
        let rest = substitute_tokens(&value[end + 1..], tokens, depth)?;
        Some(format!("{}{resolved}{rest}", &value[..start]))
    }

    /// What a `font-size` value (or the size in a `font` shorthand) does,
    /// tokens resolved; `None` when it cannot be read, which the guard
    /// reports rather than passes.
    #[cfg(feature = "embed-assets")]
    fn font_size(
        value: &str,
        tokens: &std::collections::HashMap<String, String>,
    ) -> Option<FontSize> {
        let value = value
            .split('!')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let value = substitute_tokens(&value, tokens, 0)?;
        let value = value.trim();
        match value {
            "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "medium" | "larger"
            | "large" | "x-large" | "xx-large" | "xxx-large" => return Some(FontSize::NoSmaller),
            "smaller" | "small" | "x-small" | "xx-small" => return Some(FontSize::Shrinks),
            _ => {}
        }
        let relative = |unit: &str, one: f64| -> Option<FontSize> {
            let n: f64 = value.strip_suffix(unit)?.trim().parse().ok()?;
            Some(if n < one {
                FontSize::Shrinks
            } else {
                FontSize::NoSmaller
            })
        };
        if !value.ends_with("rem") {
            if let Some(size) = relative("em", 1.0).or_else(|| relative("%", 100.0)) {
                return Some(size);
            }
        }
        if value.contains('%') || (value.contains("em") && !value.contains("rem")) {
            // A relative size inside a calc(): not something this reads.
            return None;
        }
        css_length_px(value).map(FontSize::Px)
    }

    /// The size a `font` shorthand sets: the token before any `/line-height`
    /// that reads as a size. `None` when the shorthand sets none
    /// (`font: inherit`), which is no change.
    #[cfg(feature = "embed-assets")]
    fn shorthand_size(value: &str) -> Option<String> {
        const KEYWORDS: [&str; 10] = [
            "xx-small",
            "x-small",
            "small",
            "medium",
            "large",
            "x-large",
            "xx-large",
            "xxx-large",
            "smaller",
            "larger",
        ];
        let value = value.split('!').next().unwrap_or("");
        let mut depth = 0;
        let mut token = String::new();
        let mut tokens = Vec::new();
        for c in value.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                c if c.is_whitespace() && depth == 0 => {
                    tokens.push(std::mem::take(&mut token));
                    continue;
                }
                _ => {}
            }
            token.push(c);
        }
        tokens.push(token);
        tokens.into_iter().find_map(|token| {
            let size = token.split('/').next().unwrap_or("").to_ascii_lowercase();
            // A bare number is a weight (`600`) or a line height, never a
            // size: a size has a unit.
            let has_unit = size.ends_with(|c: char| c.is_ascii_alphabetic() || c == '%');
            let reads_as_size = (size.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                && has_unit)
                || size.starts_with("var(")
                || size.starts_with("calc(")
                || size.starts_with("clamp(")
                || size.starts_with("max(")
                || size.starts_with("min(")
                || KEYWORDS.contains(&size.as_str());
            (reads_as_size && !size.is_empty()).then_some(size)
        })
    }

    /// The only text allowed under 14px (design rule 5's exemption list,
    /// P8), each by the exact selector that sets its size and why. A rule
    /// sets a size under 14px only when EVERY selector in its list is here,
    /// so a running-text selector that shares a small rule with an exempt
    /// one (`.chart__yaxis, .chart__table td { … }`) fails.
    #[cfg(feature = "embed-assets")]
    const SMALL_TEXT_EXEMPT: &[(&str, &str)] = &[
        (".badge", "a badge (the pill, not running text)"),
        (".topbar__palette kbd", "a keyboard key"),
        (".chart__yaxis", "a chart's axis ticks"),
        (".chart__range", "a chart's range ticks"),
        (".callout__code", "a code chip"),
        (".bootstrap-hint code", "a code chip"),
        (
            ".public-page__content code",
            "a code chip (0.9em of its text)",
        ),
        (".db-sql__input", "a code textarea (the SQL editor)"),
        (".dev-workspace code", "a code chip in the dev workspace"),
        ("#dev-console-schema", "a code block (a tool's JSON schema)"),
        ("#dev-console-result", "a code block (a tool's JSON result)"),
        ("#dev-log", "a code block (the compiler's log)"),
        (
            "#dev-console-args",
            "a code textarea (a tool's JSON arguments)",
        ),
        ("#dev-editor-text", "a code textarea (the file editor)"),
        (
            "#dev-suggested-prompt",
            "a code block (the agent prompt to copy)",
        ),
        // The sidebar is outside the redesign.
        (".sidebar__group-label", "the sidebar"),
        (".sidebar__user-role", "the sidebar"),
        (
            ".profile-menu-role",
            "the sidebar's profile menu (ui/sidebar.rs)",
        ),
        (
            ".avatar--sm",
            "the sidebar's avatar initial (ui/sidebar.rs)",
        ),
    ];

    /// Every rule in `sheets` that sets text under 14px without being on
    /// [`SMALL_TEXT_EXEMPT`] (or whose size cannot be read), and every
    /// exemption no rule needs any more. Over any stylesheets, so a fixture
    /// can pin it.
    #[cfg(feature = "embed-assets")]
    fn small_text(
        sheets: &[(String, String)],
        tokens: &std::collections::HashMap<String, String>,
    ) -> (Vec<String>, Vec<&'static str>, usize) {
        let normalise = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut wrong = Vec::new();
        let mut needed: std::collections::BTreeSet<&str> = Default::default();
        let mut sizes = 0;
        for (sheet, css) in sheets {
            for (selector, body) in css_leaf_blocks(css) {
                for decl in body.split(';') {
                    let Some((prop, value)) = decl.split_once(':') else {
                        continue;
                    };
                    const SYSTEM_FONTS: [&str; 6] = [
                        "caption",
                        "icon",
                        "menu",
                        "message-box",
                        "small-caption",
                        "status-bar",
                    ];
                    let value = match prop.trim().to_ascii_lowercase().as_str() {
                        "font-size" => value.trim().to_string(),
                        // A system font takes the platform's size, often
                        // under 14px, which nothing here can read.
                        "font"
                            if SYSTEM_FONTS.contains(
                                &value
                                    .split('!')
                                    .next()
                                    .unwrap_or("")
                                    .trim()
                                    .to_ascii_lowercase()
                                    .as_str(),
                            ) =>
                        {
                            sizes += 1;
                            wrong.push(format!(
                                "{sheet}: {selector}: font {} takes the platform's size",
                                value.trim()
                            ));
                            continue;
                        }
                        "font" => match shorthand_size(value) {
                            Some(size) => size,
                            None => continue,
                        },
                        _ => continue,
                    };
                    sizes += 1;
                    let small = match font_size(&value, tokens) {
                        Some(FontSize::Px(px)) => px < 14.0,
                        Some(FontSize::NoSmaller) => false,
                        Some(FontSize::Shrinks) => true,
                        None => {
                            wrong.push(format!(
                                "{sheet}: {selector}: font-size {value} cannot be measured"
                            ));
                            continue;
                        }
                    };
                    if !small {
                        continue;
                    }
                    let parts: Vec<String> = selector.split(',').map(normalise).collect();
                    let exempt: Vec<Option<&'static str>> = parts
                        .iter()
                        .map(|part| {
                            SMALL_TEXT_EXEMPT
                                .iter()
                                .find(|(s, _)| *s == part)
                                .map(|(s, _)| *s)
                        })
                        .collect();
                    if exempt.iter().all(Option::is_some) {
                        needed.extend(exempt.into_iter().flatten());
                    } else {
                        wrong.push(format!(
                            "{sheet}: {selector}: font-size {value} is under 14px"
                        ));
                    }
                }
            }
        }
        let stale = SMALL_TEXT_EXEMPT
            .iter()
            .map(|(s, _)| *s)
            .filter(|s| !needed.contains(s))
            .collect();
        (wrong, stale, sizes)
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_size_check_reads_every_way_css_sets_a_size() {
        let tokens = parse_root_tokens(super::css());
        let measure = |css: &str| small_text(&[("t.css".to_string(), css.to_string())], &tokens);
        for css in [
            ".a { font-size: 13px; }",
            ".a { font-size: 0.75rem; }",
            ".a { font-size: var(--text-xs); }",
            ".a { font-size: var(--nope, 12px); }",
            ".a { font-size: 0.9em; }",
            ".a { font-size: 85%; }",
            ".a { font-size: smaller; }",
            ".a { font-size: small; }",
            ".a { FONT-SIZE: 12px !important; }",
            ".a { font-size: calc(var(--text-sm) - 2px); }",
            ".a { font: 600 12px/1.4 sans-serif; }",
            ".a { font: italic var(--text-xs) sans-serif; }",
            ".a { font-size: calc(1em - 2px); }",
            ".a { font: caption; }",
            ".a { font: small-caption; }",
            "@media (min-width: 1px) { .a { font-size: 12px; } }",
            // A running-text selector sharing an exempt rule.
            ".badge, .chart__table td { font-size: 12px; }",
        ] {
            let (wrong, _, _) = measure(css);
            assert_eq!(wrong.len(), 1, "{css}: {wrong:?}");
        }
        for css in [
            ".a { font-size: var(--text-sm); }",
            ".a { font-size: 1em; }",
            ".a { font-size: inherit; }",
            ".a { font-size: larger; }",
            ".a { font: inherit; }",
            ".a { font: 600 var(--text-base)/1.4 sans-serif; }",
            ".a { font-size: max(12px, 1rem); }",
            ".badge { font-size: 12px; }",
        ] {
            let (wrong, _, _) = measure(css);
            assert!(wrong.is_empty(), "{css}: {wrong:?}");
        }
        let (_, stale, _) = measure(".badge { font-size: 12px; }");
        assert!(!stale.contains(&".badge"), "{stale:?}");
        assert!(stale.contains(&".callout__code"), "{stale:?}");
    }

    /// Design rule 5: running text is 14px (`--text-sm`) or larger. Every
    /// `font-size` (and `font` shorthand size) in the bundle and every block
    /// stylesheet, tokens resolved, is 14px or more, does not shrink what it
    /// inherits (`0.9em`, `85%`, `smaller`), or sits on a rule whose every
    /// selector is on [`SMALL_TEXT_EXEMPT`]. The page's own size is 14px or
    /// more, so text that states no size inherits a legal one. A size this
    /// cannot read fails, and so does an exemption no rule needs.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn running_text_is_at_least_14px() {
        let tokens = parse_root_tokens(super::css());
        let (wrong, stale, sizes) = small_text(&all_stylesheets(), &tokens);
        assert!(
            wrong.is_empty(),
            "text under 14px that is not on SMALL_TEXT_EXEMPT:\n{}",
            wrong.join("\n")
        );
        assert!(
            stale.is_empty(),
            "SMALL_TEXT_EXEMPT entries no rule needs any more -- remove them: {stale:?}"
        );
        assert!(sizes > 150, "only {sizes} font sizes were read");
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn chrome_js_carries_the_palette_section() {
        let js = super::chrome_js();
        assert!(js.contains("cmdk"));
        assert!(js.contains("Meta+K") || js.contains("metaKey"));
        assert!(js.contains("(function "));
        // Idempotent guard: the section must survive being evaluated twice.
        assert!(js.contains("__cmdkInit"));
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn chrome_js_drawer_section_handles_open_close_esc_and_navlink() {
        let js = super::chrome_js();
        assert!(js.contains("'drawer-open'"));
        assert!(js.contains("'drawer-close'"));
        assert!(js.contains("'Escape'"));
        assert!(js.contains(".sidebar a"));
        assert!(js.contains("data-drawer-open"));
        // Self-invoking + idempotent guard.
        assert!(js.contains("__drawerInit"));
    }

    /// The inverse of the pin PR #46 shipped. That one required `openModal`
    /// and `closeModal` to be top-level declarations, because pages reached
    /// them from `onclick` attribute strings and an IIFE would have made them
    /// silently dead. Those attributes are `data-action="modal-open"` /
    /// `"modal-close"` now, read by the delegated listener in the same
    /// section, and the htmx response-header channel covers the rest — so the
    /// helpers are internal, and re-exposing them would be a global with no
    /// caller. This is the same coverage pointed the other way, not coverage
    /// dropped: what it guards is that the modal section still handles every
    /// way a modal is opened or closed.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn chrome_js_owns_the_modal_verbs_without_exposing_globals() {
        let js = super::chrome_js();
        assert!(
            js.contains("if (window.__modalInit) return;"),
            "the modal section must be a guarded IIFE"
        );
        // Matched on the name alone, at column zero, rather than on one exact
        // spelling: `function openModal (id) {` and `function openModal(id){`
        // are the same global, and pinning a single spelling would let a
        // re-globalised helper back in on a whitespace change. The assignment
        // forms are covered too, because `window.openModal = …` is just as
        // global as a declaration.
        for name in ["openModal", "closeModal"] {
            let declaration = format!("function {name}");
            assert!(
                !js.lines().any(|l| l.starts_with(&declaration)),
                "{name} must not be a top-level (global) function declaration"
            );
            let assignment = format!("window.{name}");
            assert!(
                !js.contains(&assignment),
                "{name} must not be published on `window` either"
            );
        }
        for verb in [
            "\"modal-open\"",
            "\"modal-close\"",
            "\"reveal-toggle\"",
            "\"copy-text\"",
            "\"mirror-value\"",
        ] {
            assert!(js.contains(verb), "chrome must handle the {verb} verb");
        }
        for hook in [
            // Modals are native dialogs: opened modally, and noticed closing
            // however they closed (Esc, Cancel, a trigger) so focus goes back.
            "showModal()",
            "addEventListener(\"close\"",
            "addEventListener(\"cancel\"",
            "data-submit-on-enter",
        ] {
            assert!(js.contains(hook), "chrome must handle {hook}");
        }
        // Both directions of the htmx response-header channel: `closeModal`
        // was already there, `openModal` replaced the four auto-show scripts.
        for event in ["\"closeModal\"", "\"openModal\""] {
            assert!(
                js.contains(&format!("document.body.addEventListener({event}")),
                "chrome must listen for the {event} htmx trigger"
            );
        }
    }

    /// One asset, one hash, one `<script src>`: the four raw-string
    /// accessors this replaced are gone, and nothing may reintroduce an
    /// inline chrome script under a new name.
    #[test]
    fn chrome_js_url_has_content_hash() {
        let url = super::chrome_js_url();
        assert!(url.starts_with("/b/static/chrome-"), "{url}");
        assert!(url.ends_with(".js"));
        let hash = url
            .trim_start_matches("/b/static/chrome-")
            .trim_end_matches(".js");
        assert_eq!(hash.len(), 8, "expected 8-char short hash, got: {hash}");
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    /// The shared asset module must not know any block's assets. `bytes()`
    /// resolves a block-owned key only by falling through to the block that
    /// declares it (`blocks::static_asset_bytes`), which is what removed the
    /// four `#[cfg(feature = "block-…")]` arms this module used to carry.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn the_shared_half_owns_no_block_asset() {
        for logical in [
            "marked.min.js",
            "purify.min.js",
            "llm-chat.js",
            "files-browser.js",
        ] {
            assert!(
                super::shared_bytes(logical).is_none(),
                "{logical} is a block's asset; the shared module must not embed it"
            );
        }
    }

    #[test]
    fn manifest_covers_core_assets_with_hashed_filenames() {
        let by_logical = |k: &str| super::ASSETS.iter().find(|e| e.logical == k);
        for key in ["app.css", "htmx.min.js", "favicon.ico", "itim-latin.woff2"] {
            let e = by_logical(key).unwrap_or_else(|| panic!("manifest missing {key}"));
            assert!(e.len > 0, "{key} has zero length");
            // `app.css` -> `app-a1b2c3d4.css`: stem, dash, 8 hex chars, extension.
            let stem = key.split_once('.').unwrap().0;
            let rest = e
                .filename
                .strip_prefix(stem)
                .expect("filename keeps its stem");
            let hash = &rest[1..9];
            assert_eq!(hash.len(), 8);
            assert!(
                hash.chars().all(|c| c.is_ascii_hexdigit()),
                "{key}: {hash} not hex"
            );
        }
    }

    /// Below a body that ends before its page does, the document's own
    /// background shows, which a public page's is not. So no rule makes a body
    /// exactly as high as something, and every one is a screen high at least.
    #[cfg(feature = "embed-assets")]
    #[test]
    fn a_body_is_as_high_as_what_is_on_it() {
        let blocks = css_leaf_blocks(super::css());
        let mut at_least = Vec::new();
        for (selectors, declarations) in &blocks {
            let of_a_body = selectors.split(',').map(str::trim).any(|selector| {
                let last = selector.rsplit([' ', '>']).next().unwrap_or_default();
                last == "body" || last.starts_with(".public-page-body")
            });
            if !of_a_body {
                continue;
            }
            for declaration in declarations.split(';') {
                let Some((property, value)) = declaration.split_once(':') else {
                    continue;
                };
                assert_ne!(property.trim(), "height", "{selectors}");
                if property.trim() == "min-height" {
                    at_least.push(value.trim().to_string());
                }
            }
        }
        assert_eq!(at_least, ["100%", "100vh"]);
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn css_bundle_includes_all_layers_in_order() {
        let s = super::css();
        // Tokens must precede every consumer so custom properties are defined
        // before use; layouts come last so they can override component defaults.
        // This guard is what keeps Task 5's split honest — it must pass both
        // before and after the files are reorganised.
        let tokens = s.find("--primary-color").expect("tokens layer missing");
        let button = s.find(".btn").expect("button layer missing");
        let shell = s.find(".shell").expect("shell layout missing");
        assert!(tokens < button, "tokens must precede components");
        assert!(button < shell, "components must precede layouts");
        for marker in [
            ".card",
            ".data-table",
            ".badge",
            ".modal",
            ".toast",
            ".palette",
            ".stat-row",
            ".chart__plot",
            ".callout",
            ".auth-split",
        ] {
            assert!(s.contains(marker), "missing layer marker: {marker}");
        }
    }

    #[test]
    fn base_url_defaults_to_static_prefix() {
        // No IMPRESSPRESS_ASSET_BASE_URL in the test environment.
        assert_eq!(super::base_url(), "/b/static/");
    }

    #[test]
    fn set_base_url_override_is_idempotent() {
        // Exercises `BASE_URL_OVERRIDE` in isolation — never calls
        // `base_url()` itself, whose own `OnceLock` is claimed by
        // `base_url_defaults_to_static_prefix` and must not be touched by
        // any other test in this process (tests share one process and
        // `base_url()`'s result is cached forever after its first call).
        super::set_base_url_override(Some("https://first.example/".to_string()));
        super::set_base_url_override(Some("https://second.example/".to_string()));
        assert_eq!(
            super::BASE_URL_OVERRIDE.get().cloned().flatten(),
            Some("https://first.example/".to_string()),
            "a later call must not clobber the first-set override"
        );
    }

    #[test]
    fn url_joins_base_and_hashed_filename() {
        let u = super::url("app.css");
        assert!(u.starts_with("/b/static/app-"), "unexpected url: {u}");
        assert!(u.ends_with(".css"), "unexpected url: {u}");
    }

    #[test]
    fn cdn_base_template_is_versioned_and_slash_terminated() {
        let t = super::DEFAULT_CDN_BASE_TEMPLATE;
        assert!(t.starts_with("https://cdn.impresspress.org/ui/v"));
        assert!(
            t.ends_with('/'),
            "base must end in / so joins are plain concatenation"
        );
        assert!(
            t.contains(env!("CARGO_PKG_VERSION")),
            "base must pin the crate version"
        );
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn embedded_bytes_agree_with_the_manifest() {
        // The manifest always lists every asset file on disk (build.rs panics
        // on a missing one), but the bytes behind a block-owned key are only
        // compiled in when that block is — under a lean build `marked.min.js`
        // and friends are simply absent. So: every asset that IS compiled in
        // must match its manifest length...
        for e in super::ASSETS {
            if let Some(b) = super::bytes(e.logical) {
                assert_eq!(
                    b.len(),
                    e.len,
                    "{} length disagrees with manifest",
                    e.logical
                );
            }
        }
        // ...and the assets that are never feature-gated must always be there.
        for logical in [
            "app.css",
            "htmx.min.js",
            "chrome.js",
            "webmcp.js",
            "favicon.ico",
            "itim-latin.woff2",
            "itim-latin-ext.woff2",
            "impresspress-logo.png",
            "impresspress-logo-2x.png",
        ] {
            assert!(
                super::bytes(logical).is_some(),
                "core asset missing: {logical}"
            );
        }
    }

    /// The "no-embed build" case the branch's spec called for and never got:
    /// assert the asset bytes are genuinely absent when `embed-assets` is
    /// off, not merely unreferenced-and-hopefully-linker-stripped.
    ///
    /// The strongest form of that guarantee is structural, not a runtime
    /// assertion: [`bytes`] and [`css`] are themselves `#[cfg(feature =
    /// "embed-assets")]`-gated (as of this fix), so under this cfg neither
    /// function -- nor the `include_bytes!`/`include_str!` literals inside
    /// them -- exists in the compiled crate at all; the compiler enforces
    /// it, the linker never has to. This test (only compiled under the
    /// opposite cfg from `embedded_bytes_agree_with_the_manifest` above)
    /// documents and exercises the other half of that contract: the
    /// manifest-driven URL surface -- what a lean build actually needs to
    /// keep working, e.g. to point at R2 or the CDN -- has no dependency on
    /// embedded bytes and still resolves every asset to a valid
    /// content-hashed URL.
    #[cfg(not(feature = "embed-assets"))]
    #[test]
    fn no_embed_build_has_no_asset_bytes_only_the_manifest() {
        assert!(
            !super::ASSETS.is_empty(),
            "build.rs still populates the manifest without embed-assets"
        );
        for e in super::ASSETS {
            // The filename carries its own content hash (baked in by
            // build.rs from the source file's bytes, at *build* time -- this
            // does not require `embed-assets`, which only controls whether
            // those bytes are additionally compiled into the *runtime*
            // binary). `url()` must still resolve it correctly.
            let u = super::url(e.logical);
            assert!(
                u.ends_with(e.filename),
                "{}: url {u} does not end in its own filename",
                e.logical
            );
        }
    }

    #[cfg(feature = "embed-assets")]
    #[test]
    fn manifest_font_names_appear_in_css_bundle_as_relative_urls() {
        let css = super::css();
        for key in ["itim-latin.woff2", "itim-latin-ext.woff2"] {
            let e = super::ASSETS.iter().find(|e| e.logical == key).unwrap();
            assert!(
                css.contains(&format!("url('{}')", e.filename)),
                "{key} url not rewritten"
            );
        }
        assert!(!css.contains("__ITIM_LATIN_URL__"), "placeholder survived");
        assert!(
            !css.contains("/b/static/"),
            "font url must be relative, not absolute"
        );
    }

    /// The script served at `/b/static/webmcp-{hash}.js` is the COMPOSED one:
    /// the shared core fragment and the tail inside a single IIFE.
    ///
    /// `build.rs` does that composition, so this pins the artifact rather than
    /// a runtime function. Neither half is a valid script alone — the tail
    /// calls `toolOptions` and `buildRequest`, which only exist in the core —
    /// so serving either one raw would be a broken page, silently.
    #[test]
    fn webmcp_js_is_the_core_and_tail_composed_into_one_iife() {
        let js = super::webmcp_js();
        assert!(
            js.starts_with("(function () {\n  'use strict';"),
            "composed script must start with the IIFE: {js:.60}"
        );
        assert!(
            js.contains("function buildRequest"),
            "core fragment's buildRequest is missing"
        );
        assert!(
            js.contains("function toolOptions"),
            "core fragment's toolOptions is missing"
        );
        assert!(
            js.contains("__impresspressWebmcp"),
            "tail's window.__impresspressWebmcp is missing"
        );
        assert!(
            js.trim_end().ends_with("})();"),
            "composed script must end with the IIFE close"
        );
        assert_eq!(
            js.matches("'use strict';").count(),
            1,
            "one strict directive, not one per half"
        );
    }

    /// The manifest's hash for `webmcp.js` is the hash of the bytes actually
    /// served.
    ///
    /// This is the whole reason composition moved into `build.rs`. Composing
    /// at runtime and hashing the raw tail would advertise
    /// `/b/static/webmcp-{hash}.js` for content that hash never described, and
    /// a cache would then hold the wrong script under a URL that claims to be
    /// immutable.
    #[test]
    fn webmcp_manifest_hash_describes_the_composed_bytes() {
        let served = super::webmcp_js().as_bytes();
        let entry = super::entry("webmcp.js");
        assert_eq!(
            entry.len,
            served.len(),
            "manifest length does not match the served script"
        );
        assert!(
            super::webmcp_js_url().ends_with(&format!("webmcp-{}.js", entry.hash)),
            "url must embed the manifest hash: {}",
            super::webmcp_js_url()
        );
    }

    /// The module variant puts the imports first and leaves the IIFE alone.
    ///
    /// Composed here from a stub tail rather than through `dev_js()`, so this
    /// pins the FUNCTION's contract: whatever a caller passes as `imports`
    /// comes out ahead of an IIFE wrapped exactly the way `build.rs` wraps the
    /// classic script. `tests/dev_page.rs` pins the other end — that the
    /// `/b/dev` script really is composed this way and really is served as a
    /// module.
    #[test]
    #[cfg(feature = "block-dev")]
    fn compose_webmcp_module_puts_the_imports_before_an_unchanged_iife() {
        let module = super::compose_webmcp_module("import { X } from '/x.js';", "var used = X;");
        assert!(
            module.starts_with("import { X } from '/x.js';\n(function () {\n  'use strict';\n"),
            "imports must precede the IIFE: {module:.80}"
        );
        assert!(module.trim_end().ends_with("})();"));
        assert_eq!(
            module.matches("'use strict';").count(),
            1,
            "one strict directive, not one per half"
        );
        assert!(
            module.contains("function buildRequest") && module.contains("function toolOptions"),
            "the module variant must carry the same core fragment"
        );
    }
}
