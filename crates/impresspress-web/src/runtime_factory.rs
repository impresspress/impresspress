//! Builds a booted [`wafer_run::Wafer`] through `impresspress-browser`'s boot
//! funnel ([`impresspress_browser::boot`]), adding what is this app's: its
//! security headers, its seeds ([`crate::config::WebSeeds`]) and the
//! sandbox's block, routes and generation blocks.
//!
//! Cold start builds once with no dynamic blocks; an activation that changes
//! the block set builds again with the new set and swaps the runtime (see
//! `site_runtime`). Every build goes through [`RuntimeFactory::build`],
//! parameterised by the dynamic block set — so the second build is the *same*
//! build, not a hand-kept copy of it.
//!
//! The browser services ([`BrowserServices`]) are constructed once and shared
//! by every runtime the factory builds. That is what keeps a rebuild cheap
//! and, more importantly, what keeps the seeded JWT secret and the loaded
//! config alive across a swap: the crypto service and `ConfigService` the new
//! runtime gets are the same allocations the old one held.

#[cfg(feature = "browser-site-runtime")]
use std::sync::Arc;

use impresspress_browser::boot::BrowserServices;
#[cfg(feature = "browser-site-runtime")]
use impresspress_core::blocks::dev::{DevShared, DynamicBlockSpec};
#[cfg(feature = "browser-site-runtime")]
use impresspress_core::routing::RouteAccess;
use impresspress_core::sandbox_mode::SandboxMode;
use wasm_bindgen::prelude::*;

/// One dynamically-registered guest: its manifest entry plus the already-loaded
/// block. Loading (wasmi instantiation over the stored artifact) is the
/// caller's job — the factory only registers what it is handed, so a guest that
/// fails to load never reaches a `Wafer` at all.
#[cfg(feature = "browser-site-runtime")]
pub type DynamicBlock = (DynamicBlockSpec, Arc<dyn wafer_run::Block>);

/// Placeholder element type for builds without `browser-site-runtime`.
///
/// Uninhabited on purpose: without the feature the sandbox's runtime cannot
/// exist, so the only slice that can be constructed is the empty one. `build(&[])` therefore
/// compiles unchanged in both configurations without the call site growing a
/// `#[cfg]`, and no "the feature is off but we still handled a dynamic block"
/// path can be written by accident.
#[cfg(not(feature = "browser-site-runtime"))]
pub enum DynamicBlock {}

/// The routes [`RuntimeFactory::build`] registers for the `impresspress/dev`
/// block, in the order the router must be given them:
/// `blocks::dev::WORKSPACE_ROUTES` when the workspace is compiled in
/// ([`SandboxMode::COMPILED`]), and none otherwise.
///
/// `build` iterates exactly this, so the const assertions below state what
/// the runtime actually routes, not a parallel belief about it. In a site
/// build the empty answer holds twice over: `impresspress-core` without
/// `block-dev` has no `WORKSPACE_ROUTES` to name, so no branch of this
/// function can return one.
#[cfg(feature = "browser-site-runtime")]
const fn workspace_routes() -> &'static [(&'static str, RouteAccess)] {
    #[cfg(feature = "browser-devtools")]
    if SandboxMode::COMPILED.workspace() {
        return impresspress_core::blocks::dev::WORKSPACE_ROUTES;
    }
    &[]
}

// This crate's features against the mode `impresspress-core` compiled.
// `SandboxMode::COMPILED` reads the core's `site-runtime`/`block-dev`, which
// `browser-site-runtime`/`browser-devtools` forward to; these blocks check,
// in each of this crate's three configurations, that the forwarding holds —
// that the mode the runtime declares (`impresspress-browser`'s
// `compiled_sandbox_mode()` and its custom section) is the one this crate's
// own `#[cfg(feature = …)]` code was compiled for — and what the factory
// routes for it. Checked by rustc in the configuration actually being built
// rather than by a unit test passing hand-written values: `impresspress-web`
// does not compile for the host at all (every module reaches into
// `impresspress_browser`'s `#[cfg(target_arch = "wasm32")]` items), so a
// `#[test]` here would never execute; these `const` assertions do, on every
// `cargo check --target wasm32-unknown-unknown` of each configuration — CI's
// three wasm32 clippy steps (no features, `browser-site-runtime`,
// `browser-devtools`) and its wasm builds. The predicates themselves are
// asserted beside the enum, in `impresspress_core::sandbox_mode`.
// One block per configuration; exactly one of them compiles in any build.

// --- no sandbox: nothing -----------------------------------------------------
#[cfg(not(feature = "browser-site-runtime"))]
const _: () = {
    assert!(matches!(SandboxMode::COMPILED, SandboxMode::Absent));
    assert!(!SandboxMode::COMPILED.runtime_present());
    assert!(!SandboxMode::COMPILED.workspace());
};

// --- site build: the runtime half, and no workspace route ------------------
#[cfg(all(feature = "browser-site-runtime", not(feature = "browser-devtools")))]
const _: () = {
    assert!(matches!(SandboxMode::COMPILED, SandboxMode::Site));
    // The runtime half is live (`site_runtime::attach` relies on this), the
    // workspace is not.
    assert!(SandboxMode::COMPILED.runtime_present());
    assert!(!SandboxMode::COMPILED.workspace());
    // And so the factory routes nothing of the workspace: no `/b/dev`, no
    // `/b/dev/enter`. The router legs of `impresspress-core`'s
    // `tests/site_runtime.rs::no_workspace_path_answers` test only that
    // test's fixture; this is the function production's registration loop
    // (`RuntimeFactory::build`) iterates.
    assert!(workspace_routes().is_empty());
};

// --- devtools build: both halves, and every workspace route ----------------
#[cfg(feature = "browser-devtools")]
const _: () = {
    assert!(matches!(SandboxMode::COMPILED, SandboxMode::Workspace));
    assert!(SandboxMode::COMPILED.runtime_present());
    assert!(SandboxMode::COMPILED.workspace());
    assert!(workspace_routes().len() == impresspress_core::blocks::dev::WORKSPACE_ROUTES.len());
    assert!(!impresspress_core::blocks::dev::WORKSPACE_ROUTES.is_empty());
};

/// The browser platform services plus this app's additions to every runtime
/// built over them.
pub struct RuntimeFactory {
    services: BrowserServices,
    /// The sandbox control plane, once it has been installed. `None` until
    /// `site_runtime::attach` installs it, which it does before the first
    /// build (see that function).
    #[cfg(feature = "browser-site-runtime")]
    pub(crate) dev: Option<Arc<DevShared>>,
}

impl RuntimeFactory {
    /// A factory over `services`, constructed once per service worker.
    pub fn new(services: BrowserServices) -> Self {
        Self {
            services,
            #[cfg(feature = "browser-site-runtime")]
            dev: None,
        }
    }

    /// Install the sandbox control plane. Every runtime built after this point
    /// carries the `impresspress/dev` block and the WRAP grant it needs on the
    /// published site — and, in a `browser-devtools` build
    /// ([`SandboxMode::Workspace`]), its `/b/dev` routes (`workspace_routes`).
    #[cfg(feature = "browser-site-runtime")]
    pub fn with_dev(mut self, dev: Arc<DevShared>) -> Self {
        self.dev = Some(dev);
        self
    }

    /// Whether blocks compile in the workspace this factory builds runtimes
    /// for: what its bundle offers (`blocks::dev::Offer::compiles`).
    ///
    /// Asked only where [`SandboxMode::COMPILED`] is a workspace. A build of
    /// any other mode has no offer to read, and the answer there is a
    /// constant too.
    fn compiles(&self) -> bool {
        #[cfg(feature = "browser-devtools")]
        let compiles = self
            .dev
            .as_ref()
            .is_some_and(|dev| dev.workspace.offer.compiles());
        #[cfg(not(feature = "browser-devtools"))]
        let compiles = false;
        compiles
    }

    /// Build + boot one runtime. `dynamic` is empty on cold start.
    ///
    /// Returns the booted `Wafer`; the caller decides whether this runtime
    /// becomes the live one (`store_wafer`) or replaces one (`replace_wafer`).
    pub async fn build(&self, dynamic: &[DynamicBlock]) -> Result<wafer_run::Wafer, JsValue> {
        #[cfg(not(feature = "browser-site-runtime"))]
        let _ = dynamic;

        // The funnel's pre-configured builder: the browser services, the
        // block settings an earlier boot left, the infrastructure config and
        // the shared config source. See `BrowserServices::builder`.
        //
        // The `mut` here bites under `browser-site-runtime`: the sandbox's
        // runtime half registers the dev block and the generation's own blocks.
        #[cfg_attr(
            not(feature = "browser-site-runtime"),
            expect(
                unused_mut,
                reason = "only the sandbox branch extends it, and that branch is \
                          `feature = \"browser-site-runtime\"`-gated"
            )
        )]
        let mut builder = self.services.builder().await?;

        // `add_block_config` is a map insert, not a merge — the last
        // declaration for a block name wins outright. So the sandbox's
        // `frame_ancestors` relaxation is folded into this one value and
        // declared once, below; a second `block_config` for the same block
        // would silently drop the CSP.
        //
        // Widened below for the workspace alone (`SandboxMode::COMPILED`),
        // and as far as what it offers needs.
        let compiles = self.compiles();
        let mut security_headers = serde_json::json!({ "csp": csp(compiles) });

        #[cfg(feature = "browser-site-runtime")]
        if let Some(dev) = &self.dev {
            use impresspress_core::blocks::dev;

            // ── The RUNTIME half — both sandbox builds ──
            //
            // Everything below is what makes an ImpressPress folder serve the
            // site it ships, and an exported site needs all of it — a site
            // build (`browser-site-runtime`) compiles this and nothing of the
            // workspace. See `SandboxMode`.
            //
            // The block itself is REGISTERED in both builds, and that is what
            // runs its `lifecycle(Init)` — which is what creates the
            // `impresspress__dev__*` ledger tables the seed import, the
            // activation journal and the generation history all write to. It
            // is registered under the runtime's own block authority, which is
            // the only authority that may write admin's `block_settings`
            // migration-tracking row; running those migrations from the boot
            // path instead would mean granting the dev block write access to
            // another block's table for no reason but bookkeeping.
            //
            // What keeps `/b/dev` unreachable on a site build is the absence
            // of its ROUTES ([`workspace_routes`], below) — which is the same
            // gate design §13 names as *the* gate ("the router — not any check
            // inside any handler") — and, behind it, the absence of the
            // workspace's code: a site build's block has no dispatch table.
            //
            // Each build has one constructor, taking what that build's block
            // reads. The workspace's serves `/b/dev` from the shared state;
            // the site build's holds nothing — the host keeps `DevShared` for
            // the activation queue and the boot run (`site_runtime::Sandbox`),
            // and this block only needs to be registered.
            #[cfg(feature = "browser-devtools")]
            let dev_block = dev::DevBlock::new(dev.clone());
            #[cfg(not(feature = "browser-devtools"))]
            let dev_block = {
                let _ = dev;
                dev::DevBlock::new()
            };
            let dev_block: Arc<dyn wafer_run::Block> = Arc::new(dev_block);
            builder = builder
                .extra_block(dev::BLOCK_NAME, dev_block)
                // The published site is owned by `wafer-run/web`, so the dev
                // block cannot declare this grant itself — a block may only
                // grant what it owns. Whoever registers it hands it over.
                // Needed in BOTH modes: the seed import writes the site and
                // the data-snapshot tables through these grants, under the
                // boot context, before anything is serving.
                .wrap_grants(dev::wrap_grants())
                // A sandbox iteration republishes the site under the same
                // URLs; a cached page would show the previous generation. An
                // exported bundle keeps it too — design §10.1: "the exported
                // bundle serves the site with `cache_mode = "no-cache"` too:
                // it is a local preview and the user will re-export".
                .block_config(
                    "wafer-run/web",
                    serde_json::json!({ "cache_mode": "no-cache" }),
                );

            // The generation's own blocks. An exported bundle activates its
            // seeded generation exactly as the workspace activates a compiled
            // one, so a site with a backend block serves that block here too.
            for (spec, block) in dynamic {
                builder = builder.extra_block(spec.name.clone(), Arc::clone(block));
                for route in &spec.routes {
                    // `add_refined_route`, NOT `add_route`: a guest's accepted
                    // spec carries one `Public` prefix as a FLOOR, on the
                    // understanding that every path it actually serves is
                    // governed by the endpoint the guest declared for it. With
                    // `add_route` that floor would be the whole answer for any
                    // path the guest did not declare — including EVERY path,
                    // for a guest that declares no endpoints at all — and the
                    // sandbox would serve host-compiled third-party code to
                    // anonymous callers. See `routing::ExtraRoute`.
                    builder = builder.add_refined_route(
                        route.prefix.clone(),
                        spec.name.clone(),
                        route.access.to_route_access(),
                    );
                }
            }

            // ── The WORKSPACE half — a devtools build only ──
            //
            // `/b/dev` is registered at `RouteAccess::Admin` here, at the
            // router — not by a check inside any handler. That is the single
            // gate keeping the sandbox admin-only, and its absence is what
            // makes `/b/dev` a 404 on an exported site. The `Public` rows, the
            // one-click entry page and the script of the bar over the site,
            // are registered ahead of it and are absent from an exported site
            // for the same reason;
            // `dev::WORKSPACE_ROUTES` owns the list and its order, and
            // `workspace_routes` is the one place that decides whether this
            // runtime gets it — the function the const assertions above check
            // in this configuration.
            #[cfg(feature = "browser-devtools")]
            for row in workspace_routes() {
                builder = builder.add_extra_route(dev::workspace_route(row, dev.workspace.offer));
            }

            // A site of pages is shown with a bar at the end of each and under
            // the policy for such a site. Where the site can be more than pages,
            // `wafer-run/web` answers for it alone.
            #[cfg(feature = "browser-devtools")]
            if dev.workspace.offer.frames_site() {
                builder = dev::site_frame::install(builder);
            }
        }

        // The workspace's header widening. Whether there is one is the
        // build's to say, like everything else about the mode: a constant, so
        // a build without the workspace (a site build, or no sandbox at all)
        // folds the branch away. How far it goes is the bundle's: what the
        // workspace offers, which only this branch asks. Outside the `dev`
        // branch above because both hold for as long as this worker does —
        // the headers are the bundle's, not the activation's.
        if SandboxMode::COMPILED.workspace() {
            // The `/b/dev` page previews the live site in a same-origin
            // iframe. An exported site frames nothing.
            security_headers["frame_ancestors"] = serde_json::json!("self");
            if compiles {
                // The compiler worker spawns blob-URL subordinate workers. The
                // operator `csp` cannot grant `blob:` in `worker-src` — the
                // block refuses it there — so the embedder asks the block
                // itself, which adds exactly that source and nothing else.
                security_headers["allow_blob_workers"] = serde_json::json!(true);
                // `/b/dev` is cross-origin isolated (COOP + COEP) for the
                // compiler's `SharedArrayBuffer`, and a COEP document can only
                // embed nested documents that carry a compatible COEP
                // themselves — the HTML spec's check is origin-independent —
                // so the SITE has to send it too or the preview iframe stays
                // blank. Deployment-wide, through the block that owns response
                // headers, and `credentialless` rather than `require-corp` so
                // an agent-built page can still show a cross-origin image
                // whose host never set CORP (design §20, amendment 14).
                // `blocks::dev::page` sets the same pair on its own document,
                // and the worker on the files it leaves to the static host
                // (`ISOLATED` in `sw.js.tmpl`); all three must agree, which
                // `tests` below checks.
                //
                // Deliberately NOT set where nothing compiles — a workspace
                // that offers pages only, or a site build: nothing there needs
                // `SharedArrayBuffer`, and isolation is exactly what stops a
                // page the agent wrote from embedding a YouTube video, a map
                // or Stripe Embedded Checkout (amendment 14's stated cost). An
                // exported site gets those back.
                security_headers["cross_origin_isolation"] = serde_json::json!("credentialless");
            }
        }

        let builder = builder.block_config("wafer-run/security-headers", security_headers);

        // Build and boot through the funnel, with this app's own seeds.
        let wafer = self
            .services
            .boot(builder, Some(&crate::config::WebSeeds))
            .await?;

        Ok(wafer)
    }
}

/// The `Content-Security-Policy` every response is served under.
///
/// Keyed on [`SandboxMode::COMPILED`], like the rest of the workspace's
/// header widening in [`RuntimeFactory::build`]: both relaxations exist for
/// the workspace alone — the `/b/dev` preview iframe and, where blocks
/// compile (`compiles`), the compiler worker — and the workspace exists
/// exactly in a `browser-devtools` build. A site build, or any build without
/// the sandbox, therefore carries the unrelaxed policy, which is what the
/// feature-off smoke asserts; the condition is a constant, so such a build
/// has no branch that could widen it.
fn csp(compiles: bool) -> String {
    if SandboxMode::COMPILED.workspace() {
        // The compiler worker is a same-origin module worker; its blob-URL
        // subordinate workers come from `allow_blob_workers`.
        let compiler_worker = if compiles { " worker-src 'self';" } else { "" };
        return format!(
            "{};{compiler_worker} frame-src 'self'",
            crate::IMPRESSPRESS_CSP
        );
    }
    crate::IMPRESSPRESS_CSP.to_string()
}

#[cfg(all(test, target_arch = "wasm32"))]
mod limit_tests {
    use std::{collections::HashMap, future::Future, sync::Arc};

    use impresspress_browser::database::test_support::fresh_db;
    use impresspress_core::{
        after_response::{scope, AfterResponse},
        blocks::{auth::repo::rate_limits, rate_limit::RateLimit},
        deferred::{set_mode, DeferMode},
        platform_state::variables,
    };
    use serde_json::json;
    use wafer_block::{db::ListOptions, http_codec::collect_http_response};
    use wafer_core::interfaces::database::service::DatabaseService;
    use wafer_run::{InputStream, Message};
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    /// Answers a request as the worker's entry does: what it defers runs once
    /// the response is there.
    async fn answered(request: impl Future<Output = u16>) -> u16 {
        let after = AfterResponse::new();
        let status = scope(after.clone(), request).await;
        for task in after.take_tasks() {
            task.await;
        }
        status
    }

    /// A site on an empty database, whose limits are `limits`.
    async fn site(limits: &[(&str, &str)]) -> (Arc<dyn DatabaseService>, wafer_run::Wafer) {
        let db: Arc<dyn DatabaseService> = Arc::new(fresh_db().await);
        let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
        let wafer = RuntimeFactory::new(services)
            .build(&[])
            .await
            .expect("the runtime boots");
        for (key, limit) in limits {
            variables::set(&db, key, limit, "", "", None)
                .await
                .expect("the limit is stored");
        }
        (db, wafer)
    }

    /// The status of a request to the signalling block.
    async fn signal(wafer: &wafer_run::Wafer) -> u16 {
        let mut msg = Message::new("http.request");
        msg.set_meta("req.action", "retrieve");
        msg.set_meta("req.resource", "/b/signal/config");
        let out = wafer.run("site-main", msg, InputStream::empty()).await;
        collect_http_response(out).await.status
    }

    /// Here a limit is counted in the database, by the block that has it. With
    /// a limit of one the second request is refused, and so is the third,
    /// which the database does not hear of: its counter stays at two. The
    /// first count has the counters of another day removed.
    #[wasm_bindgen_test]
    async fn a_request_over_a_limit_is_answered_429() {
        let (db, wafer) = site(&[
            (&RateLimit::override_key("signal"), "1/3600"),
            ("IMPRESSPRESS__EMAIL__RATE_LIMIT_PER_RECIPIENT_MAX", "1"),
        ])
        .await;
        let long_ago = "1970-01-01T00:00:00+00:00";
        db.create(
            rate_limits::TABLE,
            HashMap::from([
                ("id".to_string(), json!("old")),
                ("key".to_string(), json!("someone:old")),
                ("count".to_string(), json!(1)),
                ("window_start".to_string(), json!(0)),
                ("created_at".to_string(), json!(long_ago)),
                ("updated_at".to_string(), json!(long_ago)),
            ]),
        )
        .await
        .expect("an old counter is stored");

        let mail = || async {
            let body = json!({
                "to": "someone@example.com",
                "subject": "Hello",
                "html": "Hello",
            });
            let out = wafer
                .run_block(
                    "impresspress/email",
                    Message::new("email.send"),
                    InputStream::from_bytes(body.to_string().into_bytes()),
                )
                .await;
            collect_http_response(out).await.status
        };
        let mode = set_mode(DeferMode::Queued);
        let mut statuses = Vec::new();
        for _ in 0..3 {
            statuses.push((answered(signal(&wafer)).await, answered(mail()).await));
        }
        set_mode(mode);
        assert_eq!(
            statuses,
            [(200, 200), (429, 429), (429, 429)],
            "(signal, mail)"
        );

        let mut counters: Vec<(String, i64)> = db
            .list(rate_limits::TABLE, &ListOptions::default())
            .await
            .expect("the counters are read")
            .records
            .iter()
            .map(|row| {
                let key = row.data["key"].as_str().expect("a key");
                let category = key.rsplit(':').next().unwrap_or(key);
                let count = row.data["count"].as_i64().expect("a count");
                (category.to_string(), count)
            })
            .collect();
        counters.sort();
        assert_eq!(
            counters,
            [
                ("clean-up", 1),
                // One mail reached the limit of the block that sends it.
                ("email_send", 1),
                ("email_send_recipient", 2),
                ("signal", 2),
            ]
            .map(|(category, count)| (category.to_string(), count))
        );
    }

    /// A limit whose counters do not answer lets the requests through. The
    /// limit here is another one than above, so nothing is known of it.
    #[wasm_bindgen_test]
    async fn a_request_that_cannot_be_counted_is_answered() {
        let (db, wafer) = site(&[(&RateLimit::override_key("signal"), "1/1800")]).await;
        let sql = format!("DROP TABLE {}", rate_limits::TABLE);
        db.exec_raw(&sql, &[]).await.expect("the counters are gone");
        assert_eq!([signal(&wafer).await, signal(&wafer).await], [200, 200]);
    }
}

/// The headers of a workspace, on two runtimes booted as the worker boots
/// them. Run with `--features browser-devtools`, in Node.
#[cfg(all(test, target_arch = "wasm32", feature = "browser-devtools"))]
mod tests {
    use impresspress_browser::{convert::request_to_message, database::test_support::fresh_db};
    use impresspress_core::blocks::dev::{
        site_frame::content_security_policy, BypassRules, Offer, BLOCK_NAME, ROUTE_PREFIX,
    };
    use wafer_block::http_codec::{collect_http_response, HttpResponseParts};
    use wafer_run::{InputStream, Message};
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;
    use crate::site_runtime::{attach, SandboxOptions};

    /// The runtime of a sandbox that offers `offer`, on a database of its own.
    async fn sandbox(offer: Offer) -> wafer_run::Wafer {
        let _db = fresh_db().await;
        let services = BrowserServices::new(Vec::new()).expect("the browser services construct");
        let (factory, _sandbox) = attach(
            RuntimeFactory::new(services),
            SandboxOptions {
                bypass: BypassRules::default(),
                offer,
                export_shell: None,
            },
        );
        factory.build(&[]).await.expect("the runtime boots")
    }

    const HOST: &str = "sandbox.example";

    async fn get(path: &str) -> (Message, InputStream) {
        let request =
            web_sys::Request::new_with_str(&format!("https://{HOST}{path}")).expect("a request");
        let (mut msg, input) = request_to_message(&request).await.expect("a message");
        // A worker says at which host it is (`impresspress_browser::convert`),
        // and Node is none.
        msg.set_meta("http.header.host", HOST);
        (msg, input)
    }

    fn header<'a>(answer: &'a HttpResponseParts, name: &str) -> Option<&'a str> {
        answer
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether `answer` isolates its origin: both headers, or neither.
    fn isolates(answer: &HttpResponseParts) -> bool {
        match (
            header(answer, "Cross-Origin-Embedder-Policy"),
            header(answer, "Cross-Origin-Opener-Policy"),
        ) {
            (Some("credentialless"), Some("same-origin")) => true,
            (None, None) => false,
            pair => panic!("half an isolation: {pair:?}"),
        }
    }

    /// Whether the worker of a workspace that offers `offer` isolates the
    /// files it leaves to the static host: `sw.js.tmpl`'s own line, evaluated
    /// with the two words the bundler renders above it.
    fn the_worker_isolates(offer: Offer) -> bool {
        let line = include_str!("../../impresspress-bundle/assets/sw.js.tmpl")
            .lines()
            .find(|line| line.starts_with("const ISOLATED = "))
            .expect("sw.js.tmpl declares ISOLATED");
        js_sys::Function::new_with_args(
            "SANDBOX, SANDBOX_OFFER",
            &format!("{line} return ISOLATED;"),
        )
        .call2(
            &JsValue::NULL,
            &SandboxMode::COMPILED.as_str().into(),
            &offer.as_str().into(),
        )
        .expect("the line evaluates")
        .as_bool()
        .expect("a boolean")
    }

    /// **The worker, the runtime and the page isolate together or not at
    /// all.** Three places send the pair, each on what only it answers: the
    /// worker on the files of the static host, the runtime on every response
    /// of its own (`/` here), and `/b/dev` on its document. One that sends it
    /// without the others blanks the preview or stops the compiler's worker;
    /// all of them sending it where nothing compiles costs every page of the
    /// site its frames from elsewhere.
    #[wasm_bindgen_test]
    async fn the_worker_the_runtime_and_the_page_isolate_together() {
        for offer in Offer::ALL {
            let wafer = sandbox(offer).await;

            let (msg, input) = get("/").await;
            let site = collect_http_response(wafer.run("site-main", msg, input).await).await;
            // Past the router, whose gate asks for a session: the page's
            // headers are the block's, whoever reads it.
            let (msg, input) = get(ROUTE_PREFIX).await;
            let page = collect_http_response(wafer.run_block(BLOCK_NAME, msg, input).await).await;
            assert_eq!(page.status, 200, "{offer:?}");

            assert_eq!(
                [the_worker_isolates(offer), isolates(&site), isolates(&page)],
                [offer.compiles(); 3],
                "{offer:?}: the worker, the runtime, the page"
            );
        }
    }

    /// **Without a session, the pages of a sandbox of pages lead to the page
    /// that signs in by itself**, and those of any other to the login.
    #[wasm_bindgen_test]
    async fn a_visit_without_a_session_goes_where_the_sandbox_signs_in() {
        for (offer, to) in [
            (Offer::Everything, "/b/auth/login?redirect=%2Fb%2Fdev"),
            (Offer::Pages, "/b/dev/enter"),
        ] {
            let wafer = sandbox(offer).await;
            let (mut msg, input) = get(ROUTE_PREFIX).await;
            msg.set_meta("http.header.accept", "text/html");
            let answer = collect_http_response(wafer.run("site-main", msg, input).await).await;
            assert_eq!(answer.status, 302, "{offer:?}");
            assert_eq!(header(&answer, "Location"), Some(to), "{offer:?}");
        }
    }

    /// **A policy is widened for the compiler where there is one, and for the
    /// preview wherever there is a page that shows it.** The site has a second
    /// one where it is made of pages, which nothing widens.
    #[wasm_bindgen_test]
    async fn the_policy_is_widened_for_what_the_sandbox_offers() {
        for offer in Offer::ALL {
            let wafer = sandbox(offer).await;
            let (msg, input) = get("/").await;
            let site = collect_http_response(wafer.run("site-main", msg, input).await).await;
            let policies: Vec<&str> = header(&site, "Content-Security-Policy")
                .expect("a policy")
                .split(", ")
                .collect();
            let policy = policies[0];
            let sources = |name: &str| {
                policy.split(';').find_map(|directive| {
                    let mut words = directive.split_whitespace();
                    (words.next() == Some(name)).then(|| words.collect::<Vec<_>>())
                })
            };

            // The preview is one of the frames a page may show; checkout's
            // are the others.
            assert!(
                sources("frame-src").is_some_and(|frames| frames.contains(&"'self'")),
                "{policy}"
            );
            assert_eq!(sources("frame-ancestors"), Some(vec!["'self'"]), "{policy}");
            assert_eq!(
                sources("worker-src"),
                offer.compiles().then(|| vec!["'self'", "blob:"]),
                "{policy}"
            );
            assert_eq!(
                policies[1..],
                *offer
                    .frames_site()
                    .then(|| content_security_policy(HOST))
                    .as_slice(),
                "{offer:?}"
            );
        }
    }
}
