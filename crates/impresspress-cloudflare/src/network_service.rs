use std::{
    cell::Cell,
    collections::HashMap,
    future::Future,
    pin::{pin, Pin},
    time::Duration,
};

use futures::{
    future::{select, Either},
    StreamExt,
};
use impresspress_core::util::now_millis;
use wafer_block::{common::ErrorCode, OutputStream, WaferError};
use wafer_core::interfaces::network::service::{
    NetworkError, NetworkLimits, NetworkService, Request, Response, ResponseHead,
};

/// NetworkService using CF Worker's fetch API, within the limits the
/// `wafer-run/network` block reads from its config (`WAFER_RUN__NETWORK__*`)
/// at its `Init` and applies through [`NetworkService::configure`].
///
/// One instance serves every request on its runtime. It holds the limits and
/// no request's binding: `fetch` is a global. The limits are in a `Cell`
/// rather than behind a borrow or a lock, by the rule of
/// [`impresspress_core::isolate_cell`].
#[derive(Default)]
pub struct WorkerFetchService {
    limits: Cell<NetworkLimits>,
}

/// One `fetch`, from the call that asked for it to the end of its body, and
/// the limits it has to keep.
///
/// Dropped before [`finish`](Self::finish), it aborts the `fetch`: a request
/// that hit a limit, or that nothing waits for any more, lets go of the
/// upstream's connection.
struct Exchange {
    /// As they were at the start. Limits configured since then are for the
    /// requests after this one.
    limits: NetworkLimits,
    /// The most the whole exchange may take. `None` for a buffered request:
    /// the network handler races its whole redirect chain against
    /// `buffered_deadline`, and drops it.
    total: Option<Duration>,
    started_ms: u64,
    /// Set while there is a `fetch` to abort.
    controller: Option<worker::AbortController>,
}

impl Exchange {
    fn start(limits: NetworkLimits, total: Option<Duration>) -> Self {
        Self {
            limits,
            total,
            started_ms: now_millis(),
            controller: None,
        }
    }

    /// The upstream's response head.
    ///
    /// `fetch` does not report when it has connected, so the head has the time
    /// to connect and the time for one read together.
    async fn fetch(&mut self, request: worker::Request) -> Result<worker::Response, String> {
        let controller = worker::AbortController::default();
        let signal = controller.signal();
        self.controller = Some(controller);
        let limit = self
            .limits
            .connect_timeout
            .saturating_add(self.limits.read_timeout);
        let request = worker::Fetch::Request(request);
        self.within("response", limit, request.send_with_signal(&signal))
            .await?
            .map_err(|e| format!("fetch error: {e}"))
    }

    /// `event`'s output, if it is there within `limit` and before the total is
    /// up. The error names the one that was not kept, `what` being the event.
    async fn within<F: Future>(
        &self,
        what: &str,
        limit: Duration,
        event: F,
    ) -> Result<F::Output, String> {
        let left = self.total.map_or(Duration::MAX, |total| {
            let elapsed_ms = now_millis().saturating_sub(self.started_ms);
            total.saturating_sub(Duration::from_millis(elapsed_ms))
        });
        // An event that is always ready would win against any timer, so with
        // nothing left it is not asked for.
        if !left.is_zero() {
            let timer = timer(limit.min(left));
            if let Either::Left((output, _)) = select(pin!(event), pin!(timer)).await {
                return Ok(output);
            }
        }
        Err(match self.total {
            Some(total) if left < limit => format!("response not complete within {total:?}"),
            _ => format!("no {what} within {limit:?}"),
        })
    }

    /// The `fetch` is over: its body was read to the end, or it has none.
    fn finish(&mut self) {
        self.controller = None;
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        if let Some(controller) = self.controller.take() {
            controller.abort();
        }
    }
}

/// A timer for `length`, or for the longest a timer can be: `setTimeout`
/// takes its milliseconds as an `i32`, and one that does not fit would wrap
/// around and fire at once.
fn timer(length: Duration) -> worker::Delay {
    worker::Delay::from(length.min(Duration::from_millis(i32::MAX as u64)))
}

/// The body of a response, read within the limits of its [`Exchange`].
struct LimitedBody {
    /// Owns a `'static` handle to the JS `ReadableStream`, so it outlives the
    /// `worker::Response` it came from.
    chunks: Pin<Box<worker::ByteStream>>,
    received: usize,
    exchange: Exchange,
}

impl LimitedBody {
    /// The next chunk, or `None` at the end of the body. After an error there
    /// is nothing more to read.
    ///
    /// What was received is counted against `max_response_bytes` here, whether
    /// or not the response advertised a length
    /// ([`send`](WorkerFetchService::send) refuses one that is too large).
    async fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        let NetworkLimits {
            max_response_bytes: cap,
            read_timeout,
            ..
        } = self.exchange.limits;
        let read = self
            .exchange
            .within("response data", read_timeout, self.chunks.next())
            .await?;
        let Some(chunk) = read else {
            self.exchange.finish();
            return Ok(None);
        };
        let chunk = chunk.map_err(|e| format!("reading response body: {e}"))?;
        self.received = self.received.saturating_add(chunk.len());
        if self.received > cap {
            return Err(format!("response body exceeds cap of {cap} bytes"));
        }
        Ok(Some(chunk))
    }
}

impl WorkerFetchService {
    /// Shared request setup + dispatch for both the buffered [`do_request`] and
    /// the streaming [`do_request_streaming`] paths: method parse, request
    /// init, header/body build, and the `fetch` call. Keeping it in one place
    /// means the two entry points can never drift on how a request is built or
    /// on any gate applied before dispatch — mirroring how the native
    /// `wafer-run/network` backend shares one `send_request`.
    ///
    /// Answers with the response head and, unless the response has none, the
    /// body, which both paths read through [`LimitedBody::next`]. All of it is
    /// under the limits of `exchange`. A response that advertises more bytes
    /// than they allow is refused here, before any of them is read.
    ///
    /// SSRF precheck (defense-in-depth, SEC-019 consumer follow-up): before
    /// dispatching the subrequest, the request URL is run through the shared
    /// [`is_ssrf_blocked_url`](impresspress_core::ssrf::is_ssrf_blocked_url)
    /// gate, so a request whose URL *literally* names an internal target —
    /// private/loopback/link-local/CGNAT IP literal, `localhost`, an
    /// IPv6-embedded-v4 form, or a well-known cloud-metadata hostname — is
    /// refused here rather than relying solely on Cloudflare's runtime
    /// sandbox. Applied in this shared helper so the buffered `do_request` and
    /// the streaming `do_request_streaming` can never drift on the gate.
    ///
    /// The gate sees the URL the caller asked for and nothing else, so a
    /// followed `3xx` would reach a second URL it never inspected. That half is
    /// closed in [`request_init`], which issues every subrequest with
    /// `RequestRedirect::Manual` rather than the Fetch API's default `follow`:
    /// the `3xx` comes back to wafer-run's network handler, which issues the
    /// next hop as a new request through this method, gate and grant check
    /// included.
    ///
    /// Honest boundary: a Worker cannot resolve DNS before `fetch`, so this
    /// precheck is necessarily URL/host-literal-based. It does NOT defend
    /// against DNS rebinding — a public-looking hostname that resolves to a
    /// private IP at connect time still reaches `fetch`; that residual case is
    /// Cloudflare's own subrequest-SSRF layer to catch (the native path closes
    /// it with a resolve-before-connect resolver, which the Workers `fetch`
    /// API gives no hook for). With every hop's URL gated, DNS rebinding is
    /// the sole residual.
    ///
    /// [`do_request`]: NetworkService::do_request
    /// [`do_request_streaming`]: NetworkService::do_request_streaming
    async fn send(
        req: &Request,
        mut exchange: Exchange,
    ) -> Result<(ResponseHead, Option<LimitedBody>), NetworkError> {
        if impresspress_core::ssrf::is_ssrf_blocked_url(&req.url) {
            return Err(NetworkError::RequestError(format!(
                "SSRF: refusing request to internal/blocked address: {}",
                req.url
            )));
        }

        let init = request_init(req)?;

        let mut worker_req = worker::Request::new_with_init(&req.url, &init)
            .map_err(|e| NetworkError::RequestError(format!("fetch init error: {e}")))?;

        // Propagate header failures instead of silently dropping the entire
        // header block — callers rely on Authorization, Content-Type etc.
        let headers = worker_req
            .headers_mut()
            .map_err(|e| NetworkError::RequestError(format!("headers_mut: {e}")))?;
        for (k, v) in &req.headers {
            headers
                .set(k, v)
                .map_err(|e| NetworkError::RequestError(format!("set header {k}: {e}")))?;
        }

        let mut resp = exchange
            .fetch(worker_req)
            .await
            .map_err(NetworkError::RequestError)?;
        let head = ResponseHead {
            status_code: resp.status_code(),
            headers: collect_headers(&resp),
        };

        // `Response::stream` errors only when the response carries no body
        // (`ResponseBody::Empty`): a 204, or the answer to a `HEAD`, which
        // advertises the length of what a `GET` would have returned.
        let Ok(chunks) = resp.stream() else {
            exchange.finish();
            return Ok((head, None));
        };

        // `Headers::get` is case-insensitive.
        let cap = exchange.limits.max_response_bytes;
        if let Ok(Some(len)) = resp.headers().get("content-length") {
            if let Ok(advertised) = len.parse::<u64>() {
                if advertised > cap as u64 {
                    return Err(NetworkError::RequestError(format!(
                        "response body {advertised} bytes exceeds cap of {cap} bytes"
                    )));
                }
            }
        }

        let body = LimitedBody {
            chunks: Box::pin(chunks),
            received: 0,
            exchange,
        };
        Ok((head, Some(body)))
    }
}

/// Build the `RequestInit` for one outbound subrequest: method, body, and the
/// redirect mode.
///
/// Split out of [`WorkerFetchService::send`] so the redirect mode is
/// assertable without a live `fetch` — a security property that is otherwise
/// invisible until it is missing.
///
/// **Redirects are returned, never followed here.** The SSRF gate in `send`
/// inspects the URL it is handed and nothing else, and the Fetch API's
/// default is `redirect: follow`, so a `302 Location: http://169.254.169.254/…`
/// from a public-looking host would reach an address that gate never saw and
/// hand its body back to the block. `RequestRedirect::Manual` makes Workers
/// return the real `3xx`, with its `Location` readable, to wafer-run's network
/// handler. That handler follows redirects hop by hop: each hop is checked
/// against the calling block's network grant and issued as a new request
/// through `send`, so the SSRF gate sees every URL the Worker fetches. A
/// legitimate redirect therefore works, and one to an internal address is
/// refused before it is contacted.
fn request_init(req: &Request) -> Result<worker::RequestInit, NetworkError> {
    let method = match req.method.to_uppercase().as_str() {
        "GET" => worker::Method::Get,
        "POST" => worker::Method::Post,
        "PUT" => worker::Method::Put,
        "PATCH" => worker::Method::Patch,
        "DELETE" => worker::Method::Delete,
        "HEAD" => worker::Method::Head,
        other => {
            return Err(NetworkError::RequestError(format!(
                "unsupported HTTP method: {other}"
            )));
        }
    };

    let mut init = worker::RequestInit::new();
    init.with_method(method);
    init.with_redirect(worker::RequestRedirect::Manual);
    if let Some(ref body) = req.body {
        let uint8arr = js_sys::Uint8Array::from(&body[..]);
        init.with_body(Some(uint8arr.into()));
    }
    Ok(init)
}

/// Flatten a Worker response's headers into the wire-facing
/// `name → [values]` map (one entry per header name, all values preserved).
/// Shared by both the buffered and streaming paths so their head shapes match.
fn collect_headers(resp: &worker::Response) -> HashMap<String, Vec<String>> {
    let mut resp_headers: HashMap<String, Vec<String>> = HashMap::new();
    for (k, v) in resp.headers() {
        resp_headers.entry(k).or_default().push(v);
    }
    resp_headers
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl NetworkService for WorkerFetchService {
    async fn do_request(&self, req: &Request) -> Result<Response, NetworkError> {
        let exchange = Exchange::start(self.limits.get(), None);
        let (head, body) = Self::send(req, exchange).await?;
        let mut bytes = Vec::new();
        if let Some(mut body) = body {
            while let Some(chunk) = body.next().await.map_err(NetworkError::RequestError)? {
                bytes.extend_from_slice(&chunk);
            }
        }
        Ok(Response {
            status_code: head.status_code,
            headers: head.headers,
            body: bytes,
        })
    }

    async fn buffered_deadline(&self) {
        timer(self.limits.get().request_timeout).await;
    }

    fn configure(&self, limits: NetworkLimits) {
        self.limits.set(limits);
    }

    /// Streams the upstream `fetch` response body through the Worker's native
    /// `ReadableStream` (`Response::stream` → `worker::ByteStream`) into an
    /// [`OutputStream`], instead of buffering the whole body into a `Vec` like
    /// [`do_request`](Self::do_request). The [`ResponseHead`] (status +
    /// headers) is resolved eagerly from the response head; body chunks flow
    /// verbatim as they arrive.
    ///
    /// Goes through the same [`send`](Self::send) path as the buffered request,
    /// so the SSRF/allowlist posture is identical (see `send`'s doc). A
    /// body-read failure or a limit that is hit surfaces as an `Error` terminal
    /// after whatever bytes already streamed, never as a silent truncation
    /// reported as `Complete`; a dropped consumer aborts the blocked read via
    /// the paired cancellation token. A response with no body (e.g. `HEAD`,
    /// 204) yields an empty (`Complete`-only) body stream.
    async fn do_request_streaming(
        &self,
        req: &Request,
    ) -> Result<(ResponseHead, OutputStream), NetworkError> {
        let limits = self.limits.get();
        let exchange = Exchange::start(limits, limits.stream_timeout);
        let (head, body) = Self::send(req, exchange).await?;
        let Some(mut body) = body else {
            return Ok((head, OutputStream::respond_with_meta(vec![], vec![])));
        };
        let body = OutputStream::from_producer(move |sink, cancel| async move {
            loop {
                let Some(read) = cancel.run_until_cancelled(body.next()).await else {
                    return;
                };
                match read {
                    Ok(Some(chunk)) => {
                        if sink.send_chunk(chunk).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {
                        let _ = sink.complete(vec![]).await;
                        return;
                    }
                    Err(message) => {
                        let _ = sink
                            .error(WaferError::new(ErrorCode::Unavailable, message))
                            .await;
                        return;
                    }
                }
            }
        });
        Ok((head, body))
    }
}

// `worker::Fetch` is the Workers runtime's own `fetch`, so no test below lets a
// request leave the isolate: they inspect the `RequestInit` the service builds,
// assert on the SSRF gate, which returns before `fetch` is touched, or put a
// [`tests::FakeRuntime`] in its place.
#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use std::{pin::pin, time::Duration};

    use futures::StreamExt;
    use wafer_block::{stream::StreamEvent, OutputStream};
    use wafer_core::interfaces::network::service::{
        NetworkError, NetworkLimits, NetworkService, Request,
    };
    use wasm_bindgen::JsValue;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::{request_init, WorkerFetchService};
    use crate::services::make_fetch_network_service;

    fn request(method: &str, url: &str, body: Option<Vec<u8>>) -> Request {
        Request {
            method: method.to_string(),
            url: url.to_string(),
            headers: std::collections::HashMap::new(),
            body,
        }
    }

    /// Every subrequest, with a body or without, is issued with
    /// `redirect: manual`: the Fetch API's default (`follow`) would fetch a
    /// `3xx` target no gate inspected, and `error` would fail a legitimate
    /// redirect that wafer-run's network handler can follow hop by hop, each
    /// hop back through `send`'s SSRF gate and the caller's grant.
    #[wasm_bindgen_test]
    fn every_subrequest_returns_redirects_to_the_handler() {
        for req in [
            request("GET", "https://example.com/x", None),
            request("POST", "https://example.com/x", Some(b"{}".to_vec())),
            request("HEAD", "https://example.com/x", None),
        ] {
            let init = request_init(&req).expect("init");
            assert_eq!(
                Into::<&str>::into(init.redirect),
                "manual",
                "{} {} must hand a redirect back, not follow or fail it",
                req.method,
                req.url
            );
        }
    }

    #[wasm_bindgen_test]
    fn an_unsupported_method_is_still_refused() {
        let err = request_init(&request("TRACE", "https://example.com/", None))
            .expect_err("TRACE is not supported");
        assert!(
            matches!(&err, NetworkError::RequestError(m) if m.contains("unsupported HTTP method")),
            "{err:?}"
        );
    }

    /// The `localhost` pseudo-domain resolves to loopback, so it is refused
    /// before `fetch` like any other internal target. Reaching `fetch` at all
    /// would fail this test, since these never leave the isolate.
    #[wasm_bindgen_test]
    async fn the_ssrf_gate_refuses_internal_targets_including_the_localhost_pseudo_domain() {
        for url in [
            "http://api.localhost:8080/admin",
            "http://localhost./",
            "http://169.254.169.254/latest/meta-data/",
            "http://metadata.google.internal/computeMetadata/v1/",
        ] {
            match WorkerFetchService::default()
                .do_request(&request("GET", url, None))
                .await
            {
                Err(NetworkError::RequestError(msg)) => assert!(
                    msg.starts_with("SSRF: refusing request to internal/blocked address:"),
                    "{url} was not refused by the SSRF gate: {msg}"
                ),
                other => panic!("expected an SSRF refusal for {url}, got {other:?}"),
            }
        }
    }

    /// The globals a request uses, replaced for one test and put back at its
    /// end: `fetch`, and the timers, because Node's `setTimeout` returns an
    /// object where `worker::Delay` takes a number.
    struct FakeRuntime {
        /// The `AbortSignal` of each `fetch`.
        signals: js_sys::Array,
        /// `{ ms, run, timer }` of each timer: Node's own, which a test need
        /// not wait for ([`Self::time_passes`]).
        timers: js_sys::Array,
        originals: JsValue,
    }

    impl FakeRuntime {
        /// `upstream` is the body of the JS function that answers each `fetch`.
        fn install(upstream: &str) -> Self {
            let signals = js_sys::Array::new();
            let timers = js_sys::Array::new();
            let originals = js_sys::Function::new_with_args(
                "signals, timers, upstream",
                "const { fetch, setTimeout, clearTimeout } = globalThis; \
                 globalThis.fetch = async (request, init) => { \
                     signals.push(init?.signal); \
                     return upstream(); \
                 }; \
                 globalThis.setTimeout = (run, ms) => \
                     timers.push({ ms, run, timer: setTimeout(run, ms) }); \
                 globalThis.clearTimeout = (id) => clearTimeout(timers[id - 1].timer); \
                 return { fetch, setTimeout, clearTimeout };",
            )
            .call3(
                &JsValue::NULL,
                &signals,
                &timers,
                &js_sys::Function::new_no_args(upstream),
            )
            .expect("replace the globals");
            Self {
                signals,
                timers,
                originals,
            }
        }

        /// An upstream whose body arrives in chunks of these sizes, with
        /// `headers` (a JS object).
        fn answering(chunks: &[usize], headers: &str) -> Self {
            Self::install(&format!(
                "const chunks = {chunks:?}; \
                 return new Response( \
                     new ReadableStream({{ \
                         pull(controller) {{ \
                             const size = chunks.shift(); \
                             if (size === undefined) controller.close(); \
                             else controller.enqueue(new Uint8Array(size)); \
                         }}, \
                     }}), \
                     {{ headers: {headers} }}, \
                 );"
            ))
        }

        /// An upstream that never answers.
        fn silent() -> Self {
            Self::install("return new Promise(() => {});")
        }

        /// `script` run over what the service asked of the runtime.
        fn look(&self, script: &str) -> JsValue {
            js_sys::Function::new_with_args("signals, timers", script)
                .call2(&JsValue::NULL, &self.signals, &self.timers)
                .expect("read the record")
        }

        /// How long the service said it would wait, in milliseconds, for each
        /// thing it waited for.
        fn waits(&self) -> Vec<f64> {
            js_sys::Array::from(&self.look("return timers.map(({ ms }) => ms);"))
                .iter()
                .map(|ms| ms.as_f64().expect("a number of milliseconds"))
                .collect()
        }

        /// The latest wait has taken as long as it may.
        fn time_passes(&self) {
            assert!(!self.waits().is_empty(), "no wait has a limit");
            self.look("clearTimeout(timers.length); timers.at(-1).run();");
        }

        /// Whether the service ended its `fetch` early.
        fn aborted(&self) -> bool {
            self.look("return signals[0]?.aborted === true;")
                .is_truthy()
        }
    }

    impl Drop for FakeRuntime {
        fn drop(&mut self) {
            js_sys::Function::new_with_args("originals", "Object.assign(globalThis, originals);")
                .call1(&JsValue::NULL, &self.originals)
                .expect("put the globals back");
        }
    }

    fn get() -> Request {
        request("GET", "https://upstream.example/x", None)
    }

    fn at_most(max_response_bytes: usize) -> NetworkLimits {
        NetworkLimits {
            max_response_bytes,
            ..NetworkLimits::default()
        }
    }

    /// The bytes a streamed body delivered, and what ended it early.
    async fn drain(mut body: OutputStream) -> (usize, Option<String>) {
        let mut received = 0;
        loop {
            match body.next().await.expect("a stream ends with a terminal") {
                StreamEvent::Chunk(chunk) => received += chunk.len(),
                StreamEvent::Complete { .. } => return (received, None),
                StreamEvent::Error(e) => return (received, Some(e.message)),
                other => panic!("not an event of a response body: {other:?}"),
            }
        }
    }

    fn message(err: NetworkError) -> String {
        match err {
            NetworkError::RequestError(message) => message,
            other => panic!("expected a request error, got {other:?}"),
        }
    }

    /// A buffered body may be exactly as large as the configured limit.
    #[wasm_bindgen_test]
    async fn a_buffered_body_is_read_up_to_the_configured_size() {
        let service = make_fetch_network_service();

        let runtime = FakeRuntime::answering(&[400, 400, 200], "{}");
        service.configure(at_most(1000));
        let whole = service.do_request(&get()).await.expect("the whole body");
        assert_eq!(whole.body.len(), 1000);
        assert!(!runtime.aborted(), "a body read to its end is not aborted");
        drop(runtime);

        let runtime = FakeRuntime::answering(&[400, 400, 200], "{}");
        service.configure(at_most(999));
        let err = service
            .do_request(&get())
            .await
            .expect_err("one byte more than the limit");
        assert_eq!(message(err), "response body exceeds cap of 999 bytes");
        assert!(runtime.aborted(), "the rest of the body is not fetched");
    }

    /// A streamed body too: what was within the limit is delivered, and the
    /// stream then ends with an error, never as if it were whole.
    #[wasm_bindgen_test]
    async fn a_streamed_body_is_read_up_to_the_configured_size() {
        let service = make_fetch_network_service();

        let runtime = FakeRuntime::answering(&[400, 400, 200], "{}");
        service.configure(at_most(1000));
        let (_, body) = service.do_request_streaming(&get()).await.expect("a head");
        assert_eq!(drain(body).await, (1000, None));
        assert!(!runtime.aborted(), "a body read to its end is not aborted");
        drop(runtime);

        let runtime = FakeRuntime::answering(&[400, 400, 200], "{}");
        service.configure(at_most(999));
        let (_, body) = service.do_request_streaming(&get()).await.expect("a head");
        assert_eq!(
            drain(body).await,
            (
                800,
                Some("response body exceeds cap of 999 bytes".to_string())
            )
        );
        assert!(runtime.aborted(), "the rest of the body is not fetched");
    }

    /// A response that says itself that it is too large is refused by its
    /// head, buffered and streamed. One without a body may name any length: a
    /// `HEAD` is answered with the length of what a `GET` would return.
    #[wasm_bindgen_test]
    async fn an_advertised_length_over_the_limit_is_refused_by_the_head() {
        let service = make_fetch_network_service();
        service.configure(at_most(1000));

        let runtime = FakeRuntime::answering(&[1001], "{ 'content-length': '1001' }");
        let refused = "response body 1001 bytes exceeds cap of 1000 bytes";
        let err = service.do_request(&get()).await.expect_err("too large");
        assert_eq!(message(err), refused);
        assert!(runtime.aborted(), "the body is not fetched");
        let err = service
            .do_request_streaming(&get())
            .await
            .map(|(head, _)| head)
            .expect_err("too large");
        assert_eq!(message(err), refused);
        drop(runtime);

        let _runtime = FakeRuntime::install(
            "return new Response(null, { headers: { 'content-length': '1001' } });",
        );
        let head = request("HEAD", "https://upstream.example/x", None);
        let response = service.do_request(&head).await.expect("a head only");
        assert_eq!(response.headers["content-length"], ["1001"]);
        assert!(response.body.is_empty());
    }

    /// A body that breaks off is an error, as Workers reports it, and not a
    /// shorter body, whichever way it is read.
    #[wasm_bindgen_test]
    async fn a_body_that_breaks_off_is_an_error() {
        let _runtime = FakeRuntime::install(
            "const chunks = [10, 10]; \
             return new Response(new ReadableStream({ \
                 pull(controller) { \
                     const size = chunks.shift(); \
                     if (size) controller.enqueue(new Uint8Array(size)); \
                     else controller.error(new Error('Network connection lost.')); \
                 }, \
             }));",
        );
        let lost = "reading response body: Error: Network connection lost.";
        let service = make_fetch_network_service();
        let err = service.do_request(&get()).await.expect_err("half a body");
        assert_eq!(message(err), lost);
        let (_, body) = service.do_request_streaming(&get()).await.expect("a head");
        assert_eq!(drain(body).await, (20, Some(lost.to_string())));
    }

    /// New limits are for the requests issued after them.
    #[wasm_bindgen_test]
    async fn a_request_keeps_the_limits_it_started_with() {
        let _runtime = FakeRuntime::answering(&[400, 400, 200], "{}");
        let service = make_fetch_network_service();
        service.configure(at_most(1000));
        let request = get();
        let mut started = pin!(service.do_request(&request));
        assert!(futures::poll!(started.as_mut()).is_pending());

        service.configure(at_most(10));
        let whole = started.await.expect("the whole body, by the old limit");
        assert_eq!(whole.body.len(), 1000);
        let err = service
            .do_request(&request)
            .await
            .expect_err("the next request has the new limit");
        assert_eq!(message(err), "response body exceeds cap of 10 bytes");
    }

    /// Every wait for the upstream has a limit, the defaults without any
    /// setting: 40 s for the response head (`fetch` does not report the
    /// connection, so this is the connect and the read limit together), and 30 s
    /// for each read of the body.
    #[wasm_bindgen_test]
    async fn every_wait_for_the_upstream_has_a_limit() {
        let runtime = FakeRuntime::answering(&[10, 10], "{}");
        let service = make_fetch_network_service();
        let (_, body) = service.do_request_streaming(&get()).await.expect("a head");
        assert_eq!(drain(body).await, (20, None));
        // Two chunks and the end of the body.
        assert_eq!(
            runtime.waits(),
            [40_000.0, 30_000.0, 30_000.0, 30_000.0],
            "the head, then each read"
        );
    }

    /// A head that is not there in time ends the request, and the `fetch`
    /// with it, so the upstream's connection is not held any longer.
    #[wasm_bindgen_test]
    async fn a_head_that_is_late_ends_the_request_and_its_fetch() {
        let runtime = FakeRuntime::silent();
        let service = make_fetch_network_service();
        let request = get();
        let mut waiting = pin!(service.do_request(&request));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        assert_eq!(runtime.waits(), [40_000.0]);
        assert!(!runtime.aborted());

        runtime.time_passes();
        let err = waiting.await.expect_err("no head in time");
        assert_eq!(message(err), "no response within 40s");
        assert!(runtime.aborted());
    }

    /// With a total set for streamed requests, it ends one that still waits for
    /// its head, and one whose body always has more to read, for which no
    /// timer would ever fire.
    #[wasm_bindgen_test]
    async fn a_streamed_request_ends_at_its_total() {
        let service = make_fetch_network_service();
        let configure_total = |total| {
            service.configure(NetworkLimits {
                stream_timeout: Some(total),
                ..NetworkLimits::default()
            });
        };

        let runtime = FakeRuntime::silent();
        configure_total(Duration::from_secs(5));
        let request = get();
        let mut waiting = pin!(service.do_request_streaming(&request));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        runtime.time_passes();
        let err = waiting
            .await
            .map(|(head, _)| head)
            .expect_err("no head in time");
        assert_eq!(message(err), "response not complete within 5s");
        assert!(runtime.aborted());
        drop(runtime);

        let runtime = FakeRuntime::install(
            "let chunks = 300000; \
             return new Response(new ReadableStream({ \
                 pull(controller) { \
                     if (chunks-- > 0) controller.enqueue(new Uint8Array(1)); \
                     else controller.close(); \
                 }, \
             }));",
        );
        configure_total(Duration::from_millis(200));
        let (_, body) = service.do_request_streaming(&get()).await.expect("a head");
        let (_, ended) = drain(body).await;
        assert_eq!(ended.as_deref(), Some("response not complete within 200ms"));
        assert!(runtime.aborted());
    }

    /// The network handler drops a buffered request that has taken its total,
    /// `request_timeout`, 30 s by default. That ends the `fetch` too.
    #[wasm_bindgen_test]
    async fn a_request_dropped_at_its_total_ends_its_fetch() {
        let runtime = FakeRuntime::silent();
        let service = make_fetch_network_service();
        {
            let request = get();
            let mut waiting = pin!(service.do_request(&request));
            assert!(futures::poll!(waiting.as_mut()).is_pending());
            let mut deadline = pin!(service.buffered_deadline());
            assert!(futures::poll!(deadline.as_mut()).is_pending());
            assert_eq!(runtime.waits().last(), Some(&30_000.0));

            runtime.time_passes();
            deadline.await;
            assert!(!runtime.aborted());
        }
        assert!(runtime.aborted());
    }

    /// `setTimeout` counts milliseconds in 32 bits. A limit that does not fit
    /// is as long as a timer can be, not a timer that fires at once.
    #[wasm_bindgen_test]
    async fn a_limit_longer_than_any_timer_is_the_longest_timer() {
        let runtime = FakeRuntime::silent();
        let service = make_fetch_network_service();
        let forever = Duration::from_secs(u64::MAX);
        service.configure(NetworkLimits {
            connect_timeout: forever,
            read_timeout: forever,
            request_timeout: forever,
            ..NetworkLimits::default()
        });
        let request = get();
        let mut waiting = pin!(service.do_request(&request));
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        let mut deadline = pin!(service.buffered_deadline());
        assert!(futures::poll!(deadline.as_mut()).is_pending());
        assert_eq!(runtime.waits(), [f64::from(i32::MAX), f64::from(i32::MAX)]);
    }
}
