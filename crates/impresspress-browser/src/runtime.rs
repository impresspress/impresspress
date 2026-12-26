//! Service-Worker-side Wafer runtime storage and dispatch.
//!
//! The active runtime is an `Rc<Wafer>`. Every dispatch clones the `Rc`
//! before its first `.await`, so a `replace_wafer` that lands while a
//! request is in flight leaves that request on the runtime it started on
//! and routes every later request to the new one. wasm32 is
//! single-threaded, so the thread_local needs no Send/Sync.

use std::{cell::RefCell, rc::Rc};

use impresspress_core::after_response::{self, AfterResponse};
use wasm_bindgen::prelude::*;

use crate::{bridge, convert};

thread_local! {
    pub(crate) static RUNTIME: RefCell<Option<Rc<wafer_run::Wafer>>> = const { RefCell::new(None) };
}

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    AlreadyInitialized,
    NotInitialized,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyInitialized => f.write_str("store_wafer: runtime already initialized"),
            Self::NotInitialized => f.write_str("replace_wafer: runtime not initialized"),
        }
    }
}

impl std::error::Error for StoreError {}

/// True if a runtime is currently stored (via `store_wafer` or `replace_wafer`).
pub fn is_initialized() -> bool {
    RUNTIME.with(|r| r.borrow().is_some())
}

/// Clone a handle to the currently active runtime, if any.
pub fn current_wafer() -> Option<Rc<wafer_run::Wafer>> {
    RUNTIME.with(|r| r.borrow().clone())
}

/// Install the first runtime. Cold initialization only — a second call is an
/// error so an accidental double `initialize()` cannot swap runtimes silently.
///
/// Takes an `Rc` too, from a caller that has worked with the runtime before
/// anything may be served from it.
pub fn store_wafer(wafer: impl Into<Rc<wafer_run::Wafer>>) -> Result<(), StoreError> {
    RUNTIME.with(|r| {
        let mut slot = r.borrow_mut();
        if slot.is_some() {
            return Err(StoreError::AlreadyInitialized);
        }
        *slot = Some(wafer.into());
        Ok(())
    })
}

/// Swap in a rebuilt runtime and hand back the one that was active.
///
/// The returned handle is what makes the swap reversible: an activation
/// rebuilds the runtime *before* it publishes the site, so a publish that
/// fails afterwards has to put the previous runtime back. Hold the returned
/// `Rc` across the rest of the activation and pass it to [`restore_wafer`] on
/// that path; drop it once the activation has committed. A caller that
/// discards it cannot undo the swap — the old runtime is gone as soon as the
/// last handle to it is.
///
/// The caller that does this is `impresspress-web`'s `BrowserRuntimeControl`:
/// it parks the handle in its `retained` slot on every successful `rebuild`
/// and hands it to [`restore_wafer`] from `RuntimeControl::restore_previous`,
/// which is the rollback half of design §7.3.
pub fn replace_wafer(wafer: wafer_run::Wafer) -> Result<Rc<wafer_run::Wafer>, StoreError> {
    RUNTIME.with(|r| {
        let mut slot = r.borrow_mut();
        let previous = slot.take().ok_or(StoreError::NotInitialized)?;
        *slot = Some(Rc::new(wafer));
        Ok(previous)
    })
}

/// Restore a runtime handed back by [`replace_wafer`].
///
/// Infallible by construction, and that is the point of restoring the value
/// rather than rebuilding one: the caller is already on a failure path, and
/// the runtime it wants back is the one it is holding.
pub fn restore_wafer(previous: Rc<wafer_run::Wafer>) {
    RUNTIME.with(|r| *r.borrow_mut() = Some(previous));
}

/// Drop the stored runtime. For tests, which start more than once in the
/// thread a worker starts once in.
#[cfg(any(test, feature = "test-support"))]
pub fn forget_wafer() {
    RUNTIME.with(|r| *r.borrow_mut() = None);
}

/// Convert a browser `Request` into a WAFER `Message`, dispatch through
/// the currently active `Wafer`'s `site-main` flow, and return a browser
/// `Response` together with a promise for the work the request left to run
/// after it. Answers 503 if called before `store_wafer`. A request body over
/// `impresspress_core::streaming::MAX_REQUEST_BODY_BYTES` is marked by
/// `convert::request_to_message` and answered 413 by the flow, like any
/// other refusal.
///
/// The `Rc` is cloned synchronously (before the first `.await`), so a
/// `replace_wafer` that lands mid-dispatch does not affect this call — it
/// keeps running against the runtime it started on.
///
/// ## What fails for one request, and what fails for all
///
/// A failure of one request is that request's answer, and the next request
/// is served as before. A request that cannot be read is answered 400: its
/// body broke off, for example, or is a file that is gone. It never reaches
/// the flow, so its answer has none of the headers the flow adds and there is
/// no `request_logs` row for it. A request whose response cannot be built is
/// answered 500. The flow has run by then: what it changed stands, and the
/// `request_logs` row it queued, if any, carries the flow's own status. Both
/// answers are a fixed text; the cause is in the console (`tracing::error`).
///
/// An `Err` therefore means one thing: not even that fixed answer could be
/// built, so this instance can answer no request at all. The service worker
/// treats it as a stopped runtime (`selfDestruct` in `sw.js`).
///
/// ## Durability and the work after the reply
///
/// The request runs as one [`flush_scope`](crate::flush_scope): its
/// mutations share one database export at its end, apart from what it asked
/// to have written sooner
/// ([`persist_now`](crate::flush_scope::persist_now)), and by the epoch rule
/// (`flush_scope`'s module doc) this function does not return until every
/// mutation completed before the request's end, whichever request made it,
/// is in an export that has been written — so a response that reports a
/// change done means the change is durable, even when the change was
/// written from another request's poll (a coalesced activation). When that
/// export fails, an answer that reports success (below 400) is replaced by a
/// 500, because the reply must not claim a durability it does not have. The
/// change is not undone, though: it is already live in the in-memory
/// database, every later read sees it, and the next export that succeeds
/// persists it — possibly this request's own after-response flush. A caller
/// that retries on the 500 therefore repeats a change that did happen (a
/// retried `dev_write_file` creates another generation). An error answer
/// goes out as it is, the 400 and the 500 above included: it claims nothing
/// as saved, and it is what says why the request failed.
///
/// The failed export itself is reported only as this `tracing::error` in the
/// console: the request's audit row was queued with the flow's own status, so
/// under the browser's default `errors` policy no `request_logs` row records
/// a replaced answer at all, and under `all` the row carries the flow's
/// status, not 500.
///
/// The request also runs inside its own
/// [`AfterResponse`](impresspress_core::after_response::AfterResponse)
/// scope (the one Cloudflare's entry opens), so its `request_logs` audit row
/// and the tasks its handlers [`defer`](impresspress_core::deferred::defer)
/// are queued on it instead of being written or spawned on the response
/// path. The returned promise runs that work — the audit row first, then
/// the tasks together — in a flush scope of its own, so it too exports at
/// most once. It starts on the next task of the event loop, once the
/// response has been handed back, and its failures are logged: there is no
/// response left to carry them. It also settles no earlier than the final
/// writes the request's producers still owe
/// ([`final_write`](impresspress_core::after_response::final_write)) are
/// released: a streamed reply whose reader left may still write once, from
/// its producer. The service worker must pass the promise to
/// `event.waitUntil`: nothing else keeps the worker alive until it settles,
/// and a worker stopped before then loses the audit row, the deferred tasks
/// and the final writes — never the request's own changes, which were
/// written above. Every answer comes with that promise, a failed request's
/// too. Only an `Err` hands back none: the work of a runtime that has
/// stopped is not kept alive.
///
/// Both scopes are re-entered on every poll, so requests interleaved on the
/// service worker's one thread each flush their own mutations at their own
/// end and each queue their own after-response work.
///
/// The after-response scope is a root
/// ([`scope_root`](impresspress_core::after_response::scope_root)): this is
/// the outermost scope of the service worker's fetch future (the consumer's
/// `handle_request` export, [`dispatch_fetch`]), so each poll leaves no
/// request current when it ends. A wasm trap mid-poll (`panic = "abort"`)
/// runs no destructor and would otherwise leave this request's work current
/// for every later poll on an instance that keeps serving.
pub async fn dispatch_request(
    request: web_sys::Request,
) -> Result<(web_sys::Response, js_sys::Promise), JsValue> {
    let Some(wafer) = current_wafer() else {
        let response = build_error_response(
            503,
            "impresspress-browser: runtime not initialized — call store_wafer() first",
        )?;
        return Ok((response, js_sys::Promise::resolve(&JsValue::UNDEFINED)));
    };
    let after = AfterResponse::new();
    let (result, flush) = crate::flush_scope::run(after_response::scope_root(
        Rc::clone(&after),
        answer(wafer, request),
        after_response_found_stale,
    ))
    .await;
    let work = after_response_work(&after);
    if let Err(error) = flush {
        tracing::error!(
            %error,
            "the request's changes were not written to OPFS; they stay live in memory \
             and the next successful export persists them"
        );
        if matches!(&result, Ok(response) if response.status() < 400) {
            let response = build_error_response(
                500,
                "impresspress-browser: the change is live but could not be saved to browser \
                 storage yet; the next successful save persists it, so retrying repeats it",
            )?;
            return Ok((response, work));
        }
    }
    Ok((result?, work))
}

/// What `wafer`'s `site-main` flow answers `request`, or the fixed 400 or 500
/// of a request that cannot be read or whose response cannot be built. An
/// `Err` only when that fixed answer cannot be built either. See
/// [`dispatch_request`].
async fn answer(
    wafer: Rc<wafer_run::Wafer>,
    request: web_sys::Request,
) -> Result<web_sys::Response, JsValue> {
    let (msg, input) = match convert::request_to_message(&request).await {
        Ok(read) => read,
        Err(cause) => {
            tracing::error!(cause = %bridge::describe(&cause), "a request could not be read");
            return build_error_response(
                400,
                "impresspress-browser: the request could not be read, so it was not handled",
            );
        }
    };
    let output = wafer.run("site-main", msg, input).await;
    convert::output_to_response(output).await.or_else(|cause| {
        tracing::error!(cause = %bridge::describe(&cause), "a response could not be built");
        build_error_response(
            500,
            "impresspress-browser: the request was handled, but its response could not be built",
        )
    })
}

/// [`dispatch_request`]'s answer as the object a service worker's fetch
/// handler reads: `{ response, after }`. The handler returns `response` to
/// `respondWith` and passes `after` to `event.waitUntil` — see
/// [`dispatch_request`] for why the second is not optional. The shape a
/// consumer's `#[wasm_bindgen] handle_request` export resolves to.
pub async fn dispatch_fetch(request: web_sys::Request) -> Result<JsValue, JsValue> {
    let (response, after) = dispatch_request(request).await?;
    let answer = js_sys::Object::new();
    js_sys::Reflect::set(&answer, &JsValue::from_str("response"), &response)?;
    js_sys::Reflect::set(&answer, &JsValue::from_str("after"), &after)?;
    Ok(answer.into())
}

/// The promise for the work `after` holds: its audit row, then its deferred
/// tasks together, in one flush scope, joined with the release of its final
/// writes. See [`dispatch_request`].
///
/// There is no statement reservation to release between the row and the
/// tasks, as Cloudflare's `after_response_work` does: the browser database
/// has no per-request statement limit, so nothing was held back for the row.
///
/// The final writes are joined with the whole of that work, not appended to
/// it: a stream whose guard is still held when the row is due does not
/// delay the row. Each final write flushes itself, outside every flush
/// scope, as any write a producer makes does (`flush_scope`).
///
/// The promise's future is a task of its own and runs no request's
/// dispatch, so its root is
/// [`scope_root_outside_request`](after_response::scope_root_outside_request):
/// what its tasks defer is refused, not queued into a request.
fn after_response_work(after: &AfterResponse) -> js_sys::Promise {
    let audit_row = after.take_audit_row();
    let tasks = after.take_tasks();
    let final_writes = after.take_final_writes();
    let work = after_response_work_future(audit_row, tasks, final_writes);
    wasm_bindgen_futures::future_to_promise(after_response::scope_root_outside_request(
        async move {
            futures::future::join(work, remove_left_swap_files_once())
                .await
                .0
        },
        after_response_found_stale,
    ))
}

/// Remove what Chromium left beside our files when it ended in the middle of a
/// write ([`bridge::remove_left_swap_files`]): once in a worker, after its first
/// response. A failure is logged, and the next worker tries again.
async fn remove_left_swap_files_once() {
    thread_local! {
        static BEGUN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if BEGUN.replace(true) {
        return;
    }
    next_task().await;
    if let Err(cause) = bridge::remove_left_swap_files().await {
        tracing::warn!(cause = %bridge::describe(&cause), "left swap files were not removed");
    }
}

/// The `found_stale` hook of this host's after-response roots: a request's
/// work was found current where none can be, so a request was stopped
/// mid-poll (a trap) on an instance that kept serving.
fn after_response_found_stale() {
    tracing::warn!(
        cell = "after-response",
        "ip-root-found-stale: a request stopped mid-poll left its after-response work current; cleared"
    );
}

/// [`after_response_work`]'s future.
async fn after_response_work_future(
    audit_row: Option<after_response::QueuedRequestLog>,
    tasks: Vec<impresspress_core::deferred::DeferredTask>,
    final_writes: after_response::FinalWrites,
) -> Result<JsValue, JsValue> {
    if audit_row.is_none() && tasks.is_empty() && final_writes.is_empty() {
        return Ok(JsValue::UNDEFINED);
    }
    let row_and_tasks = async move {
        if audit_row.is_none() && tasks.is_empty() {
            return;
        }
        next_task().await;
        let ((), flush) = crate::flush_scope::run(async move {
            if let Some(row) = audit_row {
                let db = crate::make_database_service();
                if let Err(failure) = after_response::persist_audit_row(db.as_ref(), row).await {
                    tracing::warn!(
                        table = failure.table,
                        error = %failure.error,
                        "request audit row not written"
                    );
                }
            }
            futures::future::join_all(tasks).await;
        })
        .await;
        if let Err(error) = flush {
            tracing::warn!(%error, "after-response work was not written to OPFS");
        }
    };
    futures::future::join(row_and_tasks, final_writes.released()).await;
    Ok(JsValue::UNDEFINED)
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &js_sys::Function, delay_ms: i32) -> JsValue;
}

/// Resolve on the event loop's next task. Everything a response goes through
/// on its way out of the service worker — this crate's future resolving,
/// `handle_request`'s promise, `respondWith` taking the response — happens
/// in microtasks, so work that waits for the next task cannot put its
/// synchronous sql.js statements and database export ahead of the reply.
async fn next_task() {
    let tick = js_sys::Promise::new(&mut |resolve, _reject| {
        set_timeout(&resolve, 0);
    });
    // `setTimeout` never rejects the promise it resolves.
    let _ = wasm_bindgen_futures::JsFuture::from(tick).await;
}

fn build_error_response(status: u16, body: &str) -> Result<web_sys::Response, JsValue> {
    let init = web_sys::ResponseInit::new();
    init.set_status(status);
    web_sys::Response::new_with_opt_str_and_init(Some(body), &init)
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use wasm_bindgen_test::*;

    use super::*;

    fn empty_wafer() -> wafer_run::Wafer {
        let cfg: std::sync::Arc<dyn wafer_run::ConfigSource> =
            std::sync::Arc::new(wafer_run::StaticConfigSource::default());
        wafer_run::Wafer::new(cfg).expect("wafer")
    }

    #[wasm_bindgen_test]
    fn first_store_succeeds_and_second_cold_store_fails() {
        forget_wafer();
        assert!(!is_initialized());
        store_wafer(empty_wafer()).expect("first store");
        assert!(is_initialized());
        assert!(
            store_wafer(empty_wafer()).is_err(),
            "store_wafer is single-shot"
        );
    }

    #[wasm_bindgen_test]
    fn replace_returns_the_previous_runtime_and_keeps_it_alive() {
        forget_wafer();
        store_wafer(empty_wafer()).unwrap();
        let held = current_wafer().expect("current");
        let previous = replace_wafer(empty_wafer()).expect("replace");
        assert!(
            Rc::ptr_eq(&held, &previous),
            "replace hands back the runtime that was active"
        );
        assert_eq!(
            Rc::strong_count(&previous),
            2,
            "an in-flight holder keeps the old runtime alive"
        );
        let now = current_wafer().unwrap();
        assert!(!Rc::ptr_eq(&now, &previous));
    }

    #[wasm_bindgen_test]
    fn replace_before_store_is_an_error() {
        forget_wafer();
        assert!(replace_wafer(empty_wafer()).is_err());
    }

    /// An over-cap body is dropped and the message marked, so that the flow
    /// answers 413. An error here would be answered 400 without the flow, and
    /// the uploader not told that the body is too large. The assertion of the
    /// status itself lives with the code that builds it
    /// (`impresspress_core::pipeline`'s `oversized_body_tests`), because an
    /// empty `Wafer` has no `site-main` flow to answer through.
    #[wasm_bindgen_test]
    async fn an_over_cap_request_body_is_marked_and_dropped() {
        let body = js_sys::Uint8Array::new_with_length(
            (impresspress_core::streaming::MAX_REQUEST_BODY_BYTES + 1) as u32,
        );
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        init.set_body(&body);
        let request = web_sys::Request::new_with_str_and_init(
            "https://dev.impresspress.org/b/storage/api/buckets/photos/objects?key=big.bin",
            &init,
        )
        .expect("build request");

        let (msg, input) = convert::request_to_message(&request)
            .await
            .expect("conversion must not fail the fetch");

        assert!(
            impresspress_core::streaming::body_too_large(&msg),
            "the marker the pipeline refuses on"
        );
        let forwarded = input
            .collect_to_bytes()
            .await
            .expect("an in-memory body does not fail");
        assert!(
            forwarded.is_empty(),
            "an oversized body must not reach a block"
        );
    }

    /// The scheme is the one of the URL that was fetched.
    #[wasm_bindgen_test]
    async fn the_message_has_the_scheme_of_the_url() {
        for scheme in ["https", "http"] {
            let url = format!("{scheme}://localhost/openapi.json");
            let request = web_sys::Request::new_with_str(&url).expect("build request");
            let (msg, _) = convert::request_to_message(&request)
                .await
                .expect("a message");
            assert_eq!(
                msg.get_meta(impresspress_core::site_address::META_REQ_SCHEME),
                scheme
            );
        }
    }

    // ─── dispatch_request: the request's flush, then the work after it ─────

    /// A request through the real `site-main` pipeline
    /// (`impresspress_core::handle_request`, via the router block the
    /// browser runtime registers) to one test block, which writes rows on
    /// `/b/a2test/write`, fails with a 500 on `/b/a2test/fail`, and does
    /// both on `/b/a2test/write-and-fail`. The pipeline queues the request's
    /// audit row on the scope `dispatch_request` opens, exactly as for any
    /// browser request.
    mod after_response_order {
        use std::{collections::HashMap, sync::Arc};

        use impresspress_core::{
            after_response::{final_write, FinalWrite},
            routing::{ExtraRoute, RouteAccess},
        };
        use wafer_core::interfaces::database::service::DatabaseService;
        use wafer_run::{
            context::Context, Block, BlockInfo, ErrorCode, InputStream, LifecycleEvent, Message,
            OutputStream, WaferError,
        };

        use super::*;
        use crate::database::{
            test_support::{fail_next_opfs_write, fresh_db, opfs_writes},
            BrowserDatabaseService,
        };

        thread_local! {
            /// The final-write guard a `/hold` request took, until its test
            /// releases it.
            static HELD: std::cell::RefCell<Option<FinalWrite>> =
                const { std::cell::RefCell::new(None) };
        }

        const WRITES: &str = "a2_writes";
        const LOGS: &str = impresspress_core::platform_state::request_logs::TABLE;
        const BLOCK: &str = "a2test/mutator";
        /// Why `/b/a2test/write-and-fail` fails.
        const REASON: &str = "a2test: the rows are written, the rest is not";

        struct Mutator;

        #[wafer_block::wafer_async_trait]
        impl Block for Mutator {
            fn info(&self) -> BlockInfo {
                BlockInfo::new(
                    BLOCK,
                    "0.0.1",
                    "http-handler@v1",
                    "writes a row per request",
                )
            }

            async fn handle(
                &self,
                _ctx: &dyn Context,
                msg: Message,
                _input: InputStream,
            ) -> OutputStream {
                if msg.path().ends_with("/fail") {
                    return impresspress_core::http::err_internal_no_cause("a2test: failing");
                }
                if msg.path().ends_with("/hold") {
                    // A final write still owed, as a streamed reply whose
                    // reader left would owe one; the test releases it.
                    HELD.with(|held| *held.borrow_mut() = Some(final_write()));
                    return impresspress_core::http::ok_json(&serde_json::json!({ "ok": true }));
                }
                // Two mutations, so a request that is not one flush scope
                // shows as two exports.
                for n in 0..2 {
                    let row = HashMap::from([(
                        "id".to_string(),
                        serde_json::json!(format!("{}#{n}", msg.path())),
                    )]);
                    if let Err(e) = BrowserDatabaseService.create(WRITES, row).await {
                        return impresspress_core::http::err_internal("a2test: write", e);
                    }
                }
                if msg.path().ends_with("/write-and-fail") {
                    return OutputStream::error(WaferError::new(ErrorCode::Internal, REASON));
                }
                impresspress_core::http::ok_json(&serde_json::json!({ "ok": true }))
            }

            async fn lifecycle(
                &self,
                _ctx: &dyn Context,
                _event: LifecycleEvent,
            ) -> Result<(), WaferError> {
                Ok(())
            }
        }

        #[wasm_bindgen(inline_js = r#"
const PlatformResponse = globalThis.Response;
export function refuseResponses(count) {
    globalThis.Response = count === 0 ? PlatformResponse : new Proxy(PlatformResponse, {
        construct() {
            count -= 1;
            if (count === 0) globalThis.Response = PlatformResponse;
            throw new TypeError(`refused, ${count} to go`);
        },
    });
}
"#)]
        extern "C" {
            /// Make the next `count` constructions of a `Response` throw, as
            /// on a platform that cannot build one, and all later ones work.
            /// The error says how many are still to be refused.
            #[wasm_bindgen(js_name = refuseResponses)]
            fn refuse_responses(count: u32);
        }

        /// Let every queued microtask run: a JS promise resolved now is
        /// awaited, which settles only after the microtasks queued before it.
        async fn drain_microtasks() {
            for _ in 0..8 {
                wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED))
                    .await
                    .expect("a resolved promise");
            }
        }

        /// A fresh database holding the test table and `request_logs`, and a
        /// runtime whose `site-main` flow is the pipeline, with request-log
        /// policy `policy`.
        async fn install(policy: &str) -> BrowserDatabaseService {
            refuse_responses(0);
            let db = fresh_db().await;
            db.exec_raw(
                &format!(
                    "CREATE TABLE {WRITES} (id TEXT PRIMARY KEY, created_at TEXT, updated_at TEXT)"
                ),
                &[],
            )
            .await
            .expect("create writes table");
            db.exec_raw(
                &format!(
                    "CREATE TABLE {LOGS} (id TEXT PRIMARY KEY, flow_id TEXT, method TEXT, \
                     path TEXT, status TEXT, status_code INTEGER, duration_ms INTEGER, \
                     error_message TEXT, client_ip TEXT, user_id TEXT, block TEXT, \
                     created_at TEXT, updated_at TEXT)"
                ),
                &[],
            )
            .await
            .expect("create request_logs");

            let cfg: Arc<dyn wafer_run::ConfigSource> =
                Arc::new(wafer_run::StaticConfigSource::default());
            let mut wafer = wafer_run::Wafer::new(cfg).expect("wafer");
            let mutator: Arc<dyn Block> = Arc::new(Mutator);
            let infos = vec![Arc::new(mutator.info())];
            wafer
                .register_block(BLOCK, mutator)
                .expect("register mutator");
            #[expect(
                clippy::arc_with_non_send_sync,
                reason = "`register_block` takes an `Arc<dyn Block>`; on this \
                          single-threaded target the router's `Arc` makes no \
                          cross-thread claim"
            )]
            let router: Arc<dyn Block> = Arc::new(
                impresspress_core::blocks::router::ImpresspressRouterBlock::with_extra_routes(
                    Arc::new(std::sync::OnceLock::from(
                        impresspress_core::crypto::JwtSecret::new(
                            "test-secret-padded-to-32-bytes-or-more".to_string(),
                        )
                        .expect("the secret is long enough"),
                    )),
                    Arc::new(impresspress_core::features::AllEnabled),
                    infos,
                    vec![ExtraRoute::new("/b/a2test/", BLOCK, RouteAccess::Public)],
                ),
            );
            wafer
                .register_block(impresspress_core::blocks::router::ROUTER_BLOCK_ID, router)
                .expect("register router");
            wafer
                .add_flow_json(
                    r#"{ "id": "site-main", "name": "Site Main", "version": "0.1.0",
                         "description": "test",
                         "steps": [ { "id": "router", "block": "impresspress/router" } ],
                         "config": { "on_error": "stop" } }"#,
                )
                .expect("site-main");
            wafer.set_config_snapshot(HashMap::from([(
                impresspress_core::config_vars::REQUEST_LOG_CONFIG_KEY.to_string(),
                policy.to_string(),
            )]));
            wafer.seal().await.expect("seal");
            forget_wafer();
            store_wafer(wafer).expect("store");
            db
        }

        fn post(path: &str) -> web_sys::Request {
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            web_sys::Request::new_with_str_and_init(
                &format!("https://dev.impresspress.org{path}"),
                &init,
            )
            .expect("build request")
        }

        /// A `POST` whose body was read before, so the dispatch cannot read
        /// it: the read is rejected, as it is for an upload that breaks off.
        async fn post_that_cannot_be_read() -> web_sys::Request {
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_body(&JsValue::from_str("read before"));
            let request = web_sys::Request::new_with_str_and_init(
                "https://dev.impresspress.org/b/a2test/write",
                &init,
            )
            .expect("build request");
            wasm_bindgen_futures::JsFuture::from(request.text().expect("body"))
                .await
                .expect("the first read");
            request
        }

        async fn text(response: &web_sys::Response) -> String {
            wasm_bindgen_futures::JsFuture::from(response.text().expect("body"))
                .await
                .expect("read body")
                .as_string()
                .expect("text")
        }

        /// The status and the body `request` is answered with, once the work
        /// it left has run as well.
        async fn answer(request: web_sys::Request) -> (u16, String) {
            let (response, after) = dispatch_request(request)
                .await
                .expect("the request is answered");
            let body = text(&response).await;
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            (response.status(), body)
        }

        async fn logged(db: &BrowserDatabaseService) -> i64 {
            db.count(LOGS, &[]).await.expect("count request_logs")
        }

        async fn written(db: &BrowserDatabaseService) -> i64 {
            db.count(WRITES, &[]).await.expect("count writes")
        }

        /// **The order a reply promises**: a request that mutates twice is
        /// answered after exactly one export, which already holds its
        /// changes, and before its audit row exists — even once every
        /// microtask queued behind the reply has run, which is how the reply
        /// travels to `respondWith`. The audit row is written by the `after`
        /// promise, in an export of its own. Fails if the request is not one
        /// flush scope (two exports), if its flush is left to run after the
        /// reply (none), if the audit row is written on the response path, or
        /// if the after-response work starts before the reply has left.
        #[wasm_bindgen_test]
        async fn the_reply_is_durable_and_the_audit_row_comes_after_it() {
            let db = install("all").await;
            let before = opfs_writes();

            let (response, after) = dispatch_request(post("/b/a2test/write"))
                .await
                .expect("dispatch");

            assert_eq!(response.status(), 200);
            assert_eq!(opfs_writes() - before, 1, "one export, before the reply");
            assert_eq!(logged(&db).await, 0, "no audit row on the response path");
            drain_microtasks().await;
            assert_eq!(
                logged(&db).await,
                0,
                "the after-response work waits for the next task"
            );

            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert_eq!(logged(&db).await, 1, "the audit row, after the reply");
            assert_eq!(
                opfs_writes() - before,
                2,
                "the after-response work exports once, on its own"
            );

            crate::db_init().await.expect("reopen from OPFS");
            assert_eq!(written(&db).await, 2, "the request's rows are on disk");
            assert_eq!(logged(&db).await, 1, "and so is the audit row");
        }

        /// **Both after-response scopes are roots.** A request stopped
        /// mid-poll leaves its work current (stood in for by a scope whose
        /// guard never ran). The next request's dispatch clears it, and none
        /// of that request's work reaches it; the after-response promise's
        /// own root clears one found when it starts. Fails if either scope
        /// restores what it found.
        #[wasm_bindgen_test]
        async fn the_dispatch_and_its_after_response_work_are_roots() {
            let _db = install("all").await;
            let dead = AfterResponse::new();
            after_response::enter_for_test(Rc::clone(&dead));

            let (response, after) = dispatch_request(post("/b/a2test/write"))
                .await
                .expect("dispatch");

            assert_eq!(response.status(), 200);
            assert!(
                after_response::current_for_test().is_none(),
                "the dispatch's scope is a root"
            );
            assert!(
                dead.take_audit_row().is_none(),
                "the request's audit row went to its own work"
            );

            after_response::enter_for_test(Rc::clone(&dead));
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert!(
                after_response::current_for_test().is_none(),
                "the after-response work's scope is a root"
            );
        }

        /// **A reply never claims durability it does not have**: a mutating
        /// request whose one flush fails answers 500 in place of the flow's
        /// 200, and its after-response work still runs — its export persists
        /// the request's rows, which stayed live in memory. Fails if the
        /// flush result is ignored (the 200 goes out), or if a failed flush
        /// drops the after-response work.
        #[wasm_bindgen_test]
        async fn a_failed_request_flush_answers_500_and_the_next_flush_persists_it() {
            let db = install("all").await;
            let before = opfs_writes();

            fail_next_opfs_write();
            let (response, after) = dispatch_request(post("/b/a2test/write"))
                .await
                .expect("dispatch");

            assert_eq!(response.status(), 500, "the flow's 200 is replaced");
            assert_eq!(opfs_writes(), before, "the request's export failed");
            assert_eq!(written(&db).await, 2, "the change is live in memory");

            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert_eq!(opfs_writes() - before, 1, "the after-response flush wrote");

            crate::db_init().await.expect("reopen from OPFS");
            assert_eq!(
                written(&db).await,
                2,
                "the next successful flush persisted the request's rows"
            );
            assert_eq!(logged(&db).await, 1, "and the audit row");
        }

        /// **An error says what went wrong**: a request that changes rows and
        /// then fails is answered with its own status and reason, also when
        /// its flush fails, since that answer claims nothing as saved. Its
        /// after-response work persists the rows, as after a success. Fails
        /// if a failed flush replaces the flow's error.
        #[wasm_bindgen_test]
        async fn a_failed_request_answers_with_its_own_error_when_its_flush_fails() {
            let db = install("all").await;
            let before = opfs_writes();

            fail_next_opfs_write();
            let (response, after) = dispatch_request(post("/b/a2test/write-and-fail"))
                .await
                .expect("dispatch");

            assert_eq!(response.status(), 500);
            let body = text(&response).await;
            assert!(body.contains(REASON), "the flow's own reason: {body}");
            assert_eq!(opfs_writes(), before, "the request's export failed");

            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert_eq!(opfs_writes() - before, 1, "the after-response flush wrote");
            crate::db_init().await.expect("reopen from OPFS");
            assert_eq!(written(&db).await, 2, "and with it the request's rows");
        }

        /// **A request that cannot be read fails alone.** It is answered 400
        /// and does not reach the flow, so it changes nothing and has no audit
        /// row, and the same runtime serves the next request. Fails if the
        /// failed read is an `Err`, which stops the runtime for every page.
        #[wasm_bindgen_test]
        async fn a_request_that_cannot_be_read_costs_only_itself() {
            let db = install("all").await;

            let (status, body) = answer(post_that_cannot_be_read().await).await;
            assert_eq!(status, 400, "{body}");
            assert!(body.contains("the request could not be read"), "{body}");
            assert_eq!(written(&db).await, 0, "the flow did not run");
            assert_eq!(logged(&db).await, 0, "so it queued no audit row");

            let (status, body) = answer(post("/b/a2test/write")).await;
            assert_eq!(status, 200, "the next request is served: {body}");
        }

        /// **A response that cannot be built fails alone.** The request is
        /// answered 500 and the same runtime serves the next one. What the
        /// flow did stands: its changes are saved, and the work it left (its
        /// audit row, here) runs. Fails if the failed response is an `Err`,
        /// which stops the runtime and drops that work.
        #[wasm_bindgen_test]
        async fn a_response_that_cannot_be_built_costs_only_itself() {
            let db = install("all").await;

            refuse_responses(1);
            let (status, body) = answer(post("/b/a2test/write")).await;
            assert_eq!(status, 500, "{body}");
            assert!(body.contains("its response could not be built"), "{body}");
            crate::db_init().await.expect("reopen from OPFS");
            assert_eq!(written(&db).await, 2, "the request's rows are saved");
            assert_eq!(logged(&db).await, 1, "and so is its audit row");

            let (status, body) = answer(post("/b/a2test/next")).await;
            assert_eq!(status, 200, "the next request is served: {body}");
        }

        /// **A request's own failure is what its answer names**, also when
        /// the export at its end fails: neither answer claims anything as
        /// saved. Fails if the failed export's 500 takes the place of either.
        #[wasm_bindgen_test]
        async fn a_requests_own_failure_is_its_answer_when_its_export_fails_too() {
            let db = install("all").await;

            // A row no export holds yet, so the request that cannot be read
            // ends with an export although it changes nothing itself.
            fail_next_opfs_write();
            let row = HashMap::from([("id".to_string(), serde_json::json!("unexported"))]);
            db.create(WRITES, row).await.expect_err("its export fails");
            fail_next_opfs_write();
            let before = opfs_writes();
            let (status, body) = answer(post_that_cannot_be_read().await).await;
            assert_eq!(status, 400, "{body}");
            assert!(body.contains("the request could not be read"), "{body}");
            assert_eq!(opfs_writes(), before, "nothing was exported");
            let (status, body) = answer(post("/b/a2test/write")).await;
            assert_eq!(status, 200, "the failed export was the 400's: {body}");

            refuse_responses(1);
            fail_next_opfs_write();
            let (status, body) = answer(post("/b/a2test/next")).await;
            assert_eq!(status, 500, "{body}");
            assert!(body.contains("its response could not be built"), "{body}");
        }

        /// **What an `Err` means**: the platform builds no response at all,
        /// so not even a request's failure can be answered. The error is what
        /// it said to that last attempt. This is the one failure the service
        /// worker is told of, and the one the browser specs stop a runtime
        /// with (`killRuntime`).
        #[wasm_bindgen_test]
        async fn an_err_means_that_no_response_can_be_built() {
            install("errors").await;

            refuse_responses(2);
            let error = dispatch_request(post("/b/a2test/write"))
                .await
                .expect_err("nothing can be answered");
            assert_eq!(crate::bridge::describe(&error), "refused, 0 to go");
        }

        /// Under the browser default `errors`, a 200 leaves no row and costs
        /// no export after the reply; a 500 is logged.
        #[wasm_bindgen_test]
        async fn under_errors_only_a_server_error_is_logged() {
            let db = install("errors").await;
            let before = opfs_writes();

            let (ok, after) = dispatch_request(post("/b/a2test/write"))
                .await
                .expect("dispatch");
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert_eq!(ok.status(), 200);
            assert_eq!(logged(&db).await, 0, "a 200 is not logged under errors");
            assert_eq!(
                opfs_writes() - before,
                1,
                "and nothing is exported after it"
            );

            let (failed, after) = dispatch_request(post("/b/a2test/fail"))
                .await
                .expect("dispatch");
            assert_eq!(failed.status(), 500);
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
            assert_eq!(logged(&db).await, 1, "a 500 is logged");
        }

        /// Whether `promise` has settled, without waiting for it: a race with
        /// an already-resolved marker is won by `promise` only when it has
        /// settled already, because `Promise.race` subscribes in order.
        async fn has_settled(promise: &js_sys::Promise) -> bool {
            const PENDING: &str = "pending";
            let race = js_sys::Promise::race(&js_sys::Array::of2(
                promise,
                &js_sys::Promise::resolve(&JsValue::from_str(PENDING)),
            ));
            let winner = wasm_bindgen_futures::JsFuture::from(race)
                .await
                .expect("the race settles");
            winner.as_string().as_deref() != Some(PENDING)
        }

        /// A request with no audit row and no deferred task — what an SSE
        /// stream without the `resp.stream` marker is — still hands back a
        /// pending `after` while a final write is owed, and it settles once
        /// the guard is released. Fails while `after_response_work` resolves
        /// at once for a request with no row and no task.
        #[wasm_bindgen_test]
        async fn the_after_promise_waits_for_a_final_write() {
            let db = install("errors").await;

            let (response, after) = dispatch_request(post("/b/a2test/hold"))
                .await
                .expect("dispatch");
            assert_eq!(response.status(), 200);
            next_task().await;
            drain_microtasks().await;
            assert_eq!(logged(&db).await, 0, "a 200 under errors queues no row");
            assert!(
                !has_settled(&after).await,
                "the worker is kept alive for the owed write"
            );

            drop(
                HELD.with(|held| held.borrow_mut().take())
                    .expect("the request took its guard"),
            );
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
        }

        /// A held guard does not delay the request's audit row: the row is
        /// written on the next task, as without a guard, while `after` stays
        /// pending for the owed write. Fails if the final writes are awaited
        /// before the row instead of alongside it.
        #[wasm_bindgen_test]
        async fn a_held_guard_does_not_delay_the_audit_row() {
            let db = install("all").await;

            let (response, after) = dispatch_request(post("/b/a2test/hold"))
                .await
                .expect("dispatch");
            assert_eq!(response.status(), 200);
            // The after-response work queues its wait for the event loop's
            // next task once its promise is first polled, in a microtask; this
            // test's own wait is queued after it, and the row is written in
            // the microtasks that follow the work's.
            drain_microtasks().await;
            next_task().await;
            drain_microtasks().await;
            assert_eq!(logged(&db).await, 1, "the audit row is written");
            assert!(
                !has_settled(&after).await,
                "while the owed write keeps the worker alive"
            );

            drop(
                HELD.with(|held| held.borrow_mut().take())
                    .expect("the request took its guard"),
            );
            wasm_bindgen_futures::JsFuture::from(after)
                .await
                .expect("after-response work");
        }
    }
}
