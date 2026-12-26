//! The functions of `js/bridge.js`, as Rust calls them.
//!
//! **An import takes bytes as a [`Uint8Array`], never as `&[u8]`.** The caller
//! makes it with `Uint8Array::from(bytes)`: a copy that has its buffer to
//! itself. A slice would reach JavaScript as a view into the program's memory,
//! and that is not enough, for two reasons:
//!
//! - The memory can grow while the function waits, because another request
//!   needs more. The view is empty from then on, and Chromium and Firefox
//!   write no bytes and report no error.
//! - Into a file, WebKit (Safari) writes the whole buffer behind a view, not
//!   the part that the view shows.

use js_sys::Uint8Array;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/js/bridge.js")]
extern "C" {
    // ─── Database (sql.js) ────────────────────────────────────────────────────

    /// Load sql.js WASM and open the database stored in OPFS, or an empty one
    /// on a first run. Sets PRAGMA foreign_keys=ON. Opening has five
    /// outcomes (`dbInit` in `js/bridge.js` states them in full):
    /// - no file (`getFileHandle` rejects with `NotFoundError`), or an empty
    ///   one, and none was ever saved here: a first run. The database opens
    ///   empty, and is saved at once;
    /// - the same, and an erase of the app's data was cut short: what it left
    ///   is removed, and the start goes on as a first run;
    /// - the same, and one was saved before: rejects with an `Error` named
    ///   `DatabaseMissing`, and leaves no database open;
    /// - any other failure before the bytes reach sql.js (sql.js not loading,
    ///   OPFS unavailable, the file unreadable): rejects with an `Error` named
    ///   `DatabaseUnreadable` whose `cause` is the original, and leaves no
    ///   database open, so no flush can write over the file;
    /// - bytes that are not a database: opens, and the first statement that
    ///   reads the schema fails with SQLite's own error.
    #[wasm_bindgen(catch)]
    pub async fn dbInit() -> Result<JsValue, JsValue>;

    /// Execute SQL that modifies data (INSERT/UPDATE/DELETE/DDL).
    /// `params` is a structured JS array of bind values — build via
    /// `db_codec::params_to_js`/`empty_params`, not a JSON string. Returns
    /// the rows-modified count. Throws on SQL error. Does NOT flush to
    /// OPFS — see `BrowserDatabaseService::with_flush` in `database.rs` for
    /// the coalesced-flush durability contract.
    #[wasm_bindgen(catch, js_name = dbExecRaw)]
    pub fn db_exec_raw(sql: &str, params: JsValue) -> Result<f64, JsValue>;

    /// Execute a SELECT SQL query. `params` as above.
    /// Returns sql.js's `{ columns, values }` (column names in `SELECT`
    /// order, positional rows) as a JS object — NOT a JSON string. Decode
    /// with `db_codec::ordered_rows_from_js` (`serde_wasm_bindgen`), then
    /// turn each row into a `Record` with the shared
    /// `wafer_core::interfaces::database::codec::record_from_columns`.
    #[wasm_bindgen(catch, js_name = dbQueryRaw)]
    pub fn db_query_raw(sql: &str, params: JsValue) -> Result<JsValue, JsValue>;

    /// Export the sql.js DB to OPFS at `impresspress.db`. Rejects on an OPFS
    /// write failure (e.g. `QuotaExceededError`).
    #[wasm_bindgen(catch)]
    pub async fn dbFlush() -> Result<JsValue, JsValue>;

    // ─── Storage (OPFS) ───────────────────────────────────────────────────────

    /// Write file + metadata to OPFS.
    #[wasm_bindgen(catch, js_name = storagePut)]
    pub async fn storage_put(
        folder: &str,
        key: &str,
        data: Uint8Array,
        content_type: &str,
    ) -> Result<JsValue, JsValue>;

    /// Read file + metadata from OPFS.
    /// Returns a plain JS object `{ data: Uint8Array, meta: { content_type,
    /// size } }` — NOT a JSON string. Decode directly with
    /// `serde_wasm_bindgen::from_value` (`data` deserializes straight into a
    /// `Vec<u8>` from the real `Uint8Array`, matching `network.rs`'s
    /// `FetchResponse.body` pattern). Rejects with a `NotFoundError`
    /// `DOMException` if the folder or key doesn't exist.
    #[wasm_bindgen(catch, js_name = storageGet)]
    pub async fn storage_get(folder: &str, key: &str) -> Result<JsValue, JsValue>;

    /// Streaming counterpart of [`storage_get`]: resolves
    /// `{ stream_id: string, meta: { content_type, size } }`, the metadata
    /// eagerly and the body as a registered byte reader to be drained with
    /// [`reader_next_chunk`]. Rejects with a `NotFoundError` `DOMException`
    /// like `storageGet`.
    ///
    /// A returned `stream_id` MUST be drained to `null` or released with
    /// [`reader_cancel`] — an abandoned one holds an OPFS file handle for the
    /// life of the Service Worker.
    #[wasm_bindgen(catch, js_name = storageGetStream)]
    pub async fn storage_get_stream(folder: &str, key: &str) -> Result<JsValue, JsValue>;

    /// Open `folder/key` for a chunked write; resolves the writer id the
    /// three calls below take. Until [`storage_put_stream_finish`] an object
    /// that was there is read as it was, and a new one as an empty file.
    ///
    /// In Chromium and Firefox the file cannot be removed while the writer is
    /// open, so every path out of a started write must reach `finish` or
    /// [`storage_put_stream_abort`].
    #[wasm_bindgen(catch, js_name = storagePutStreamStart)]
    pub async fn storage_put_stream_start(folder: &str, key: &str) -> Result<JsValue, JsValue>;

    /// Append one chunk to a chunked write. Rejects on an unknown id rather
    /// than dropping the bytes.
    #[wasm_bindgen(catch, js_name = storagePutStreamChunk)]
    pub async fn storage_put_stream_chunk(id: &str, chunk: Uint8Array) -> Result<JsValue, JsValue>;

    /// Close a chunked write and write its metadata sidecar, with the size
    /// counted from the chunks that actually arrived.
    #[wasm_bindgen(catch, js_name = storagePutStreamFinish)]
    pub async fn storage_put_stream_finish(
        id: &str,
        content_type: &str,
    ) -> Result<JsValue, JsValue>;

    /// Abandon a chunked write, letting go of the file. Idempotent and never
    /// rejects, so an error path can call it without masking its own error.
    #[wasm_bindgen(js_name = storagePutStreamAbort)]
    pub async fn storage_put_stream_abort(id: &str);

    /// Pull the next chunk of a registered byte stream (from
    /// [`storage_get_stream`] or [`http_fetch_stream`]). Resolves `null` at
    /// end of stream — the ONLY end signal — and rejects on an unknown id,
    /// which is a bookkeeping bug rather than a finished stream.
    #[wasm_bindgen(catch, js_name = readerNextChunk)]
    pub async fn reader_next_chunk(id: &str) -> Result<JsValue, JsValue>;

    /// Release a registered byte stream that will not be drained. Idempotent
    /// and never rejects.
    #[wasm_bindgen(js_name = readerCancel)]
    pub async fn reader_cancel(id: &str);

    /// Delete file + metadata from OPFS. Rejects with a `NotFoundError`
    /// `DOMException` if the folder or key doesn't exist.
    #[wasm_bindgen(catch, js_name = storageDelete)]
    pub async fn storage_delete(folder: &str, key: &str) -> Result<JsValue, JsValue>;

    /// List files in a folder matching a prefix, with pagination.
    /// Returns a plain JS object `{ keys: string[], sizes: number[], total:
    /// number }` — NOT a JSON string. `sizes[i]` is the byte size of
    /// `keys[i]`; `total` is the full matching-entry count, not the page
    /// length. Decode with `serde_wasm_bindgen::from_value`. Rejects with a
    /// `NotFoundError` `DOMException` if the folder doesn't exist.
    #[wasm_bindgen(catch, js_name = storageList)]
    pub async fn storage_list(
        folder: &str,
        prefix: &str,
        limit: u32,
        offset: u32,
    ) -> Result<JsValue, JsValue>;

    /// Remove the swap files Chromium left beside our files when it ended in
    /// the middle of a write. One in use stays.
    #[wasm_bindgen(catch, js_name = removeLeftSwapFiles)]
    pub async fn remove_left_swap_files() -> Result<JsValue, JsValue>;

    /// Create an OPFS directory under the storage root.
    #[wasm_bindgen(catch, js_name = storageCreateFolder)]
    pub async fn storage_create_folder(name: &str) -> Result<JsValue, JsValue>;

    /// Remove an OPFS directory recursively. Rejects with a `NotFoundError`
    /// `DOMException` if the folder doesn't exist.
    #[wasm_bindgen(catch, js_name = storageDeleteFolder)]
    pub async fn storage_delete_folder(name: &str) -> Result<JsValue, JsValue>;

    /// List top-level storage directories.
    /// Returns a plain JS array of folder name strings — NOT a JSON string.
    /// Decode with `serde_wasm_bindgen::from_value`.
    #[wasm_bindgen(catch, js_name = storageListFolders)]
    pub async fn storage_list_folders() -> Result<JsValue, JsValue>;

    // ─── Cookies (read from SW via CookieStore API) ──────────────────────────

    /// Read all cookies via `self.cookieStore.getAll()` and return them
    /// formatted as a `Cookie` header value (e.g., `auth_token=xyz; foo=bar`).
    /// Empty string if CookieStore isn't available or no cookies exist.
    ///
    /// Workaround for the SW spec filtering the `Cookie` header out of
    /// `FetchEvent.request.headers`. See `bridge.js::readCookieHeader`.
    #[wasm_bindgen(js_name = readCookieHeader)]
    pub async fn read_cookie_header() -> JsValue;

    // ─── Network (fetch) ──────────────────────────────────────────────────────

    /// Execute an HTTP fetch request.
    /// `headers_json` is a JSON object of header key/value pairs.
    /// `body` is the request body bytes (empty for no body).
    /// `max_response_bytes` caps the response body: an advertised
    /// `Content-Length` above it is refused before a byte is read, and the
    /// running total is checked per chunk for a response that advertises
    /// nothing. Passed in rather than hardcoded on the JS side so
    /// `impresspress_core::streaming::MAX_NETWORK_RESPONSE_BYTES` stays the
    /// single definition.
    /// Returns a plain JS object
    /// `{ status, headers: [[name, value], ...], body: Uint8Array }` —
    /// NOT a JSON string, and headers are an array of PAIRS so a repeated
    /// name (`Set-Cookie`) keeps every value. Decode directly with
    /// `serde_wasm_bindgen::from_value`.
    /// Rejects on a transport-level failure (network error, CORS, invalid
    /// URL, over-cap body) — the `fetch()` call itself throwing, not an HTTP
    /// error status (those resolve normally with `status` set).
    #[wasm_bindgen(catch, js_name = httpFetch)]
    pub async fn http_fetch(
        method: &str,
        url: &str,
        headers_json: &str,
        body: Uint8Array,
        max_response_bytes: f64,
    ) -> Result<JsValue, JsValue>;

    /// Streaming counterpart of [`http_fetch`]: resolves
    /// `{ status, headers: [[name, value], ...], stream_id: string | null }`
    /// — the head eagerly, the body as a registered byte reader to be drained
    /// with [`reader_next_chunk`]. `stream_id` is `null` for a bodyless
    /// response (204, `HEAD`).
    ///
    /// Issued with the same `init` as `httpFetch` (`redirect: 'error'`
    /// included; `bridge.js`'s `fetchInit` builds both). No byte cap
    /// argument: on a streamed response the cap is a running total the Rust
    /// consumer keeps, because it is the side that decides what to do with
    /// the bytes already delivered.
    ///
    /// A returned `stream_id` MUST be drained to `null` or released with
    /// [`reader_cancel`].
    #[wasm_bindgen(catch, js_name = httpFetchStream)]
    pub async fn http_fetch_stream(
        method: &str,
        url: &str,
        headers_json: &str,
        body: Uint8Array,
    ) -> Result<JsValue, JsValue>;

    // ─── Asset loader bridge (SW → main thread) ───────────────────────────────

    /// Load an external asset by id. Returns a Promise that resolves to an
    /// `AssetLoadStatus`-shaped JS object: `{ status: "ready" | "failed",
    /// error?: string }`.
    ///
    /// Called from `SwAssetLoader::load`. The id is the block's manifest
    /// asset id; `manifest_json` is a serialised `ExternalAsset` (`{id,
    /// loader, version, url, sha256}`) — the JS side does the actual fetch +
    /// sha256 verification + named-loader init by postMessaging the main
    /// thread (only place where `fetch`, `crypto.subtle`, and JS-level
    /// loaders like ffmpeg.wasm are reachable).
    #[wasm_bindgen(catch, js_name = loadAsset)]
    pub async fn load_asset(asset_id: &str, manifest_json: &str) -> Result<JsValue, JsValue>;

    // ─── LLM bridge ───────────────────────────────────────────────────────────

    /// Unload the engine on the page.
    #[wasm_bindgen(js_name = llmUnloadEngine, catch)]
    pub async fn llm_unload_engine(model_id: &str) -> Result<JsValue, JsValue>;

    /// Start a streaming chat completion on the page that holds `model_id`.
    /// Returns the stream id as a JS string.
    #[wasm_bindgen(js_name = llmChatStream, catch)]
    pub async fn llm_chat_stream(model_id: &str, body_json: &str) -> Result<JsValue, JsValue>;

    /// Pull the next frame from an LLM chat stream.
    /// Frame JSON: `{kind:'chunk', payload:<openai chunk json>}` |
    ///             `{kind:'done'}` | `{kind:'error', payload:<string>}`.
    #[wasm_bindgen(js_name = llmNextStreamFrame, catch)]
    pub async fn llm_next_stream_frame(stream_id: &str) -> Result<JsValue, JsValue>;

    /// Cancel an in-flight stream.
    #[wasm_bindgen(js_name = llmCancelStream, catch)]
    pub async fn llm_cancel_stream(stream_id: &str) -> Result<JsValue, JsValue>;

    // ─── Image bridge ─────────────────────────────────────────────────────────

    /// Load the page-side T2I engine for `model_id`. One-shot — resolves when
    /// the model is fully loaded onto the WebGPU device.
    #[wasm_bindgen(js_name = imageLoadEngine, catch)]
    pub async fn image_load_engine(model_id: &str) -> Result<JsValue, JsValue>;

    /// Unload `model_id` from the page that holds it (a no-op when none does).
    #[wasm_bindgen(js_name = imageUnloadEngine, catch)]
    pub async fn image_unload_engine(model_id: &str) -> Result<JsValue, JsValue>;

    /// Start an image generation on the page that holds `model_id`. Returns
    /// the request id as a JS string. Pump frames with `imageNextFrame`.
    #[wasm_bindgen(js_name = imageStartGenerate, catch)]
    pub async fn image_start_generate(model_id: &str, body_json: &str) -> Result<JsValue, JsValue>;

    /// Pull the next frame from an image generation. Frame JSON:
    ///   `{kind:'progress', payload:{stage, bytes_downloaded?, bytes_total?}}` |
    ///   `{kind:'done', payload:{data:<base64>, mime_type}}` |
    ///   `{kind:'error', payload:<string>}`.
    #[wasm_bindgen(js_name = imageNextFrame, catch)]
    pub async fn image_next_frame(request_id: &str) -> Result<JsValue, JsValue>;

    /// Cancel an in-flight generation.
    #[wasm_bindgen(js_name = imageCancelStream, catch)]
    pub async fn image_cancel_stream(request_id: &str) -> Result<JsValue, JsValue>;

    // ─── Embed bridge ─────────────────────────────────────────────────────────

    /// Embed `texts` using the page-resident Transformers.js pipeline for
    /// `model_id`. Resolves to a JSON string `{"vectors":[[...]],"dims":<n>}`.
    #[wasm_bindgen(catch, js_name = embedRun)]
    pub async fn embed_run(model_id: &str, texts_json: &str) -> Result<JsValue, JsValue>;

    /// Eagerly load the pipeline for `model_id`. Optional — `embedRun` will
    /// lazy-load if needed.
    #[wasm_bindgen(catch, js_name = embedCreatePipeline)]
    pub async fn embed_create_pipeline(model_id: &str) -> Result<JsValue, JsValue>;

    /// Free the page-resident pipeline for `model_id`. Optional.
    #[wasm_bindgen(catch, js_name = embedUnload)]
    pub async fn embed_unload(model_id: &str) -> Result<JsValue, JsValue>;
}

// ─── Rejection helpers ──────────────────────────────────────────────────────
//
// Shared by every call site that awaits one of the `#[wasm_bindgen(catch)]`
// externs above: turn a rejected `JsValue` (an `Error`, a `DOMException`, or
// an arbitrary thrown value) into something a typed Rust error can carry,
// without losing the distinction JS uses to signal specific failure kinds
// (a `DOMException`'s `.name`, e.g. `"NotFoundError"`, `"QuotaExceededError"`).

/// Human-readable message for a rejected `JsValue`. Prefers `.message`
/// (present on `Error`/`DOMException`); falls back to the value itself if
/// it's a bare string, then to its `Debug` representation.
pub fn describe(err: &JsValue) -> String {
    if let Ok(msg) = js_sys::Reflect::get(err, &JsValue::from_str("message")) {
        if let Some(s) = msg.as_string() {
            if !s.is_empty() {
                return s;
            }
        }
    }
    if let Some(s) = err.as_string() {
        return s;
    }
    format!("{err:?}")
}

/// The `code` bridge.js gives every refusal of a page-side engine request
/// (`ENGINE_UNAVAILABLE` in `js/bridge.js`): no open page runs the engine,
/// none holds the model, the page running the request went away, or that
/// page's engine refused it itself (its library, runtime or model could not
/// load there). Its message is written for the caller.
pub const ENGINE_UNAVAILABLE: &str = "engine-unavailable";

/// The caller-facing message of an engine refusal (a rejection whose `code`
/// is [`ENGINE_UNAVAILABLE`]), or `None` for any other rejection. The LLM,
/// image and embedding bridges turn it into their service's
/// `EngineUnavailable`, which `wafer-core`'s service handlers return as
/// `Unavailable` carrying it as written, which the vector routes and the
/// chat routes (`/b/llm/api/chat` and its `/stream`) answer as a 503.
pub fn engine_unavailable(err: &JsValue) -> Option<String> {
    let code = js_sys::Reflect::get(err, &JsValue::from_str("code")).ok()?;
    (code.as_string().as_deref() == Some(ENGINE_UNAVAILABLE)).then(|| describe(err))
}

/// The `.name` property of a rejected `JsValue`, if present. `DOMException`
/// sets this to a well-known string — callers match on it to map specific
/// rejection kinds (e.g. `"NotFoundError"`) to typed Rust errors instead of
/// collapsing every failure into a generic `Internal`/`Other` variant.
pub fn error_name(err: &JsValue) -> Option<String> {
    js_sys::Reflect::get(err, &JsValue::from_str("name"))
        .ok()
        .and_then(|v| v.as_string())
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use js_sys::{Object, Reflect};
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    /// The rule for bytes at the top of this file, for the next import too.
    #[wasm_bindgen_test]
    fn no_import_takes_a_view_of_memory() {
        let (_, imports) = include_str!("bridge.rs")
            .split_once("extern \"C\" {")
            .expect("the block of imports");
        let (imports, _) = imports.split_once("\n}").expect("the end of the block");
        let code: String = imports
            .split_inclusive('\n')
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect();
        let signatures: Vec<&str> = code
            .split("fn ")
            .skip(1)
            .filter_map(|import| import.split(';').next())
            .collect();
        assert!(!signatures.is_empty());
        for signature in signatures {
            assert!(!signature.contains('['), "{signature}");
        }
    }

    #[wasm_bindgen_test]
    fn describe_prefers_message_over_bare_string_fallback() {
        let obj = Object::new();
        Reflect::set(
            &obj,
            &JsValue::from_str("name"),
            &JsValue::from_str("NotFoundError"),
        )
        .unwrap();
        Reflect::set(
            &obj,
            &JsValue::from_str("message"),
            &JsValue::from_str("no such file"),
        )
        .unwrap();
        let val: JsValue = obj.into();

        assert_eq!(describe(&val), "no such file");
        assert_eq!(error_name(&val).as_deref(), Some("NotFoundError"));
    }

    #[wasm_bindgen_test]
    fn describe_falls_back_to_bare_string_when_no_message() {
        let val = JsValue::from_str("plain rejection reason");
        assert_eq!(describe(&val), "plain rejection reason");
        assert_eq!(error_name(&val), None);
    }

    #[wasm_bindgen_test]
    fn describe_falls_back_to_debug_repr_for_valueless_object() {
        // An object with neither `.message` nor being a string itself —
        // `describe` must not panic, it degrades to the Debug repr.
        let obj = Object::new();
        let val: JsValue = obj.into();
        // Just assert it doesn't panic and returns something non-empty.
        assert!(!describe(&val).is_empty());
        assert_eq!(error_name(&val), None);
    }

    #[wasm_bindgen_test]
    fn error_name_none_when_name_is_not_a_string() {
        let obj = Object::new();
        Reflect::set(&obj, &JsValue::from_str("name"), &JsValue::from_f64(1.0)).unwrap();
        let val: JsValue = obj.into();
        assert_eq!(error_name(&val), None);
    }

    /// A worker with no open window: what bridge.js's engine host sees when
    /// every tab of the app is closed. Installed as the global `self`, which
    /// is where bridge.js asks for its clients.
    fn worker_with_no_windows() {
        let clients = Object::new();
        let match_all = js_sys::Function::new_no_args("return Promise.resolve([]);");
        Reflect::set(&clients, &JsValue::from_str("matchAll"), &match_all).unwrap();
        let worker = Object::new();
        Reflect::set(&worker, &JsValue::from_str("clients"), &clients).unwrap();
        Reflect::set(&js_sys::global(), &JsValue::from_str("self"), &worker).unwrap();
    }

    /// bridge.js's refusal of an engine request arrives in each service's
    /// typed `EngineUnavailable`, carrying the caller-facing message — not a
    /// backend/internal fault wrapping the JS error's debug text.
    #[wasm_bindgen_test]
    async fn an_engine_refusal_is_engine_unavailable_in_every_bridge() {
        use wafer_core::interfaces::{
            image::service::ImageError, llm::service::LlmError, vector::service::VectorError,
        };
        worker_with_no_windows();

        match crate::vector::embedding_bridge::run("multilingual-e5-small", &["x".into()]).await {
            Err(VectorError::EngineUnavailable(message)) => assert_eq!(
                message,
                "no open page runs the embedding engine — open the app in a tab and try again"
            ),
            other => panic!("embedding: {other:?}"),
        }
        match crate::llm::bridge::start_chat_stream("m", "{}").await {
            Err(LlmError::EngineUnavailable(message)) => assert_eq!(
                message,
                "no open page runs the LLM engine — open the app in a tab and try again"
            ),
            other => panic!("llm: {:?}", other.map(|_| ())),
        }
        match crate::image::bridge::load_engine("janus-pro-1b").await {
            Err(ImageError::EngineUnavailable(message)) => assert_eq!(
                message,
                "no open page runs the image engine — open the app in a tab and try again"
            ),
            other => panic!("image: {other:?}"),
        }
        Reflect::delete_property(&js_sys::global(), &JsValue::from_str("self")).unwrap();
    }

    /// Any other rejection stays what it was: not a refusal, so not
    /// `EngineUnavailable`.
    #[wasm_bindgen_test]
    fn only_the_engine_unavailable_code_is_a_refusal() {
        let refused: JsValue = js_sys::Error::new("closed").into();
        Reflect::set(
            &refused,
            &JsValue::from_str("code"),
            &JsValue::from_str(ENGINE_UNAVAILABLE),
        )
        .unwrap();
        assert_eq!(engine_unavailable(&refused).as_deref(), Some("closed"));

        let other: JsValue = js_sys::Error::new("boom").into();
        assert_eq!(engine_unavailable(&other), None);
        Reflect::set(
            &other,
            &JsValue::from_str("code"),
            &JsValue::from_str("EPIPE"),
        )
        .unwrap();
        assert_eq!(engine_unavailable(&other), None);
    }
}
