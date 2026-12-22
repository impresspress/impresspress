//! REST endpoint handlers for the messages block.
//!
//! Thin layer: parse HTTP request → call service → format JSON response.
//! Every id-bearing handler reads `{id}` as the block's route table bound it
//! and verifies the caller owns the row through [`owned_record`] before
//! touching it; the pure-CRUD shells compose the id-taking `blocks::crud`
//! primitives on that verified row.

use wafer_core::clients::database::Record;
use wafer_run::{context::Context, InputStream, Message, OutputStream};

use super::{
    contracts::{AddEntryRequest, CreateContextRequest, EntryContent, Title, UpdateContextRequest},
    pages,
    service::{self, ListContextsParams, ListEntriesParams},
};
use crate::{
    blocks::crud,
    http::{err_bad_request, err_internal, ok_json, ResponseBuilder},
    ui,
    util::parse_body_value,
};

/// Convert empty string to None (msg.query() returns "" for missing params).
fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// The answer to a value the title or entry rule refuses.
///
/// An API caller reads the status, so it gets a 400 carrying `reason`. A form
/// gets itself back: htmx swaps only a 2xx, so a refusal that is to appear at
/// the field it is about comes back as the form as it was sent, with the
/// sentence under that field, swapped over the form that sent it
/// (`form_id`). Because that swap takes the issuing form out of the page, its
/// `data-*-on-success` effects do not run and nothing typed is reset.
fn refused_field(
    msg: &Message,
    reason: &str,
    form_id: &str,
    form: impl FnOnce() -> maud::Markup,
) -> OutputStream {
    if !ui::is_htmx(msg) {
        return err_bad_request(reason);
    }
    ResponseBuilder::new()
        .set_header("HX-Retarget", &format!("#{form_id}"))
        .set_header("HX-Reswap", "outerHTML")
        .body(
            form().into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
}

/// The row `{id}` names in `table`, once the caller's ownership of it is
/// verified, or the 400 / 401 / 404 to send instead.
///
/// The id is read only as `endpoint_match::dispatch` bound it. A message
/// that never went through the table binds nothing and is refused here
/// rather than parsed out of the path. `label` is the resource name the
/// error texts use (`"Context"`, `"Entry"`).
async fn owned_record(
    ctx: &dyn Context,
    msg: &Message,
    table: &str,
    label: &str,
) -> Result<Record, OutputStream> {
    let id = msg.var("id");
    if id.is_empty() {
        return Err(err_bad_request(&format!(
            "Missing {} ID",
            label.to_lowercase()
        )));
    }
    crud::verify_owner(ctx, table, id, "owner_id", msg.user_id(), label).await
}

// ---------------------------------------------------------------------------
// Context endpoints
// ---------------------------------------------------------------------------

pub async fn list_contexts(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let (_, page_size, offset) = msg.pagination_params(20);
    let params = ListContextsParams {
        owner_id: Some(msg.user_id().to_string()), // owner scope
        context_type: non_empty(msg.query("type")),
        status: non_empty(msg.query("status")),
        sender_id: non_empty(msg.query("sender_id")),
        parent_id: non_empty(msg.query("parent_id")),
        page_size: page_size as u32,
        offset: offset as i64,
    };
    match service::list_contexts(ctx, &params).await {
        Ok(result) => ok_json(&result),
        Err(e) => crud::db_error_internal(e, "list_contexts failed"),
    }
}

/// `POST /b/messages/api/contexts` — create a context.
///
/// Takes `&Message` to read the authenticated owner, and to tell the two
/// callers apart. The new-context form on `/b/messages/` is a plain htmx
/// `hx-post`, so it sends `application/x-www-form-urlencoded`; SDK callers
/// send JSON. [`parse_body_value`] accepts either. The form targets
/// `#context-list` with `hx-swap="afterbegin"`, so an `HX-Request` gets the
/// row back as HTML — a JSON body would be swapped into the list as markup
/// and render as its own source text.
pub async fn create_context(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let parsed = match parse_body_value(&raw) {
        Ok(value) => value,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let body: CreateContextRequest = match serde_json::from_value(parsed) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let title = match Title::parse(&body.title) {
        Ok(title) => title,
        Err(reason) => {
            return refused_field(msg, &reason, pages::NEW_FORM_ID, || {
                pages::new_form(&body.context_type, &body.title, Some(&reason))
            })
        }
    };
    match service::create_context(
        ctx,
        msg.user_id(), // owner derived server-side, never from body
        &body.context_type,
        &title,
        &body.sender_id,
        &body.recipient_id,
        body.parent_id.as_deref(),
        body.metadata,
    )
    .await
    {
        Ok(record) if ui::is_htmx(msg) => ui::html_response(pages::context_card(&record)),
        Ok(record) => ok_json(&record),
        Err(e) => crud::db_error_internal(e, "create_context failed"),
    }
}

pub async fn get_context(ctx: &dyn Context, msg: &Message) -> OutputStream {
    match owned_record(ctx, msg, service::CONTEXTS_TABLE, "Context").await {
        Ok(record) => ok_json(&record),
        Err(resp) => resp,
    }
}

/// `PATCH /b/messages/api/contexts/{id}` — rename a context, or change its
/// status or metadata.
///
/// The context page's Rename form and its Mark as closed / Reopen button are
/// htmx requests with form-encoded fields; SDK callers send JSON, and
/// [`parse_body_value`] reads either. The page draws the title and the status
/// in several places (its heading, the window title, the conversation list),
/// so an htmx caller is told to load it again.
pub async fn update_context(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let record = match owned_record(ctx, msg, service::CONTEXTS_TABLE, "Context").await {
        Ok(record) => record,
        Err(resp) => return resp,
    };
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let parsed = match parse_body_value(&raw) {
        Ok(value) => value,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let body: UpdateContextRequest = match serde_json::from_value(parsed) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let title = match body.title.as_deref().map(|raw| (raw, Title::parse(raw))) {
        None => None,
        Some((_, Ok(title))) => Some(title),
        Some((typed, Err(reason))) => {
            return refused_field(msg, &reason, pages::RENAME_FORM_ID, || {
                pages::rename_form(&record.id, typed, Some(&reason))
            })
        }
    };
    match service::update_context(ctx, &record.id, body.status, title, body.metadata).await {
        Ok(_) if ui::is_htmx(msg) => ResponseBuilder::new()
            .set_header("HX-Refresh", "true")
            .body(Vec::new(), "text/html; charset=utf-8"),
        Ok(record) => ok_json(&record),
        Err(e) => crud::db_error(e, "Context not found", "Database error"),
    }
}

/// `DELETE /b/messages/api/contexts/{id}` — delete a context and its entries.
/// The context page's Delete button is an htmx request from a page that no
/// longer exists once this succeeds, so it is sent to the list.
pub async fn delete_context(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let id = match owned_record(ctx, msg, service::CONTEXTS_TABLE, "Context").await {
        Ok(record) => record.id,
        Err(resp) => return resp,
    };
    match service::delete_context(ctx, &id).await {
        Ok(()) if ui::is_htmx(msg) => ResponseBuilder::new()
            .set_header("HX-Redirect", pages::LIST_PATH)
            .body(Vec::new(), "text/html; charset=utf-8"),
        Ok(()) => ok_json(&serde_json::json!({"deleted": true})),
        Err(e) => crud::db_error(e, "Context not found", "delete_context failed"),
    }
}

// ---------------------------------------------------------------------------
// Entry endpoints
// ---------------------------------------------------------------------------

pub async fn list_entries(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let context_id = match owned_record(ctx, msg, service::CONTEXTS_TABLE, "Context").await {
        Ok(record) => record.id,
        Err(resp) => return resp,
    };
    let (_, page_size, offset) = msg.pagination_params(100);
    let params = ListEntriesParams {
        kind: match crud::enum_query(msg, "kind") {
            Ok(kind) => kind,
            Err(resp) => return resp,
        },
        role: match crud::enum_query(msg, "role") {
            Ok(role) => role,
            Err(resp) => return resp,
        },
        newest_first: false,
        page_size: page_size as u32,
        offset: offset as i64,
    };
    match service::list_entries(ctx, &context_id, &params).await {
        Ok(result) => ok_json(&result),
        Err(e) => crud::db_error_internal(e, "list_entries failed"),
    }
}

/// `POST /b/messages/api/contexts/{id}/entries` — append an entry.
///
/// Both composers on the context detail page are plain htmx `hx-post` forms
/// sending `application/x-www-form-urlencoded`; SDK callers send JSON.
/// [`parse_body_value`] accepts either. The composers target `#entries-list`
/// with `hx-swap="beforeend"`, so an `HX-Request` gets the entry back as the
/// same card the page renders rather than a JSON record.
pub async fn add_entry(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let context = match owned_record(ctx, msg, service::CONTEXTS_TABLE, "Context").await {
        Ok(record) => record,
        Err(resp) => return resp,
    };
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let parsed = match parse_body_value(&raw) {
        Ok(value) => value,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let body: AddEntryRequest = match serde_json::from_value(parsed) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };
    let content = match EntryContent::parse(body.kind, &body.content) {
        Ok(content) => content,
        Err(reason) => {
            return refused_field(msg, &reason, pages::ENTRY_FORM_ID, || {
                pages::entry_form(
                    &context,
                    &pages::EntryDraft {
                        kind: body.kind,
                        role: body.role,
                        content: &body.content,
                        error: Some(&reason),
                    },
                )
            })
        }
    };
    match service::add_entry(
        ctx,
        msg.user_id(), // owner derived server-side, never from body
        &context.id,
        body.kind,
        body.role,
        &body.sender_id,
        &content,
        body.content_type.as_deref(),
        body.metadata,
    )
    .await
    {
        Ok(record) if ui::is_htmx(msg) => match pages::entry_card(&record) {
            Ok(markup) => ui::html_response(markup),
            Err(e) => err_internal("add_entry card render failed", e),
        },
        Ok(record) => ok_json(&record),
        Err(e) => crud::db_error_internal(e, "add_entry failed"),
    }
}

pub async fn get_entry(ctx: &dyn Context, msg: &Message) -> OutputStream {
    match owned_record(ctx, msg, service::ENTRIES_TABLE, "Entry").await {
        Ok(record) => ok_json(&record),
        Err(resp) => resp,
    }
}

pub async fn delete_entry(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let id = match owned_record(ctx, msg, service::ENTRIES_TABLE, "Entry").await {
        Ok(record) => record.id,
        Err(resp) => return resp,
    };
    match crud::delete_record(ctx, service::ENTRIES_TABLE, &id, "Entry").await {
        Ok(deleted) => ok_json(&deleted),
        Err(resp) => resp,
    }
}

#[cfg(test)]
mod tests {
    // Messages has no shared `tests/harness.rs` module yet (unlike
    // `blocks::products::tests::harness`, which this mirrors) — the block's
    // handlers are exercised directly via `MessagesBlock::handle`, dispatched
    // the same way the central router would after auth (auth itself is
    // enforced centrally, not in `handle()` — see the comment in `mod.rs`).
    use wafer_block::http_codec;
    use wafer_run::{Block, TerminalNotResponse};

    use super::*;
    use crate::{blocks::messages::MessagesBlock, test_support::TestContext};

    /// Build a `TestContext` with admin + auth + messages migrations
    /// applied, and this block registered under its own name — see
    /// `blocks::messages::test_support::ctx_with_messages`, which `blocks::llm`
    /// shares.
    async fn messages_ctx() -> TestContext {
        crate::blocks::messages::test_support::ctx_with_messages().await
    }

    /// Build a request `Message` + `InputStream`. Mirrors
    /// `blocks::products::tests::harness::request_msg`: `req.action`/
    /// `req.resource` meta drive `endpoint_match::dispatch`, `auth.user_id`
    /// meta is what `msg.user_id()` reads (verified against
    /// `wafer_block::meta::META_AUTH_USER_ID` and `test_support::auth_msg`).
    fn request(
        action: &str,
        path: &str,
        user_id: &str,
        body: serde_json::Value,
    ) -> (Message, InputStream) {
        let mut msg = Message::new("http.request");
        msg.set_meta("req.action", action);
        msg.set_meta("req.resource", path);
        if !user_id.is_empty() {
            msg.set_meta("auth.user_id", user_id);
        }
        let data = serde_json::to_vec(&body).expect("serialize body");
        (msg, InputStream::from_bytes(data))
    }

    /// Build the request one of the block's own htmx forms produces.
    ///
    /// `body` is the raw `application/x-www-form-urlencoded` payload a
    /// browser sends — percent-encoded, `+` for space — not a Rust struct
    /// serialized to JSON, because the bug these tests pin was exactly the
    /// difference between the two. `htmx` is whether the submit carries the
    /// `HX-Request` header htmx sets on every request it makes; a form client
    /// that is not htmx sends the same body without it.
    fn form_request(
        action: &str,
        path: &str,
        user_id: &str,
        body: &str,
        htmx: bool,
    ) -> (Message, InputStream) {
        let mut msg = Message::new("http.request");
        msg.set_meta("req.action", action);
        msg.set_meta("req.resource", path);
        msg.set_meta(
            "http.header.content-type",
            "application/x-www-form-urlencoded",
        );
        if htmx {
            msg.set_meta("http.header.hx-request", "true");
        }
        if !user_id.is_empty() {
            msg.set_meta("auth.user_id", user_id);
        }
        (msg, InputStream::from_bytes(body.as_bytes().to_vec()))
    }

    /// Dispatch through the real block `handle()` — same in-block routing
    /// (`endpoint_match::dispatch` + the `Route` match) production uses.
    async fn dispatch(ctx: &TestContext, msg: Message, input: InputStream) -> OutputStream {
        MessagesBlock::new().handle(ctx, msg, input).await
    }

    /// Status, `Content-Type` and body of a response, rendered the way the
    /// HTTP boundary renders it — so an error terminal reports its real
    /// status here instead of panicking.
    async fn http_parts(out: OutputStream) -> (u16, String, String) {
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        let content_type = parts
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        let body = String::from_utf8(parts.body).expect("response body was not valid UTF-8");
        (parts.status, content_type, body)
    }

    /// Resolve an `OutputStream`'s HTTP status, including error terminals
    /// (`err_not_found`/`err_bad_request`/etc. return `OutputStream::error`,
    /// which `test_support::output_status` would panic on — this instead maps
    /// the `ErrorCode` to its canonical status via `wafer_block::http_codec`,
    /// the same mapping the real HTTP boundary uses).
    async fn status_of(out: OutputStream) -> u16 {
        match out.collect_buffered().await {
            Ok(buf) => http_codec::resolve_status(&buf.meta, 200),
            Err(TerminalNotResponse::Halt(buf)) => http_codec::resolve_status(&buf.meta, 200),
            Err(TerminalNotResponse::Error(e)) => http_codec::resolve_error_status(&e),
            Err(other) => panic!("unexpected terminal state: {other:?}"),
        }
    }

    fn listed_ids(listed: &serde_json::Value) -> Vec<String> {
        listed["records"]
            .as_array()
            .expect("records array")
            .iter()
            .map(|r| r["id"].as_str().expect("record id").to_string())
            .collect()
    }

    // --- Context request helpers ---

    async fn create_as(
        ctx: &TestContext,
        user_id: &str,
        body: serde_json::Value,
    ) -> serde_json::Value {
        let (msg, input) = request("create", "/b/messages/api/contexts", user_id, body);
        crate::test_support::output_json(dispatch(ctx, msg, input).await).await
    }

    async fn get_as(ctx: &TestContext, user_id: &str, id: &str) -> OutputStream {
        let (msg, input) = request(
            "retrieve",
            &format!("/b/messages/api/contexts/{id}"),
            user_id,
            serde_json::json!({}),
        );
        dispatch(ctx, msg, input).await
    }

    async fn list_as(ctx: &TestContext, user_id: &str) -> serde_json::Value {
        let (msg, input) = request(
            "retrieve",
            "/b/messages/api/contexts",
            user_id,
            serde_json::json!({}),
        );
        crate::test_support::output_json(dispatch(ctx, msg, input).await).await
    }

    async fn delete_as(ctx: &TestContext, user_id: &str, id: &str) -> OutputStream {
        let (msg, input) = request(
            "delete",
            &format!("/b/messages/api/contexts/{id}"),
            user_id,
            serde_json::json!({}),
        );
        dispatch(ctx, msg, input).await
    }

    async fn update_context_as(
        ctx: &TestContext,
        user_id: &str,
        id: &str,
        body: serde_json::Value,
    ) -> OutputStream {
        let (msg, input) = request(
            "update",
            &format!("/b/messages/api/contexts/{id}"),
            user_id,
            body,
        );
        dispatch(ctx, msg, input).await
    }

    // --- Entry request helpers ---

    async fn add_entry_as(
        ctx: &TestContext,
        user_id: &str,
        context_id: &str,
        body: serde_json::Value,
    ) -> OutputStream {
        let (msg, input) = request(
            "create",
            &format!("/b/messages/api/contexts/{context_id}/entries"),
            user_id,
            body,
        );
        dispatch(ctx, msg, input).await
    }

    async fn list_entries_as(ctx: &TestContext, user_id: &str, context_id: &str) -> OutputStream {
        let (msg, input) = request(
            "retrieve",
            &format!("/b/messages/api/contexts/{context_id}/entries"),
            user_id,
            serde_json::json!({}),
        );
        dispatch(ctx, msg, input).await
    }

    async fn get_entry_as(ctx: &TestContext, user_id: &str, id: &str) -> OutputStream {
        let (msg, input) = request(
            "retrieve",
            &format!("/b/messages/api/entries/{id}"),
            user_id,
            serde_json::json!({}),
        );
        dispatch(ctx, msg, input).await
    }

    async fn delete_entry_as(ctx: &TestContext, user_id: &str, id: &str) -> OutputStream {
        let (msg, input) = request(
            "delete",
            &format!("/b/messages/api/entries/{id}"),
            user_id,
            serde_json::json!({}),
        );
        dispatch(ctx, msg, input).await
    }

    // --- Tests ---

    /// Handlers read the id the table bound, nothing else: an unrouted
    /// message with an id in its path is refused, and the same message
    /// routed through `ROUTES` reaches the row.
    #[tokio::test]
    async fn handlers_read_only_the_bound_id() {
        use crate::{blocks::messages::test_support::routed, test_support::auth_msg};

        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "T"}),
        )
        .await;
        let ctx_id = created["id"].as_str().expect("id").to_string();
        let path = format!("/b/messages/api/contexts/{ctx_id}");

        let unrouted = get_context(&ctx, &auth_msg("retrieve", &path, "user-a")).await;
        assert_eq!(
            status_of(unrouted).await,
            400,
            "an unrouted message binds no id and must be refused, not parsed"
        );

        let bound = get_context(&ctx, &routed(auth_msg("retrieve", &path, "user-a"))).await;
        assert_eq!(status_of(bound).await, 200);
    }

    #[tokio::test]
    async fn context_is_owner_scoped_across_users() {
        let ctx = messages_ctx().await;

        // User A creates a context; the body's sender_id is spoofed to
        // "user-b" — owner_id must come from the authenticated
        // msg.user_id(), never the body.
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T", "sender_id": "user-b"}),
        )
        .await;
        let ctx_id = created["id"].as_str().expect("id").to_string();
        assert_eq!(
            created["data"]["owner_id"], "user-a",
            "owner_id must come from msg.user_id, not body"
        );
        assert_eq!(
            created["data"]["sender_id"], "user-b",
            "sender_id remains for A2A addressing only, unrelated to ownership"
        );

        // User B GET → 404 (existence must not leak).
        let got = get_as(&ctx, "user-b", &ctx_id).await;
        assert_eq!(status_of(got).await, 404);

        // User B list → does not include A's context.
        let listed = list_as(&ctx, "user-b").await;
        assert!(!listed_ids(&listed).contains(&ctx_id));

        // User B DELETE → 404 and the row still exists for A.
        assert_eq!(
            status_of(delete_as(&ctx, "user-b", &ctx_id).await).await,
            404
        );
        assert_eq!(status_of(get_as(&ctx, "user-a", &ctx_id).await).await, 200);
    }

    #[tokio::test]
    async fn update_context_is_owner_scoped() {
        let ctx = messages_ctx().await;

        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "T"}),
        )
        .await;
        let ctx_id = created["id"].as_str().expect("id").to_string();

        let out = update_context_as(
            &ctx,
            "user-b",
            &ctx_id,
            serde_json::json!({"title": "hijacked"}),
        )
        .await;
        assert_eq!(status_of(out).await, 404);

        let got = crate::test_support::output_json(get_as(&ctx, "user-a", &ctx_id).await).await;
        assert_ne!(got["data"]["title"], "hijacked");
    }

    #[tokio::test]
    async fn entry_create_binds_owner_and_requires_parent_ownership() {
        let ctx = messages_ctx().await;

        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let ctx_id = created["id"].as_str().expect("id").to_string();

        // User B cannot add an entry to A's context, even knowing its id.
        let out = add_entry_as(
            &ctx,
            "user-b",
            &ctx_id,
            serde_json::json!({"content": "sneaky"}),
        )
        .await;
        assert_eq!(status_of(out).await, 404);

        // Nor list A's entries.
        let out = list_entries_as(&ctx, "user-b", &ctx_id).await;
        assert_eq!(status_of(out).await, 404);

        // User A adds an entry with a spoofed body sender_id — owner_id must
        // come from msg.user_id(), never the body.
        let entry = crate::test_support::output_json(
            add_entry_as(
                &ctx,
                "user-a",
                &ctx_id,
                serde_json::json!({"content": "hi", "sender_id": "user-b"}),
            )
            .await,
        )
        .await;
        let entry_id = entry["id"].as_str().expect("id").to_string();
        assert_eq!(entry["data"]["owner_id"], "user-a");
        assert_eq!(entry["data"]["sender_id"], "user-b");

        // User B cannot get or delete A's entry.
        assert_eq!(
            status_of(get_entry_as(&ctx, "user-b", &entry_id).await).await,
            404
        );
        assert_eq!(
            status_of(delete_entry_as(&ctx, "user-b", &entry_id).await).await,
            404
        );

        // The entry is still there for A.
        assert_eq!(
            status_of(get_entry_as(&ctx, "user-a", &entry_id).await).await,
            200
        );
    }

    #[tokio::test]
    async fn authenticated_api_accepts_assistant_role() {
        // Regression test for the LLM block's own assistant-message
        // persistence path: `blocks/llm/mod.rs::messages_create` builds
        // `{role: "assistant"}` and dispatches through this same
        // `rest::add_entry` handler via `ctx.call_block`. A prior commit
        // rejected `role in {assistant, system}` with 400, which silently
        // broke multi-turn chat by dropping every assistant reply. That
        // guard is gone; this locks in that assistant-role entries into a
        // context the caller owns succeed and round-trip the role.
        let ctx = messages_ctx().await;

        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();

        for role in ["assistant", "system"] {
            let out = add_entry_as(
                &ctx,
                "user-a",
                &cid,
                serde_json::json!({"role": role, "content": "x"}),
            )
            .await;
            let entry = crate::test_support::output_json(out).await;
            assert_eq!(
                entry["data"]["role"], role,
                "role {role} must be accepted and round-trip"
            );
        }
    }

    /// B20's storage half. The composer offered `agent`, `blocks::llm` wrote
    /// `assistant`, and nothing reconciled them — so an entry posted as
    /// `agent` was replayed to the model as the *user's* own turn.
    ///
    /// `agent` is still accepted, because the rows and the clients using it
    /// are real, but it is an alias: the column holds `assistant`. The other
    /// half — that the history built from this column carries an assistant
    /// turn — is `blocks::llm::routes::chat`'s
    /// `an_entry_posted_as_agent_reaches_the_model_as_an_assistant_turn`.
    #[tokio::test]
    async fn an_agent_role_is_stored_as_the_assistant() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();

        let entry = crate::test_support::output_json(
            add_entry_as(
                &ctx,
                "user-a",
                &cid,
                serde_json::json!({"role": "agent", "content": "I did the thing"}),
            )
            .await,
        )
        .await;
        assert_eq!(
            entry["data"]["role"], "assistant",
            "`agent` is an alias of `assistant`, and `assistant` is the \
             spelling the column holds"
        );
    }

    /// Nothing validated `role` before it was a type: `{"role":"bot"}` was
    /// stored verbatim, and every later reader had to guess what it meant.
    #[tokio::test]
    async fn a_role_outside_the_set_is_refused() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();

        let out = add_entry_as(
            &ctx,
            "user-a",
            &cid,
            serde_json::json!({"role": "bot", "content": "x"}),
        )
        .await;
        assert_eq!(status_of(out).await, 400);

        let out = add_entry_as(
            &ctx,
            "user-a",
            &cid,
            serde_json::json!({"kind": "telegram", "content": "x"}),
        )
        .await;
        assert_eq!(status_of(out).await, 400);
    }

    /// `role`'s old default was `''`, and an empty role is invisible to the
    /// model — `llm::routes::chat::history_to_messages` drops it. So a body
    /// carrying only `content` posted a message the conversation it was
    /// posted into could not see. It is a user turn now.
    #[tokio::test]
    async fn an_omitted_role_stores_a_user_turn() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();

        let entry = crate::test_support::output_json(
            add_entry_as(&ctx, "user-a", &cid, serde_json::json!({"content": "hi"})).await,
        )
        .await;
        assert_eq!(entry["data"]["role"], "user");
        assert_eq!(
            entry["data"]["kind"], "message",
            "the kind default is unchanged — it is the column's own DEFAULT"
        );
    }

    /// A filter value outside the set used to reach the database as a
    /// literal that matched no row, so `?kind=nope` answered `200` with an
    /// empty page — "this context has no entries", which is a different
    /// sentence from "there is no such kind".
    #[tokio::test]
    async fn a_filter_value_outside_the_set_is_a_400_not_an_empty_page() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();
        add_entry_as(
            &ctx,
            "user-a",
            &cid,
            serde_json::json!({"role": "user", "content": "hi"}),
        )
        .await;

        let listing = |filter: Option<(&'static str, &'static str)>| {
            let (mut msg, input) = request(
                "retrieve",
                &format!("/b/messages/api/contexts/{cid}/entries"),
                "user-a",
                serde_json::json!({}),
            );
            if let Some((name, value)) = filter {
                msg.set_meta(format!("req.query.{name}"), value);
            }
            (msg, input)
        };

        for (name, value) in [("kind", "nope"), ("role", "bot")] {
            let (msg, input) = listing(Some((name, value)));
            assert_eq!(
                status_of(dispatch(&ctx, msg, input).await).await,
                400,
                "?{name}={value} must be refused"
            );
        }

        // The spellings the enum defines still filter, and no filter still
        // lists.
        for filter in [None, Some(("kind", "message")), Some(("role", "user"))] {
            let (msg, input) = listing(filter);
            let listed = crate::test_support::output_json(dispatch(&ctx, msg, input).await).await;
            assert_eq!(
                listed["records"].as_array().expect("records").len(),
                1,
                "filter {filter:?} must still match the stored entry"
            );
        }
    }

    // -----------------------------------------------------------------
    // The block's own htmx forms, posting the bytes a browser posts
    // -----------------------------------------------------------------

    /// The new-context form on `/b/messages/` carries no `hx-ext`, so htmx
    /// submits it with the browser's default encoding:
    /// `application/x-www-form-urlencoded`. The handler parsed JSON only, so
    /// every submit was a 400 and no context could be created from the UI.
    ///
    /// The field names and the URL are the ones
    /// `pages::context_list_page` renders — pinned there by
    /// `the_new_context_form_posts_what_create_context_reads`.
    #[tokio::test]
    async fn the_new_context_form_submit_creates_the_context() {
        let ctx = messages_ctx().await;

        let (msg, input) = form_request(
            "create",
            "/b/messages/api/contexts",
            "user-a",
            "type=conversation&title=Deploy+planning",
            true,
        );
        let (status, content_type, body) = http_parts(dispatch(&ctx, msg, input).await).await;

        assert_eq!(status, 200, "form submit was refused: {body}");
        // The form swaps the response into `#context-list`, so a JSON body
        // would be inserted into the page as markup and read as its own
        // source text.
        assert!(
            content_type.starts_with("text/html"),
            "an htmx submit must be answered with HTML, got {content_type}: {body}"
        );
        assert!(
            body.contains("messages-list__item"),
            "the swapped fragment must be the list row, got: {body}"
        );
        assert!(
            body.contains("Deploy planning"),
            "the title must be form-decoded (`+` is a space), got: {body}"
        );

        // …and the row really landed, so the fragment is not being rendered
        // out of the request body.
        let listed = list_as(&ctx, "user-a").await;
        assert_eq!(listed_ids(&listed).len(), 1, "one context must be stored");
        assert_eq!(listed["records"][0]["data"]["title"], "Deploy planning");
        assert_eq!(listed["records"][0]["data"]["type"], "conversation");
    }

    /// Both composers on the context detail page are plain htmx forms too.
    /// The default view sends `kind`/`role`/`content`; the conversation
    /// composer sends the same three with `kind` and `role` as hidden inputs.
    #[tokio::test]
    async fn the_entry_composer_submit_appends_the_entry() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "conversation", "title": "T"}),
        )
        .await;
        let cid = created["id"].as_str().expect("id").to_string();

        let (msg, input) = form_request(
            "create",
            &format!("/b/messages/api/contexts/{cid}/entries"),
            "user-a",
            "kind=message&role=user&content=ship+it",
            true,
        );
        let (status, content_type, body) = http_parts(dispatch(&ctx, msg, input).await).await;

        assert_eq!(status, 200, "composer submit was refused: {body}");
        assert!(
            content_type.starts_with("text/html"),
            "the composer swaps into `#entries-list`, so the answer must be \
             HTML, got {content_type}: {body}"
        );
        assert!(
            body.contains("message-card"),
            "the swapped fragment must be the entry card, got: {body}"
        );
        assert!(
            body.contains("ship it"),
            "the content must be form-decoded, got: {body}"
        );

        let listed =
            crate::test_support::output_json(list_entries_as(&ctx, "user-a", &cid).await).await;
        assert_eq!(listed["records"].as_array().expect("records").len(), 1);
        assert_eq!(listed["records"][0]["data"]["content"], "ship it");
        assert_eq!(listed["records"][0]["data"]["role"], "user");
    }

    /// The HTML answer is for the htmx swap, not for the encoding: the same
    /// form bytes without an `HX-Request` header — a curl or an SDK posting a
    /// form — still get the JSON record, and a JSON body still gets JSON.
    #[tokio::test]
    async fn only_the_htmx_caller_gets_html_back() {
        let ctx = messages_ctx().await;

        let (msg, input) = form_request(
            "create",
            "/b/messages/api/contexts",
            "user-a",
            "type=task&title=No+htmx+here",
            false,
        );
        let (status, content_type, body) = http_parts(dispatch(&ctx, msg, input).await).await;
        assert_eq!(status, 200, "a non-htmx form post was refused: {body}");
        assert!(
            content_type.starts_with("application/json"),
            "a caller that did not ask for a swap keeps the JSON record, got \
             {content_type}: {body}"
        );
        let record: serde_json::Value = serde_json::from_str(&body).expect("JSON record");
        assert_eq!(record["data"]["title"], "No htmx here");

        // The JSON path is untouched.
        let json_created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "SDK"}),
        )
        .await;
        assert_eq!(json_created["data"]["title"], "SDK");
    }

    /// A body that is neither JSON nor a form the contract accepts is still a
    /// 400 — accepting form encoding must not turn a malformed request into a
    /// row with default values everywhere.
    #[tokio::test]
    async fn a_form_body_missing_the_required_field_is_still_refused() {
        let ctx = messages_ctx().await;

        let (msg, input) = form_request(
            "create",
            "/b/messages/api/contexts",
            "user-a",
            "title=no+type+field",
            true,
        );
        assert_eq!(
            status_of(dispatch(&ctx, msg, input).await).await,
            400,
            "`type` is required by the contract"
        );
        assert!(
            listed_ids(&list_as(&ctx, "user-a").await).is_empty(),
            "a refused create must store nothing"
        );
    }

    // -----------------------------------------------------------------
    // What a title and an entry may be
    // -----------------------------------------------------------------

    /// The form a refusal answers with: 200 HTML retargeted over the form
    /// that was sent.
    async fn redrawn(out: OutputStream, form_id: &str) -> String {
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        assert_eq!(parts.status, 200);
        let header = |name: &str| {
            parts
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(header("HX-Retarget"), Some(format!("#{form_id}").as_str()));
        assert_eq!(header("HX-Reswap"), Some("outerHTML"));
        String::from_utf8(parts.body).expect("utf-8")
    }

    /// The refused titles, each with the sentence it is refused with.
    fn refused_titles() -> Vec<(String, &'static str)> {
        let too_long = "Use a title of 160 characters or fewer.";
        vec![
            (String::new(), "Enter a title."),
            (" \t ".to_string(), "Enter a title."),
            ("x".repeat(161), too_long),
            // 81 characters to a reader, 162 to the browser's `maxlength`.
            ("\u{1F600}".repeat(81), too_long),
        ]
    }

    #[tokio::test]
    async fn the_api_refuses_a_blank_or_over_long_title() {
        let ctx = messages_ctx().await;
        let kept = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "  Kept  "}),
        )
        .await;
        assert_eq!(kept["data"]["title"], "Kept", "a title is trimmed");
        let id = kept["id"].as_str().expect("id");

        for (title, reason) in refused_titles() {
            let (msg, input) = request(
                "create",
                "/b/messages/api/contexts",
                "user-a",
                serde_json::json!({"type": "task", "title": title}),
            );
            let (status, _, body) = http_parts(dispatch(&ctx, msg, input).await).await;
            assert_eq!(status, 400, "create {title:?}: {body}");
            assert!(body.contains(reason), "{body}");

            let out =
                update_context_as(&ctx, "user-a", id, serde_json::json!({"title": title})).await;
            let (status, _, body) = http_parts(out).await;
            assert_eq!(status, 400, "rename {title:?}: {body}");
            assert!(body.contains(reason), "{body}");
        }
        let listed = list_as(&ctx, "user-a").await;
        assert_eq!(listed_ids(&listed), vec![id.to_string()]);
        assert_eq!(listed["records"][0]["data"]["title"], "Kept");

        // Exactly the limit is accepted.
        let longest = "x".repeat(160);
        let made = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": longest}),
        )
        .await;
        assert_eq!(made["data"]["title"], longest);
    }

    #[tokio::test]
    async fn the_api_refuses_a_blank_entry() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "T"}),
        )
        .await;
        let id = created["id"].as_str().expect("id");
        for kind in ["message", "artifact", "notification", "status"] {
            let body = serde_json::json!({"kind": kind, "content": " \n "});
            let (status, _, body) = http_parts(add_entry_as(&ctx, "user-a", id, body).await).await;
            assert_eq!(status, 400, "{kind}: {body}");
            assert!(body.contains("Enter a message."), "{body}");
        }
        // An artifact is kept as sent; a message is trimmed.
        for (kind, stored) in [("artifact", "  a: 1\n"), ("message", "a: 1")] {
            let body = serde_json::json!({"kind": kind, "content": "  a: 1\n"});
            let entry =
                crate::test_support::output_json(add_entry_as(&ctx, "user-a", id, body).await)
                    .await;
            assert_eq!(entry["data"]["content"], stored);
        }
    }

    /// The page's form comes back as it was sent, with the sentence under the
    /// title box and nothing stored.
    #[tokio::test]
    async fn a_refused_title_redraws_the_new_form_as_sent() {
        let ctx = messages_ctx().await;
        for (title, reason) in refused_titles() {
            let body = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("type", "task")
                .append_pair("title", &title)
                .finish();
            let (msg, input) =
                form_request("create", "/b/messages/api/contexts", "user-a", &body, true);
            let html = redrawn(dispatch(&ctx, msg, input).await, pages::NEW_FORM_ID).await;
            assert!(
                html.contains(r#"<option value="task" selected>Task</option>"#),
                "{html}"
            );
            assert!(html.contains(&format!(r#"value="{title}""#)), "{html}");
            assert!(
                html.contains(&format!(
                    r#"<p class="form-error" id="new-context-title-error" role="alert">{reason}</p>"#
                )),
                "{html}"
            );
            assert!(
                html.contains(
                    r#"aria-invalid="true" aria-describedby="new-context-title-error" autofocus"#
                ),
                "{html}"
            );
        }
        assert!(listed_ids(&list_as(&ctx, "user-a").await).is_empty());
    }

    #[tokio::test]
    async fn a_refused_entry_redraws_its_form_as_sent() {
        let ctx = messages_ctx().await;
        for context_type in ["conversation", "task"] {
            let created = create_as(
                &ctx,
                "user-a",
                serde_json::json!({"type": context_type, "title": "T"}),
            )
            .await;
            let id = created["id"].as_str().expect("id");
            let (msg, input) = form_request(
                "create",
                &format!("/b/messages/api/contexts/{id}/entries"),
                "user-a",
                "kind=status&role=system&content=++",
                true,
            );
            let html = redrawn(dispatch(&ctx, msg, input).await, pages::ENTRY_FORM_ID).await;
            let sent: &[&str] = if context_type == "task" {
                &[
                    r#"<option value="status" selected>Status</option>"#,
                    r#"<option value="system" selected>System</option>"#,
                ]
            } else {
                &[
                    r#"name="kind" value="status""#,
                    r#"name="role" value="system""#,
                ]
            };
            for field in sent {
                assert!(html.contains(field), "{field} missing: {html}");
            }
            assert!(html.contains("autofocus>  </textarea>"), "{html}");
            let (_, blank) = html
                .split_once("<template data-blank-form>")
                .expect("the blank fields");
            assert!(blank.contains("></textarea>"), "{blank}");
            assert!(!blank.contains("form-error"), "{blank}");
            assert!(blank.contains(r#"value="message""#), "{blank}");
            assert!(
                html.contains(r#"role="alert">Enter a message.</p>"#),
                "{html}"
            );
            let listed =
                crate::test_support::output_json(list_entries_as(&ctx, "user-a", id).await).await;
            assert!(listed["records"].as_array().expect("records").is_empty());
        }
    }

    /// The page's own rename, close and delete: each is form-encoded htmx,
    /// and is answered with where the page goes next.
    #[tokio::test]
    async fn the_page_renames_closes_and_deletes() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "T"}),
        )
        .await;
        let id = created["id"].as_str().expect("id").to_string();
        let path = format!("/b/messages/api/contexts/{id}");

        let (msg, input) = form_request("update", &path, "user-a", "title=+", true);
        let html = redrawn(dispatch(&ctx, msg, input).await, pages::RENAME_FORM_ID).await;
        assert!(
            html.contains(r#"id="rename-title-error" role="alert">Enter a title.</p>"#),
            "{html}"
        );

        for (body, field, stored) in [
            ("title=New+name", "title", "New name"),
            ("status=closed", "status", "closed"),
        ] {
            let (msg, input) = form_request("update", &path, "user-a", body, true);
            let out = dispatch(&ctx, msg, input).await;
            assert_eq!(
                crate::test_support::output_header(out, "HX-Refresh")
                    .await
                    .as_deref(),
                Some("true")
            );
            let got = crate::test_support::output_json(get_as(&ctx, "user-a", &id).await).await;
            assert_eq!(got["data"][field], stored);
        }

        // Another user's request changes nothing.
        let (msg, input) = form_request("delete", &path, "user-b", "", true);
        assert_eq!(status_of(dispatch(&ctx, msg, input).await).await, 404);

        let (msg, input) = form_request("delete", &path, "user-a", "", true);
        let out = dispatch(&ctx, msg, input).await;
        assert_eq!(
            crate::test_support::output_header(out, "HX-Redirect")
                .await
                .as_deref(),
            Some("/b/messages/")
        );
        assert_eq!(status_of(get_as(&ctx, "user-a", &id).await).await, 404);
    }

    /// A row stored with a title the rule would refuse still opens, lists and
    /// changes status, and can be renamed to one it accepts.
    #[tokio::test]
    async fn an_over_long_stored_title_still_opens_and_can_be_shortened() {
        let ctx = messages_ctx().await;
        let created = create_as(
            &ctx,
            "user-a",
            serde_json::json!({"type": "task", "title": "T"}),
        )
        .await;
        let id = created["id"].as_str().expect("id").to_string();
        let long = "L".repeat(3000);
        wafer_core::clients::database::update(
            &ctx,
            service::CONTEXTS_TABLE,
            &id,
            crate::util::json_map(serde_json::json!({ "title": long })),
        )
        .await
        .expect("plant the title");

        assert_eq!(
            list_as(&ctx, "user-a").await["records"][0]["data"]["title"],
            long
        );
        for body in [
            serde_json::json!({"status": "closed"}),
            serde_json::json!({"title": "Short"}),
        ] {
            assert_eq!(
                status_of(update_context_as(&ctx, "user-a", &id, body).await).await,
                200
            );
        }
        let got = crate::test_support::output_json(get_as(&ctx, "user-a", &id).await).await;
        assert_eq!(got["data"]["title"], "Short");
    }
}
