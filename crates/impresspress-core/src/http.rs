//! HTTP response construction for the streaming block protocol.
//!
//! The response sugar — `ResponseBuilder`, `ok_json`/`ok_empty`, and the
//! `err_*` constructors — is the canonical implementation in
//! [`wafer_block::response`] (the producer half of the cross-repo
//! response-sugar finding). This module re-exports it so impresspress keeps a
//! single import path (`crate::http::*`) without carrying a behaviourally
//! identical local copy (a local copy of an upstream surface is a shim).
//!
//! The impresspress-specific additions are [`redirect`], a thin convenience over
//! [`ResponseBuilder`] for the redirect response shape (status + `Location` +
//! empty `text/plain` body) used by page handlers, [`err_unavailable`],
//! the `503` constructor `wafer_block::response` does not (yet) carry, and
//! [`err_unauthenticated`], the `401` for a request with no identity, which
//! carries the [`WWW_AUTHENTICATE`] challenge. [`json_request`] decodes a
//! JSON request body only when the request says it is one, and
//! [`err_unsupported_media_type`] is the `415` it answers otherwise.
//! [`err_payload_too_large`] is the `413` of a body over a limit.

pub use wafer_block::{
    err_bad_request, err_conflict, err_forbidden, err_internal, err_internal_no_cause,
    err_not_found, err_unauthorized, ok_empty, ok_json, ResponseBuilder,
};
use wafer_run::{ErrorCode, InputStream, Message, MetaEntry, OutputStream, WaferError};

/// The `WWW-Authenticate` challenge [`err_unauthenticated`] carries
/// (RFC 9110 §11.6.1): the two schemes the request pipeline accepts in
/// `Authorization` — an access token (`Bearer`, RFC 6750) and an API key
/// (`ApiKey`).
pub const WWW_AUTHENTICATE: &str = r#"Bearer realm="impresspress", ApiKey realm="impresspress""#;

/// `401` — the request has no identity: it carried no credential, or one
/// that did not verify (malformed, expired, signed out, issued before a
/// password change or a disable, an API key that matches no live row).
/// `pipeline::handle_request` treats all of those as anonymous, so by the
/// time a route checks `msg.user_id()` they are the same answer.
///
/// Every JSON refusal for an empty `msg.user_id()` answers with this: the
/// router's gate for an API caller and each handler's own check behind it.
/// (The user portal's two htmx buttons, sessions revoke and provider unlink,
/// answer `text/plain` for the swap and set [`WWW_AUTHENTICATE`] themselves.)
/// It carries the [`WWW_AUTHENTICATE`] challenge RFC 9110 §15.5.2 requires
/// on a `401`, and the detail code `not_authenticated`
/// ([`crate::blocks::errors::ErrorCode::NotAuthenticated`]).
///
/// It is for a missing identity only. A `401` about a credential that is not
/// an `Authorization` scheme — a wrong password at login, a bootstrap token,
/// a refresh token, a webhook signature — is answered by its own handler
/// without the challenge. A caller that IS identified but may not do this is
/// a `403` ([`err_forbidden`]); a credential the server could not check (its
/// database read failed) is neither, and keeps the status
/// `blocks::auth::credential_check_failed` gives it.
pub fn err_unauthenticated(message: &str) -> OutputStream {
    let mut error = WaferError::new(ErrorCode::Unauthenticated, message)
        .with_detail_code(crate::blocks::errors::ErrorCode::NotAuthenticated.as_str());
    error.meta.push(MetaEntry {
        key: format!(
            "{}WWW-Authenticate",
            wafer_block::meta::META_RESP_HEADER_PREFIX
        ),
        value: WWW_AUTHENTICATE.to_string(),
    });
    OutputStream::error(error)
}

/// The row, or the 404 its absence turns into.
///
/// The `Option` half of [`crate::blocks::crud::db_error`]'s sentence: a repo
/// function that returns `Result<Option<T>, WaferError>` splits "the call
/// failed" from "there is no such row", and this is the second half —
/// `db_error` on the `Result`, `require_row` on the `Option`:
///
/// ```ignore
/// let doc = require_row(
///     documents::get(ctx, id).await.map_err(|e| db_error(e, "Document not found", "Database error"))?,
///     "Document not found",
/// )?;
/// ```
///
/// `not_found` is the whole message, not a noun: the route knows what it was
/// looking for and this function does not. It lives here rather than in
/// `crud.rs` because it turns an `Option` into a response and has nothing to
/// do with the generic-table helpers.
pub fn require_row<T>(row: Option<T>, not_found: &str) -> Result<T, OutputStream> {
    row.ok_or_else(|| err_not_found(not_found))
}

/// `503` — a capability that is not configured is unavailable, not broken.
///
/// The sibling of the `err_*` constructors re-exported above, which
/// `wafer_block::response` has no 503 for. Reach for it when the request
/// arrived at a handler that works, on a deployment that is fine, but the
/// capability behind it is switched off — no keys set, no backend registered.
/// `500` claims this deployment failed; `503` says it did not and this one
/// feature is not turned on, which is the honest answer for the operator
/// reading logs and for the human caller. When the deployment really is
/// broken, `err_internal`/`err_internal_no_cause` remain the right answers.
///
/// The two PUBLIC Stripe endpoints — `POST /b/products/checkout` and
/// `POST /b/products/webhooks` — are the case that motivated it: both are
/// reachable on a default install where no Stripe keys are set, which is how
/// the 2026-09-10 live run recorded them as 500s.
///
/// It does NOT stop Stripe redelivering: Stripe retries on ANY non-2xx, 503
/// included, and no `Retry-After` is set here. The gain is an accurate
/// status, not fewer retries — an earlier version of this comment claimed
/// otherwise and was wrong.
pub fn err_unavailable(message: &str) -> OutputStream {
    OutputStream::error(WaferError::new(ErrorCode::Unavailable, message.to_string()))
}

/// `415` — the request body is not in a media type this route accepts.
///
/// An `InvalidArgument` error whose status is overridden to 415, the way
/// [`err_payload_too_large`] overrides its 413: no `ErrorCode` maps to 415,
/// and a bare 400 would tell the client its JSON was malformed when the
/// problem is that it did not say it was sending JSON.
pub fn err_unsupported_media_type(message: &str) -> OutputStream {
    err_with_status(ErrorCode::InvalidArgument, 415, message)
}

/// `413` — the request body is larger than this route takes.
///
/// A `ResourceExhausted` error whose status is overridden to 413: no
/// `ErrorCode` maps to 413, and the code's own 429 would tell the client to
/// send the same body again later.
pub fn err_payload_too_large(message: &str) -> OutputStream {
    err_with_status(ErrorCode::ResourceExhausted, 413, message)
}

/// `507` — there is no room to store what the request carries.
///
/// An `Internal` error whose status is overridden to 507: no `ErrorCode` maps
/// to it.
pub fn err_insufficient_storage(message: &str) -> OutputStream {
    err_with_status(ErrorCode::Internal, 507, message)
}

/// An error answered with `status` instead of the one its code maps to.
fn err_with_status(code: ErrorCode, status: u16, message: &str) -> OutputStream {
    let mut error = WaferError::new(code, message);
    error.meta.push(MetaEntry {
        key: wafer_run::META_RESP_STATUS.to_string(),
        value: status.to_string(),
    });
    OutputStream::error(error)
}

/// Whether `content_type` (a raw `Content-Type` header value) is
/// `media_type`, parameters such as `; charset=utf-8` allowed.
pub(crate) fn is_media_type(content_type: &str, media_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|sent| sent.trim().eq_ignore_ascii_case(media_type))
}

/// Decode `input` as a JSON `T`, but only when the request declares
/// `Content-Type: application/json`.
///
/// Anything else is the [`err_unsupported_media_type`] 415, before the body
/// is read; a body that does not decode is a 400 naming the decode error.
///
/// The media-type check is what keeps a cross-site HTML form from posting to
/// a JSON route at all: a `<form>` can send only `text/plain`,
/// `application/x-www-form-urlencoded` or `multipart/form-data`, and a
/// `text/plain` body such as `{"email":…,"password":…,"x":"="}` is still
/// valid JSON. (A cross-site `fetch` that sets `application/json` needs a
/// CORS preflight first.) The session-issuing
/// routes (login, signup, refresh) decode through this as defence in depth
/// behind `crate::csrf::SessionIssuance`.
pub async fn json_request<T: serde::de::DeserializeOwned>(
    msg: &Message,
    input: InputStream,
) -> Result<T, OutputStream> {
    if !is_media_type(msg.header("content-type"), "application/json") {
        return Err(err_unsupported_media_type(
            "Content-Type must be application/json",
        ));
    }
    let raw = input
        .collect_to_bytes()
        .await
        .map_err(OutputStream::error)?;
    serde_json::from_slice(&raw).map_err(|e| err_bad_request(&format!("Invalid body: {e}")))
}

/// Build a redirect `OutputStream` with the given status (302, 303, …) and
/// `Location` header. Single source of truth for the redirect response shape
/// (status + `Location` + empty `text/plain` body) used by page handlers.
pub fn redirect(status: u16, location: &str) -> OutputStream {
    ResponseBuilder::new()
        .status(status)
        .set_header("Location", location)
        .body(Vec::new(), "text/plain")
}

/// Whether `path` is safe to plug into a `Location:` header or an `<a href>`
/// without enabling an open redirect.
///
/// [SEC-033] The login and signup pages take the address to go on to from
/// their caller. Without a tight check, an attacker can craft links like
/// `?redirect=//evil.com` or `?redirect=/\evil.com` that some browsers and
/// proxies route to a foreign origin. This is the one check: those pages, and
/// the configured landing page after a sign-in, refuse what fails it, and
/// [`crate::ui::unauthenticated_response`], which writes such an address, asks
/// it what they will accept.
///
/// Reject rules (case-insensitive for the percent-encoded forms):
/// - Doesn't start with `/`
/// - Starts with `//` (protocol-relative URL)
/// - Starts with `/\` (Windows protocol-relative — IE/Edge historically)
/// - Contains a backslash anywhere
/// - Contains `\r`, `\n`, `\t`, or any other ASCII control char
/// - Contains `%2F%2F` (encoded `//`) or `%5C` (encoded `\`)
/// - Contains a character outside ASCII: the value is sent as a `Location`
///   header, which carries ASCII only (a browser sends such a path
///   percent-encoded)
pub fn is_safe_local_redirect(path: &str) -> bool {
    // Must start with a single slash.
    if !path.starts_with('/') {
        return false;
    }
    // Reject `//foo` (protocol-relative) and `/\foo` (legacy IE protocol-relative).
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && (bytes[1] == b'/' || bytes[1] == b'\\') {
        return false;
    }
    // Reject any backslash, control character or non-ASCII character
    // anywhere.
    if path
        .chars()
        .any(|c| c == '\\' || !c.is_ascii() || (c.is_control() && c != ' '))
    {
        return false;
    }
    // Reject URL-encoded forms that decode to the above.
    // Match case-insensitively so `%2f%2F`, `%5c`, etc. all fail.
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f%2f") || lower.contains("%5c") {
        return false;
    }
    true
}

/// Conditional GET (`If-None-Match` → `304 Not Modified`).
///
/// Two routes serve fixed content at a STABLE url — no query string or path
/// segment carries a version, unlike the content-hashed `/b/static/*`
/// bundle — so revalidation is the only way a repeat visitor avoids
/// re-downloading bytes that have not changed: `/b/webmcp/webmcp.js`
/// (`pipeline.rs`) and `/b/dev/static/{dev.js,dev.css}`
/// (`blocks::dev::page`). Both already sent a quoted `ETag`, but nothing
/// compared it against a repeat visitor's `If-None-Match`, so the `304`
/// their `Cache-Control: no-cache` implied never actually fired — this
/// module is that comparison.
pub mod conditional {
    use wafer_run::{Message, OutputStream};

    use super::ResponseBuilder;

    /// If the request's `If-None-Match` header (RFC 9110 §13.1.2) names
    /// `etag` — already the quoted form, e.g. `"\"a1b2c3d4\""` — or is `*`,
    /// return the `304` this GET should answer with instead: no body, the
    /// same `ETag` and `Cache-Control` the `200` would have carried. `None`
    /// means the caller has no cached copy (or a stale one) and should send
    /// the full response.
    ///
    /// Per spec, `If-None-Match` uses the WEAK comparison function: a weak
    /// validator (`W/"..."`) and a strong one with the same opaque tag
    /// match — this is a cache-validation header, not an edit-conflict
    /// check (contrast `expected_sha256` in `blocks::dev::files`, which
    /// needs the STRONG comparison a byte-identity guarantee requires). A
    /// missing header, or one that names something else, is a normal `200`.
    pub fn not_modified(msg: &Message, etag: &str, cache_control: &str) -> Option<OutputStream> {
        let header = msg.get_meta("http.header.if-none-match");
        if header.is_empty() || !matches(header, etag) {
            return None;
        }
        Some(
            ResponseBuilder::new()
                .status(304)
                .set_header("Cache-Control", cache_control)
                .set_header("ETag", etag)
                .empty(),
        )
    }

    /// `*` matches unconditionally — RFC 9110 §13.1.2 makes it false only
    /// when the origin server has no current representation, and every
    /// caller of [`not_modified`] is serving one. Otherwise a
    /// comma-separated list of entity-tags, each optionally weak
    /// (`W/"..."`), any of which may match `etag` (the `W/` prefix ignored
    /// on both sides — the weak comparison function).
    fn matches(header: &str, etag: &str) -> bool {
        let header = header.trim();
        if header == "*" {
            return true;
        }
        let target = strip_weak(etag.trim());
        header
            .split(',')
            .map(str::trim)
            .any(|candidate| strip_weak(candidate) == target)
    }

    fn strip_weak(tag: &str) -> &str {
        tag.strip_prefix("W/").unwrap_or(tag)
    }

    #[cfg(test)]
    mod tests {
        use wafer_run::MetaGet;

        use super::*;

        fn msg_with_if_none_match(value: &str) -> Message {
            let mut m = Message::new("http.request");
            m.set_meta("http.header.if-none-match", value);
            m
        }

        #[test]
        fn no_header_means_no_304() {
            let m = Message::new("http.request");
            assert!(not_modified(&m, "\"abcd1234\"", "no-cache").is_none());
        }

        #[test]
        fn exact_strong_match_is_304() {
            let m = msg_with_if_none_match("\"abcd1234\"");
            assert!(not_modified(&m, "\"abcd1234\"", "no-cache").is_some());
        }

        #[test]
        fn mismatch_is_not_304() {
            let m = msg_with_if_none_match("\"deadbeef\"");
            assert!(not_modified(&m, "\"abcd1234\"", "no-cache").is_none());
        }

        #[test]
        fn weak_validator_on_the_request_still_matches_a_strong_etag() {
            let m = msg_with_if_none_match("W/\"abcd1234\"");
            assert!(not_modified(&m, "\"abcd1234\"", "no-cache").is_some());
        }

        #[test]
        fn comma_separated_list_matches_any_entry() {
            let m = msg_with_if_none_match("\"11111111\", \"abcd1234\", W/\"22222222\"");
            assert!(not_modified(&m, "\"abcd1234\"", "no-cache").is_some());
        }

        #[test]
        fn star_always_matches() {
            let m = msg_with_if_none_match("*");
            assert!(not_modified(&m, "\"anything\"", "no-cache").is_some());
        }

        #[tokio::test]
        async fn a_304_carries_no_body_and_the_same_etag_and_cache_control() {
            let m = msg_with_if_none_match("\"abcd1234\"");
            let out = not_modified(&m, "\"abcd1234\"", "no-cache").expect("should match");
            let buf = out.collect_buffered().await.expect("respond");
            assert!(buf.body.is_empty());
            assert_eq!(
                MetaGet::get(&buf.meta, wafer_run::META_RESP_STATUS),
                Some("304")
            );
            assert_eq!(
                MetaGet::get(&buf.meta, "resp.header.ETag"),
                Some("\"abcd1234\"")
            );
            assert_eq!(
                MetaGet::get(&buf.meta, "resp.header.Cache-Control"),
                Some("no-cache")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use wafer_run::{MetaGet, META_RESP_STATUS};

    use super::*;

    /// The whole point of the helper: `503`, not `500`, carrying the caller's
    /// message verbatim.
    #[tokio::test]
    async fn err_unavailable_is_a_503_carrying_the_message() {
        let out = err_unavailable("Stripe is not configured");
        match out.collect_buffered().await {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                assert_eq!(wafer_block::http_codec::resolve_error_status(&e), 503);
                assert_eq!(e.message, "Stripe is not configured");
            }
            other => panic!("expected an error terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn redirect_sets_status_and_location() {
        let buf = redirect(303, "/login")
            .collect_buffered()
            .await
            .expect("respond");
        assert!(buf.body.is_empty());
        assert_eq!(MetaGet::get(&buf.meta, META_RESP_STATUS), Some("303"));
        assert_eq!(
            MetaGet::get(&buf.meta, "resp.header.Location"),
            Some("/login")
        );
    }
}

#[cfg(test)]
mod json_request_tests {
    use super::*;

    #[derive(serde::Deserialize, Debug)]
    struct Body {
        n: u8,
    }

    fn msg_with_content_type(content_type: &str) -> Message {
        let mut m = Message::new("http.request");
        if !content_type.is_empty() {
            m.set_meta("http.header.content-type", content_type);
        }
        m
    }

    async fn status_of(result: Result<Body, OutputStream>) -> u16 {
        match result.expect_err("a refusal").collect_buffered().await {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                wafer_block::http_codec::resolve_error_status(&e)
            }
            other => panic!("expected an error terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn json_with_or_without_parameters_decodes() {
        for content_type in ["application/json", "Application/JSON; charset=utf-8"] {
            let body: Body = json_request(
                &msg_with_content_type(content_type),
                InputStream::from_bytes(br#"{"n":7}"#.to_vec()),
            )
            .await
            .unwrap_or_else(|_| panic!("{content_type} decodes"));
            assert_eq!(body.n, 7);
        }
    }

    /// A valid JSON body is still refused when the request does not say it
    /// is JSON: `text/plain` is what a cross-site form can send.
    #[tokio::test]
    async fn any_other_or_no_content_type_is_a_415() {
        for content_type in ["text/plain", "application/x-www-form-urlencoded", ""] {
            let result = json_request::<Body>(
                &msg_with_content_type(content_type),
                InputStream::from_bytes(br#"{"n":7}"#.to_vec()),
            )
            .await;
            assert_eq!(status_of(result).await, 415, "{content_type:?}");
        }
    }

    #[tokio::test]
    async fn a_declared_json_body_that_does_not_decode_is_a_400() {
        let result = json_request::<Body>(
            &msg_with_content_type("application/json"),
            InputStream::from_bytes(b"not json".to_vec()),
        )
        .await;
        assert_eq!(status_of(result).await, 400);
    }
}

#[cfg(test)]
mod require_row_tests {
    use wafer_run::{MetaGet, META_RESP_STATUS};

    use super::*;

    #[tokio::test]
    async fn a_present_row_passes_through() {
        assert_eq!(require_row(Some(7_u8), "User not found").ok(), Some(7));
    }

    #[tokio::test]
    async fn an_absent_row_is_a_404_carrying_the_label() {
        let out = require_row(None::<u8>, "User not found").expect_err("None is a refusal");
        match out.collect_buffered().await {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                assert_eq!(wafer_block::http_codec::resolve_error_status(&e), 404);
                assert_eq!(e.message, "User not found");
            }
            other => panic!("expected an error terminal, got {other:?}"),
        }
    }

    /// `?` on the refusal hands the handler an `OutputStream` it returns
    /// as-is — the shape every call site uses.
    #[tokio::test]
    async fn the_refusal_is_returnable_from_a_handler() {
        fn handler(row: Option<u8>) -> OutputStream {
            match require_row(row, "Document not found") {
                Ok(_) => ResponseBuilder::new().status(200).empty(),
                Err(refusal) => refusal,
            }
        }
        let buf = handler(Some(1)).collect_buffered().await.expect("respond");
        assert_eq!(MetaGet::get(&buf.meta, META_RESP_STATUS), Some("200"));
        assert!(handler(None).collect_buffered().await.is_err());
    }
}

#[cfg(test)]
mod local_redirect_tests {
    use super::is_safe_local_redirect;

    #[test]
    fn accepts_normal_relative_paths() {
        assert!(is_safe_local_redirect("/"));
        assert!(is_safe_local_redirect("/b/admin/"));
        assert!(is_safe_local_redirect("/b/admin/users?page=2"));
        assert!(is_safe_local_redirect("/path/with/multiple/segments"));
        assert!(is_safe_local_redirect("/with-fragment#section"));
    }

    /// The value becomes a `Location` header, which the HTTP codec refuses
    /// with a 500 when it holds a character outside ASCII; an unencoded
    /// `?redirect=/b/café` must fall back to the default instead.
    #[test]
    fn rejects_a_path_outside_ascii() {
        assert!(!is_safe_local_redirect("/b/caf\u{e9}"));
        assert!(!is_safe_local_redirect("/b/userportal/\u{2014}"));
        assert!(is_safe_local_redirect("/b/caf%C3%A9"));
    }

    #[test]
    fn rejects_non_slash_prefix() {
        assert!(!is_safe_local_redirect(""));
        assert!(!is_safe_local_redirect("foo"));
        assert!(!is_safe_local_redirect("https://evil.com"));
        assert!(!is_safe_local_redirect("javascript:alert(1)"));
    }

    #[test]
    fn rejects_protocol_relative() {
        assert!(!is_safe_local_redirect("//evil.com"));
        assert!(!is_safe_local_redirect("//evil.com/path"));
    }

    #[test]
    fn rejects_backslash_protocol_relative() {
        assert!(!is_safe_local_redirect("/\\evil.com"));
        assert!(!is_safe_local_redirect("/\\evil.com/path"));
    }

    #[test]
    fn rejects_backslash_anywhere() {
        assert!(!is_safe_local_redirect("/path\\with\\backslash"));
        assert!(!is_safe_local_redirect("/trailing\\"));
    }

    #[test]
    fn rejects_crlf_and_control_chars() {
        assert!(!is_safe_local_redirect(
            "/foo\r\nLocation: https://evil.com"
        ));
        assert!(!is_safe_local_redirect("/foo\nbar"));
        assert!(!is_safe_local_redirect("/foo\rbar"));
        assert!(!is_safe_local_redirect("/foo\tbar"));
        assert!(!is_safe_local_redirect("/foo\x07bar"));
        assert!(!is_safe_local_redirect("/foo\x00bar"));
    }

    #[test]
    fn rejects_encoded_double_slash() {
        assert!(!is_safe_local_redirect("/%2F%2Fevil.com"));
        assert!(!is_safe_local_redirect("/%2f%2fevil.com"));
        assert!(!is_safe_local_redirect("/%2F%2Fevil"));
        assert!(!is_safe_local_redirect("/path?%2F%2Fnested"));
    }

    #[test]
    fn rejects_encoded_backslash() {
        assert!(!is_safe_local_redirect("/%5Cevil.com"));
        assert!(!is_safe_local_redirect("/%5cevil.com"));
        assert!(!is_safe_local_redirect("/path%5cmore"));
    }
}
