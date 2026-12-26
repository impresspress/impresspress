//! Impresspress app compiled to WASM for running in the browser via Service Worker.
//!
//! Thin wasm-bindgen wrapper around the `impresspress-browser` framework. Uses
//! `ImpresspressBuilder` (from `impresspress-core`) to wire up the full Impresspress
//! block suite + the app-specific `BrowserLlmService`.

// `clippy::arc_with_non_send_sync` is stated once here, crate-wide and
// target-scoped, rather than repeated at every `Arc::new`.
//
// wafer-run's service and block traits are bounded on
// `wafer_block::compat::{MaybeSend, MaybeSync}`. Those are `Send`/`Sync` on
// native, and on wasm32 they are *unbounded* blanket markers
// (`impl<T: ?Sized> MaybeSend for T`) — which is precisely what lets this
// crate hand `Cell`/`RefCell`-backed values (`BrowserRuntimeControl` and the
// dev `Context` impls) across those trait boundaries with no
// `unsafe impl Send`/`Sync`.
//
// The SMART POINTER is forced at every site the lint reaches — that is the
// claim this allow rests on, and it is narrower than "the code is all
// API-shaped". There are two in a site build and four in a
// `browser-devtools` one:
//
// * `BrowserRuntimeControl::new` (`site_runtime`), whose `Arc` is what
//   `DevShared::new` takes as `Arc<dyn RuntimeControl>` (and, in a devtools
//   build, `Arc<dyn WorkspaceControl>`);
// * `Context::clone_arc` for `BootContext` (`site_runtime`) and, in a
//   devtools build, for `DenyAllContext` (`dev_runtime`), which returns
//   `Arc<dyn Context>`;
// * in a devtools build, the `DevBlock` `runtime_factory` hands
//   `ImpresspressBuilder::extra_block` as `Arc<dyn Block>` — the workspace
//   block holds the `DevShared`, and through it the control. (A site
//   build's `DevBlock` holds nothing and is genuinely `Send + Sync`.)
//
// Each API takes or returns `Arc<dyn _>` by value, and `Rc` does not coerce
// into an `Arc<dyn Trait>` (E0605). On this single-threaded target none of
// them is making a cross-thread claim to be wrong about.
//
// Scoped to wasm32 even though this crate only ships to a browser, because
// that is the actual precondition: on a native target the same bounds resolve
// to real `Send + Sync`, the lint is accurate again, and this allow must not
// silence it. Scoped to `browser-site-runtime` because every site is in the
// sandbox's code: a build without it has none, and an `expect` with nothing
// to catch is itself an error.
#![cfg_attr(
    all(target_arch = "wasm32", feature = "browser-site-runtime"),
    expect(
        clippy::arc_with_non_send_sync,
        reason = "on this single-threaded target the `Arc` is forced by the \
                  trait-object bounds, not chosen over an `Rc`"
    )
)]

use wasm_bindgen::prelude::*;

pub mod config;
// Both sandbox modules document themselves (`//!` in each file). Deliberately
// no `///` here: rustdoc merges an outer doc comment on the `mod` item with
// the module's own inner docs and then resolves the whole block in *this*
// scope, so every intra-doc link the module makes to its own items goes
// unresolved.
#[cfg(feature = "browser-devtools")]
pub mod dev_runtime;
pub mod runtime_factory;
#[cfg(feature = "browser-site-runtime")]
pub mod site_runtime;

pub use runtime_factory::RuntimeFactory;

/// The operator-level `csp` the browser runtime hands `wafer-run/security-headers`,
/// which merges it directive by directive over its own baseline and refuses
/// anything that would weaken it (`'unsafe-eval'`, a `frame-ancestors`
/// directive — that one is the block's `frame_ancestors` key — or a repeated
/// directive), so nothing here may be one of those.
const IMPRESSPRESS_CSP: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval' https://cdn.jsdelivr.net; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data: blob: https:; ",
    "font-src 'self' https:; ",
    "connect-src 'self' https://cdn.jsdelivr.net https://huggingface.co ",
        "https://raw.githubusercontent.com https://*.huggingface.co https://*.hf.co https://*.xethub.hf.co; ",
    "base-uri 'self'; ",
    "form-action 'self'",
);

/// Boot the runtime inside the Service Worker.
///
/// `options` is the object `sw.js` passes: `{ exportShell: <root> | null,
/// bypass: <rules>, pageEngines: <paths>, offer: <word> }`, rendered from the
/// bundle's `__EXPORT_SHELL__`, `__BYPASS_RULES__`, `__PAGE_ENGINES__` and
/// `__SANDBOX_OFFER__` placeholders. `exportShell` roots the export shell a
/// workspace's export reads (see `export_shell_option`). `bypass` is the
/// paths this worker leaves to the static host (see `bypass_rules_option`).
/// `pageEngines` is the model engines the runtime's pages load (see
/// [`page_engines_option`]). `offer` is what a workspace offers (see
/// `offer_option`): the one setting of the bundle that decides what this
/// runtime does, and the one option a value it does not know stops the start
/// for.
///
/// The boot itself is `impresspress-browser`'s funnel
/// ([`impresspress_browser::boot`]); this crate adds its own blocks, routes,
/// headers and seeds at the seams it leaves ([`RuntimeFactory::build`]).
///
/// There is no mode option: what the sandbox contributes is
/// [`SandboxMode::COMPILED`], decided by the cargo features (this crate's
/// forward to `impresspress-core`'s, which the constant reads), and `sw.js`
/// has already checked that it is the mode the bundle was built for
/// ([`compiled_sandbox_mode`], which this cdylib exports by linking
/// `impresspress-browser`). A build with `browser-site-runtime` compiled
/// in — a site build, or a `browser-devtools` build, which implies it —
/// always runs the sandbox's RUNTIME half: the seed import, the generation
/// ledger, journal convergence, the dynamic-block rebuild. That is what makes
/// an ImpressPress folder serve the site it ships. An EXPORTED bundle is the
/// deployment's export shell: a site build, with no `/b/dev` compiled in at
/// all. A `browser-devtools` build is always the workspace.
///
/// [`SandboxMode::COMPILED`]: impresspress_core::sandbox_mode::SandboxMode::COMPILED
/// [`compiled_sandbox_mode`]: impresspress_browser::sandbox_mode::compiled_sandbox_mode
/// [`page_engines_option`]: impresspress_browser::boot::page_engines_option
#[wasm_bindgen]
pub async fn initialize(options: JsValue) -> Result<(), JsValue> {
    // Before anything that can log, and before the re-entry check: the
    // console tracing subscriber, the queued deferral mode, and that the
    // database is in memory. See
    // `impresspress_browser::boot::prepare_worker`.
    impresspress_browser::boot::prepare_worker();

    if impresspress_browser::is_initialized() {
        return Ok(());
    }

    // Ahead of everything that opens the database: a bundle that offers what
    // this runtime does not know is put together wrong, which says nothing
    // about the data this browser stores for it.
    #[cfg(feature = "browser-devtools")]
    let offer = offer_option(&options)?;

    // A workspace whose deployment carries no export shell still boots — the
    // shell is what its export ships, not what the workspace runs on — but
    // says so once, the way the other missing options do. Its export then
    // refuses, naming the missing shell; it never ships the sandbox's own.
    // Where nothing compiles the export ships no shell, and none is missing.
    #[cfg(feature = "browser-devtools")]
    let export_shell = export_shell_option(&options);
    #[cfg(feature = "browser-devtools")]
    if let (true, Err(reason)) = (offer.compiles(), &export_shell) {
        web_sys::console::warn_1(
            &format!(
                "impresspress: this workspace's deployment carries no export shell \
                 ({reason}), so its export will refuse — rebuild the deployment with \
                 examples/dev-sandbox/build.sh, which builds one ([sandbox] export_shell)"
            )
            .into(),
        );
    }

    // The error passes through as it is: `sw.js` reads its `name` to tell a
    // database that could not be read (`DatabaseUnreadable`, its stage
    // `open`) or is gone (`DatabaseMissing`, its stage `content`) from one
    // that was read and failed (`initialize`). The same holds for
    // `factory.build` below: a migration the runtime refused is an `Error`
    // named `MigrationRefused` (its stage `migration`).
    impresspress_browser::db_init().await?;

    let factory = RuntimeFactory::new(
        impresspress_browser::boot::BrowserServices::new(
            impresspress_browser::boot::page_engines_option(&options),
        )
        .map_err(|e| JsValue::from_str(&e))?,
    );

    // The sandbox control plane is attached BEFORE the first build, so the
    // cold-start runtime already carries the dev block — whose `Init` creates
    // the ledger the seed import writes to — and, in a workspace, `/b/dev`.
    // Doing it afterwards would mean neither existed until a rebuild — and an
    // instance with no guest blocks has no reason to rebuild, so on the common
    // path they would never exist at all. Without `browser-site-runtime`
    // there is no `attach` at all and `factory` is used as constructed.
    #[cfg(feature = "browser-site-runtime")]
    let (factory, sandbox) = site_runtime::attach(
        factory,
        site_runtime::SandboxOptions {
            bypass: bypass_rules_option(&options),
            #[cfg(feature = "browser-devtools")]
            offer,
            #[cfg(feature = "browser-devtools")]
            export_shell: export_shell.ok(),
        },
    );

    let wafer = std::rc::Rc::new(factory.build(&[]).await?);

    // The one step of the sandbox that can stop a start, and so ahead of
    // storing the runtime: a start that stops leaves none behind. Its error
    // is an `Error` named `SiteUnreadable` (the worker's stage `content`).
    #[cfg(feature = "browser-site-runtime")]
    site_runtime::check_files(&wafer, &sandbox).await?;

    web_sys::console::log_1(&"impresspress: WAFER runtime started".into());

    impresspress_browser::store_wafer(wafer).map_err(|e| JsValue::from_str(&e.to_string()))?;

    // Seed an instance nobody uses yet, converge on whatever the activation
    // journal was in the middle of, and rebuild with the active block set —
    // all before returning, because requests only start once `initialize()`
    // resolves.
    //
    // This runs for an EXPORTED bundle too — the export shell, a site build.
    // It is the whole reason the export works: the archive ships a `seed/`
    // beside the shell, and this is what reads it. See
    // `impresspress_core::sandbox_mode::SandboxMode`.
    #[cfg(feature = "browser-site-runtime")]
    site_runtime::install(&sandbox).await;

    Ok(())
}

/// The `bypass` option of `initialize()`: the rules the running worker's fetch
/// handler applies, rendered by `impresspress-bundle` from the same value as
/// its condition (`BYPASS_RULES` in `sw.js.tmpl`). The sandbox's runtime
/// keeps them and refuses a site file at a path they list — the seed import
/// on every sandbox build, and the workspace's site-file writes and export on a
/// `browser-devtools` one — exactly this worker's rules, with no fetch and
/// nothing that can fail later.
///
/// Missing or unparseable — a `sw.js` rendered before the option existed —
/// is NO rules, with a console warning: that worker still bypasses what it
/// always did, the sandbox just cannot see which paths those are, so it
/// refuses none, as before. Refusing to boot instead would turn a missing
/// check into a dead deployment.
#[cfg(feature = "browser-site-runtime")]
fn bypass_rules_option(options: &JsValue) -> impresspress_core::blocks::dev::BypassRules {
    let value =
        js_sys::Reflect::get(options, &JsValue::from_str("bypass")).unwrap_or(JsValue::UNDEFINED);
    let parsed = if value.is_undefined() || value.is_null() {
        Err("initialize() was not handed any".to_string())
    } else {
        js_sys::JSON::stringify(&value)
            .ok()
            .and_then(|json| json.as_string())
            .ok_or_else(|| "the option is not JSON-serializable".to_string())
            .and_then(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
    };
    parsed.unwrap_or_else(|reason| {
        web_sys::console::warn_1(
            &format!(
                "impresspress: no service-worker bypass rules ({reason}); the sandbox \
                 will not refuse site files this worker serves from the static host — \
                 rebuild the bundle with a current impresspress-bundle"
            )
            .into(),
        );
        impresspress_core::blocks::dev::BypassRules::default()
    })
}

/// The name of the error `initialize()` rejects with when the bundle offers
/// what this runtime does not know. `sw.js` reads it and stops at its stage
/// `build`, which erases nothing.
#[cfg(feature = "browser-devtools")]
const OFFER_UNKNOWN: &str = "OfferUnknown";

/// The `offer` option of `initialize()`: what the workspace offers, rendered
/// by `impresspress-bundle` from `[sandbox] offer` (`SANDBOX_OFFER` in
/// `sw.js.tmpl`).
///
/// Missing — a `sw.js` rendered before the option existed — is everything,
/// which is all such a bundle ever offered. Anything but one of
/// [`Offer`](impresspress_core::blocks::dev::Offer)'s words is an error that
/// names the value: a start with everything instead would open what the
/// bundle means to keep shut.
#[cfg(feature = "browser-devtools")]
fn offer_option(options: &JsValue) -> Result<impresspress_core::blocks::dev::Offer, JsValue> {
    use impresspress_core::blocks::dev::Offer;

    let value =
        js_sys::Reflect::get(options, &JsValue::from_str("offer")).unwrap_or(JsValue::UNDEFINED);
    if value.is_undefined() {
        return Ok(Offer::Everything);
    }
    let word = value.as_string().unwrap_or_else(|| describe_option(&value));
    Offer::parse(&word).map_err(|unknown| {
        let error = js_sys::Error::new(&format!(
            "this bundle's service worker names an offer its runtime does not know \
             ({unknown}) — rebuild the bundle"
        ));
        error.set_name(OFFER_UNKNOWN);
        error.into()
    })
}

/// The `exportShell` option of `initialize()`: the root path at which this
/// deployment carries its export shell — the bundle built as a site, which
/// the workspace's export ships — rendered by `impresspress-bundle` from its
/// one `EXPORT_SHELL_ROOT` (`EXPORT_SHELL` in `sw.js.tmpl`), or `null` for a
/// bundle built without one (`[sandbox] export_shell`).
///
/// A root is a path that starts and ends with `/`; it roots the
/// `BrowserShellSource` the export reads. Anything else — missing, `null`,
/// or a value that is not such a path — is the reason there is none, for the
/// caller's warning, and the export refuses.
#[cfg(feature = "browser-devtools")]
fn export_shell_option(options: &JsValue) -> Result<String, String> {
    let value = js_sys::Reflect::get(options, &JsValue::from_str("exportShell"))
        .unwrap_or(JsValue::UNDEFINED);
    if value.is_undefined() {
        return Err("initialize() was not handed the option".to_string());
    }
    if value.is_null() {
        return Err("the bundle was built without [sandbox] export_shell".to_string());
    }
    match value.as_string() {
        Some(root) if root.starts_with('/') && root.ends_with('/') => Ok(root),
        _ => Err(format!(
            "the option is {}, not a root path",
            describe_option(&value)
        )),
    }
}

/// `value` as a console message can show it.
#[cfg(feature = "browser-devtools")]
fn describe_option(value: &JsValue) -> String {
    js_sys::JSON::stringify(value)
        .ok()
        .and_then(|json| json.as_string())
        .unwrap_or_else(|| format!("{value:?}"))
}

/// Answer one fetch event: resolves to `{ response, after }`, where
/// `response` is the `Response` to hand to `respondWith` and `after` is a
/// promise for the work the request left to run after it (its request-log
/// row and the tasks its handlers deferred). The service worker must pass
/// `after` to `event.waitUntil`, or the worker can be stopped before that
/// work has run. Rejects only when the runtime can answer nothing any more.
/// See `impresspress_browser::dispatch_request`.
#[wasm_bindgen]
pub async fn handle_request(request: web_sys::Request) -> Result<JsValue, JsValue> {
    impresspress_browser::dispatch_fetch(request).await
}

/// `initialize()` against an in-memory OPFS whose database file holds data
/// and cannot be read this time.
#[cfg(all(test, target_arch = "wasm32"))]
mod initialize_tests {
    use impresspress_browser::database::test_support::{
        fail_next_opfs_read, fresh_db, remove_opfs_file, DB_FILE,
    };
    use wafer_core::interfaces::database::service::DatabaseService;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    /// **The worker sees the open failure by name.** `sw.js` reports an
    /// `initialize()` rejection whose `name` is `DatabaseUnreadable` as its
    /// non-erasing stage `open`, so the rejection must reach it as the error
    /// `dbInit` made, not re-wrapped or turned into text on the way.
    #[wasm_bindgen_test]
    async fn an_unreadable_database_rejects_initialize_by_name() {
        let db = fresh_db().await;
        db.exec_raw("CREATE TABLE initialize_unreadable_t (id TEXT)", &[])
            .await
            .expect("a file with data in it");

        fail_next_opfs_read(DB_FILE, "NotReadableError");
        let err = initialize(JsValue::UNDEFINED)
            .await
            .expect_err("an unreadable database fails initialize()");

        let name = js_sys::Reflect::get(&err, &"name".into()).expect("an Error");
        assert_eq!(name.as_string().as_deref(), Some("DatabaseUnreadable"));
        assert!(!impresspress_browser::is_initialized());
    }

    /// The same for a database that was saved before and is gone: `sw.js` asks
    /// the person, and no runtime starts on an empty one.
    #[wasm_bindgen_test]
    async fn a_missing_database_rejects_initialize_by_name() {
        let db = fresh_db().await;
        db.exec_raw("CREATE TABLE initialize_missing_t (id TEXT)", &[])
            .await
            .expect("a saved database");

        remove_opfs_file(DB_FILE).await;
        let err = initialize(JsValue::UNDEFINED)
            .await
            .expect_err("a missing database fails initialize()");

        let name = js_sys::Reflect::get(&err, &"name".into()).expect("an Error");
        assert_eq!(name.as_string().as_deref(), Some("DatabaseMissing"));
        assert!(!impresspress_browser::is_initialized());
    }

    /// **The worker sees a refused migration by name.** A database whose
    /// migration ledger records an admin file this bundle does not ship — one
    /// a newer bundle migrated — is refused by the pre-build pass over every
    /// block's migrations (`impresspress_browser::boot`'s
    /// `pre_ledger_migrations` tests cover the history's refusals), and `sw.js` reports an
    /// `initialize()` rejection named `MigrationRefused` as its non-erasing
    /// stage `migration`; so the rejection must reach it as that error, not
    /// re-wrapped or turned into text, and the database must be left as it
    /// was.
    #[wasm_bindgen_test]
    async fn a_refused_migration_rejects_initialize_by_name() {
        use impresspress_core::{
            blocks::admin::ADMIN_BLOCK_ID,
            migration_helper::parse_backend,
            platform_state::applied_migrations::{self, AppliedMigration},
        };

        let db: std::sync::Arc<dyn DatabaseService> = std::sync::Arc::new(fresh_db().await);
        let sqlite = parse_backend("sqlite").expect("sqlite is a dialect");
        db.exec_raw(
            &applied_migrations::create_table_sql(sqlite).expect("the ledger's schema"),
            &[],
        )
        .await
        .expect("create the ledger");
        let newer = AppliedMigration::ran(
            ADMIN_BLOCK_ID,
            "999_from_a_newer_bundle",
            "a-newer-bundles-hash",
        );
        db.exec_raw_transaction(&[applied_migrations::insert_statement(&newer, sqlite)])
            .await
            .expect("record the newer bundle's file");

        let err = initialize(JsValue::UNDEFINED)
            .await
            .expect_err("a database ahead of the bundle fails initialize()");

        let name = js_sys::Reflect::get(&err, &"name".into()).expect("an Error");
        assert_eq!(
            name.as_string().as_deref(),
            Some(impresspress_browser::boot::MIGRATION_REFUSED)
        );
        assert!(!impresspress_browser::is_initialized());
        let rows = applied_migrations::list_for_block_via_service(&db, ADMIN_BLOCK_ID)
            .await
            .expect("read the ledger");
        assert_eq!(
            rows,
            vec![newer],
            "the refusal ran nothing and recorded nothing"
        );
    }

    /// `{ offer: <value> }`, as `sw.js` hands `initialize()` the option.
    #[cfg(feature = "browser-devtools")]
    fn offering(value: impl Into<JsValue>) -> JsValue {
        let options = js_sys::Object::new();
        js_sys::Reflect::set(&options, &"offer".into(), &value.into()).expect("a plain object");
        options.into()
    }

    /// **An offer this runtime does not know stops the start, before the
    /// database is opened.** Starting with everything instead would open what
    /// the bundle meant to keep shut. The worker reports the rejection by its
    /// name as its non-erasing stage `build`, which is only true of a failure
    /// that came before anything was read: with a database that cannot be
    /// read, the offer is still what the start is refused for.
    #[cfg(feature = "browser-devtools")]
    #[wasm_bindgen_test]
    async fn an_unknown_offer_stops_the_start() {
        let db = fresh_db().await;
        db.exec_raw("CREATE TABLE unknown_offer_t (id TEXT)", &[])
            .await
            .expect("a file with data in it");
        fail_next_opfs_read(DB_FILE, "NotReadableError");

        for (offer, named) in [
            (JsValue::from_str("shop"), "\"shop\""),
            (JsValue::from_str(""), "\"\""),
            (JsValue::from_str("Pages"), "\"Pages\""),
            (JsValue::from_f64(1.0), "1"),
            (JsValue::NULL, "null"),
        ] {
            let err = initialize(offering(offer))
                .await
                .expect_err("an unknown offer fails initialize()");
            let text = |key: &str| {
                js_sys::Reflect::get(&err, &key.into())
                    .expect("an Error")
                    .as_string()
                    .expect("text")
            };
            assert_eq!(text("name"), OFFER_UNKNOWN);
            assert!(text("message").contains(named), "{}", text("message"));
            assert!(!impresspress_browser::is_initialized());
        }

        // The database was not touched: the read that fails is still to come.
        let err = initialize(offering("pages"))
            .await
            .expect_err("an unreadable database fails initialize()");
        let name = js_sys::Reflect::get(&err, &"name".into()).expect("an Error");
        assert_eq!(name.as_string().as_deref(), Some("DatabaseUnreadable"));
    }

    /// **A sandbox whose files do not read back.** What a start does then is
    /// tested in `impresspress-core` (`blocks::dev::lost_list`). These are the
    /// starts of a real worker: with the database and the files in the one
    /// place a browser has for both, and an origin that serves the seed or
    /// does not.
    #[cfg(feature = "browser-site-runtime")]
    mod unreadable_files {
        use impresspress_browser::{
            forget_wafer, is_initialized, make_storage_service, storage::forget_cache,
        };
        use impresspress_core::blocks::dev::{blobs, seed, workspace};

        use super::*;
        use crate::site_runtime::{SITE_UNREADABLE, SITE_UNREADABLE_MESSAGE};

        #[wasm_bindgen(inline_js = r#"
export function serveOnly(files) {
    globalThis.ServiceWorkerGlobalScope ??= class {
        static [Symbol.hasInstance]() { return true; }
    };
    globalThis.clients ??= { matchAll: async () => [] };
    globalThis.fetch = async (path) => files.has(path)
        ? new Response(files.get(path))
        : new Response(null, { status: 404 });
}
"#)]
        extern "C" {
            /// Node as a worker with no window open, whose origin serves
            /// `files`, by their paths, and answers 404 for everything else.
            #[wasm_bindgen(js_name = serveOnly)]
            fn serve_only(files: &js_sys::Map);
        }

        const PAGE: &[u8] = b"<h1>Kiln Street</h1>";
        const DAMAGED: &[u8] = b"something else";
        const SITE: &str = "wafer-run/web/site";
        const DEV: &str = "impresspress/dev";

        /// The origin serves a seed of one page.
        fn serve_a_seed() {
            let manifest = seed::SeedManifest {
                schema_version: seed::SCHEMA_VERSION,
                source_generation: None,
                site: vec![seed::SeedFile {
                    path: "index.html".to_string(),
                    sha256: blobs::sha256_hex(PAGE),
                    size: PAGE.len() as u64,
                }],
                blocks: Vec::new(),
                data: None,
                sandbox: None,
            };
            let manifest = serde_json::to_vec(&manifest).expect("a manifest is JSON");
            let files = js_sys::Map::new();
            for (path, content) in [
                (seed::MANIFEST_URL.to_string(), manifest.as_slice()),
                (seed::site_url("index.html"), PAGE),
            ] {
                files.set(&path.into(), &js_sys::Uint8Array::from(content).into());
            }
            serve_only(&files);
        }

        /// A visit: a start with nothing in memory from the one before.
        async fn visit() -> Result<(), JsValue> {
            forget_wafer();
            forget_cache();
            initialize(JsValue::UNDEFINED).await
        }

        async fn stored(folder: &str, key: &str) -> Vec<u8> {
            forget_cache();
            let (bytes, _) = make_storage_service().get(folder, key).await.expect(key);
            bytes
        }

        /// Something else where `key` is stored.
        async fn damage(folder: &str, key: &str) {
            make_storage_service()
                .put(folder, key, DAMAGED, "application/octet-stream")
                .await
                .expect(key);
        }

        /// The paths the stored list has, or `None` when it is no list.
        async fn listed() -> Option<Vec<String>> {
            let list = stored(DEV, workspace::KEY).await;
            let list: workspace::Workspace = serde_json::from_slice(&list).ok()?;
            Some(list.files.into_keys().collect())
        }

        /// **With nothing to go on, the start stops by name, and says it in
        /// words for the person in front of it.** The worker reports the name
        /// as its stage `content`, which erases nothing, and nothing has been
        /// changed by then. Asked again, as by "Try again", it says the same;
        /// once the origin has the files, they are all put right.
        #[wasm_bindgen_test]
        async fn files_that_can_no_longer_be_read_stop_the_start() {
            let _db = fresh_db().await;
            serve_a_seed();
            visit().await.expect("the first visit");
            assert!(is_initialized());
            assert_eq!(stored(SITE, "index.html").await, PAGE);

            let blob = blobs::sha256_hex(PAGE);
            let blobs_folder = format!("{DEV}/{}", blobs::FOLDER);
            let files = [
                (DEV, workspace::KEY),
                (blobs_folder.as_str(), blob.as_str()),
                (SITE, "index.html"),
            ];
            for (folder, key) in files {
                damage(folder, key).await;
            }
            serve_only(&js_sys::Map::new());
            for _ in 0..2 {
                let err = visit().await.expect_err("nothing reads back");
                let text = |key: &str| {
                    let value = js_sys::Reflect::get(&err, &key.into()).expect("an Error");
                    value.as_string().expect("text")
                };
                assert_eq!(text("name"), SITE_UNREADABLE);
                assert_eq!(text("message"), SITE_UNREADABLE_MESSAGE);
                assert!(!is_initialized());
                for (folder, key) in files {
                    assert_eq!(stored(folder, key).await, DAMAGED, "{key}");
                }
            }
            assert!(
                include_str!("../../impresspress-bundle/assets/sw.js.tmpl")
                    .contains(&format!("['{SITE_UNREADABLE}', STAGE_CONTENT]")),
                "the worker knows the name"
            );

            serve_a_seed();
            visit().await.expect("the seed has every file");
            assert_eq!(stored(SITE, "index.html").await, PAGE);
            assert_eq!(stored(&blobs_folder, &blob).await, PAGE);
            assert_eq!(listed().await, Some(vec!["site/index.html".to_string()]));
            forget_wafer();
        }

        /// **A read that fails stops nothing, and nothing is written for
        /// it**: it says nothing about the files. The next start looks again,
        /// and has the list from the live site.
        #[wasm_bindgen_test]
        async fn a_list_that_is_not_answered_stops_nothing() {
            let _db = fresh_db().await;
            serve_a_seed();
            visit().await.expect("the first visit");
            serve_only(&js_sys::Map::new());
            damage(DEV, workspace::KEY).await;

            fail_next_opfs_read(workspace::KEY, "NotReadableError");
            visit().await.expect("the start goes on");
            assert!(is_initialized());
            assert_eq!(listed().await, None);

            visit().await.expect("the next start");
            assert_eq!(listed().await, Some(vec!["site/index.html".to_string()]));
            forget_wafer();
        }
    }

    /// **A worker that hands over no offer offers everything**: it was
    /// rendered before there was one to state, and everything is what it had.
    #[cfg(feature = "browser-devtools")]
    #[wasm_bindgen_test]
    fn no_offer_is_everything() {
        use impresspress_core::blocks::dev::Offer;

        for options in [
            JsValue::UNDEFINED,
            js_sys::Object::new().into(),
            offering(JsValue::UNDEFINED),
            offering("everything"),
        ] {
            assert_eq!(
                offer_option(&options).expect("everything"),
                Offer::Everything
            );
        }
        assert_eq!(
            offer_option(&offering("pages")).expect("pages"),
            Offer::Pages
        );
    }
}
