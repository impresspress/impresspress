mod contracts;
#[cfg(test)]
mod error_mapping_tests;
pub(crate) mod migrations;
mod pages;
mod repo;
mod service;

use maud::{html, Markup, PreEscaped};
use wafer_run::{
    context::Context, BlockInfo, ConfigVar, ErrorCode, HttpMethod, InputStream, InputType,
    InstanceMode, Message, OutputStream, WaferError,
};

use self::{
    contracts::{
        CreateDocumentRequest, DocumentListView, DocumentType, DocumentView, SavedDocumentView,
        UpdateDocumentRequest,
    },
    repo::documents::{self, NewDraft},
};
use crate::{
    blocks::crud,
    config_vars::PRIMARY_COLOR_KEY,
    endpoint_match::{self, request_schema_of, response_schema_of, EndpointRoute},
    http::{err_bad_request, ok_json, require_row, ResponseBuilder},
    ui::{templates, SiteConfig},
};

/// In-block dispatch targets, one per declared HTTP endpoint.
#[derive(Clone, Copy)]
enum Route {
    PublicTerms,
    PublicPrivacy,
    EditorPrivacy,
    EditorTerms,
    SettingsPage,
    EndpointsPage,
    AdminSave,
    AdminRenderPreview,
    AdminPublish,
    ApiList,
    ApiGet,
    ApiCreate,
    ApiPublish,
    ApiUpdate,
    ApiDelete,
}

/// The block's HTTP surface: what `handle()` dispatches on and what
/// `info().endpoints` is generated from. The JSON `.../{id}/publish` template
/// precedes the generic `.../{id}` so the specific publish route wins
/// (replacing the old `ends_with("/publish")` guard). The JSON publish is a
/// PATCH (`update`) on the wire, matching the handler's historical dispatch.
/// The matcher binds `{id}` into `req.param.id` for the handlers' `msg.var`
/// readers.
///
/// The two published documents are `Public`. Every admin SSR sub-page,
/// mutation and JSON endpoint is declared `Admin`, and these declarations
/// are the gate: the router carries one `Public` prefix entry for
/// `/b/legalpages` and no `Admin` entry above it, and the handlers do not
/// re-check `is_admin`. `tests/snapshots/legalpages.endpoints.json` pins
/// every level.
const ROUTES: &[EndpointRoute<Route>] = &[
    // Published documents
    EndpointRoute::public(HttpMethod::Get, "/b/legalpages/terms", Route::PublicTerms)
        .summary("Published terms of service"),
    EndpointRoute::public(
        HttpMethod::Get,
        "/b/legalpages/privacy",
        Route::PublicPrivacy,
    )
    .summary("Published privacy policy"),
    // Admin editor pages
    EndpointRoute::admin(HttpMethod::Get, "/b/legalpages/admin", Route::EditorPrivacy)
        .summary("Admin editor (privacy)"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/admin/privacy",
        Route::EditorPrivacy,
    )
    .summary("Admin editor (privacy)"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/admin/terms",
        Route::EditorTerms,
    )
    .summary("Admin editor (terms)"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/admin/settings",
        Route::SettingsPage,
    )
    .summary("Admin settings page"),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/admin/endpoints",
        Route::EndpointsPage,
    )
    .summary("Endpoints reference"),
    // Admin editor mutations
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/legalpages/admin/save",
        Route::AdminSave,
    )
    .summary("Save draft"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/legalpages/admin/render-preview",
        Route::AdminRenderPreview,
    )
    .summary("Render markdown preview"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/legalpages/admin/publish",
        Route::AdminPublish,
    )
    .summary("Publish from editor"),
    // JSON API (specific `{id}/publish` before the generic `{id}` rows)
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/api/documents",
        Route::ApiList,
    )
    .summary("List documents"),
    EndpointRoute::admin(
        HttpMethod::Post,
        "/b/legalpages/api/documents",
        Route::ApiCreate,
    )
    .summary("Create document")
    .description(
        "Saves the text as a new draft; `outcome` is `draft_saved` and the response is that \
         draft. A draft holds a difference from the live text: when the published version already \
         shows this text nothing is written, `outcome` is `unchanged` and the response is the \
         published version, still with status 200.",
    )
    .input(request_schema_of::<CreateDocumentRequest>)
    .output(response_schema_of::<SavedDocumentView>),
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/legalpages/api/documents/{id}/publish",
        Route::ApiPublish,
    )
    .summary("Publish document")
    .description(
        "Publishes the document's text as the next version and archives the version it replaces. \
         A text already live is refused with 409 (`legalpages.already_live`); a draft holding it \
         is removed.",
    ),
    EndpointRoute::admin(
        HttpMethod::Get,
        "/b/legalpages/api/documents/{id}",
        Route::ApiGet,
    )
    .summary("Get document"),
    EndpointRoute::admin(
        HttpMethod::Patch,
        "/b/legalpages/api/documents/{id}",
        Route::ApiUpdate,
    )
    .summary("Update document")
    .description(
        "Edits a draft in place. Published and archived versions are never changed: an edit to \
         one is saved as a new draft of the same type. The response is that draft and `outcome` \
         is `draft_saved`. A draft holds a difference from the live text, so an edit that arrives \
         at the text already published leaves none: a draft edited back to it is removed \
         (`outcome` is `draft_removed`), an edit to any other version writes nothing (`unchanged`), \
         and the response is the published version, still with status 200.",
    )
    .input(request_schema_of::<UpdateDocumentRequest>)
    .output(response_schema_of::<SavedDocumentView>)
    .path_params(id_path_schema),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/legalpages/api/documents/{id}",
        Route::ApiDelete,
    )
    .summary("Delete document"),
];

/// Path-parameter schema for the `{id}` routes.
///
/// Hand-written rather than derived, the same way `tickets::id_path_schema`
/// is: every handler reads the id with `msg.var("id")` by name, so a struct
/// declared only to feed `request_schema_of::<T>` would have no runtime user.
/// `tests/openapi_snapshot.rs::path_placeholders_and_path_parameters_agree`
/// requires it of any published path that carries a `{…}` placeholder.
fn id_path_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id"],
        "properties": {
            "id": {
                "type": "string",
                "description": "Document identifier, as returned by the list endpoint."
            }
        }
    })
}

/// Config key: the public legal pages' background colour.
pub(crate) const BG_COLOR_KEY: &str = "IMPRESSPRESS__LEGALPAGES__BG_COLOR";
/// Config key: where the public legal pages' back button points.
pub(crate) const BACK_URL_KEY: &str = "IMPRESSPRESS__LEGALPAGES__BACK_URL";
/// Config key: custom footer HTML on the public legal pages.
pub(crate) const FOOTER_KEY: &str = "IMPRESSPRESS__LEGALPAGES__FOOTER";

/// The legalpages block's own declared config vars. Single source of truth for
/// both `BlockInfo::config_keys` and the admin settings page (rendered via
/// `ui::settings_form`, not a parallel tuple table that had drifted on the
/// `BG_COLOR` default).
pub(crate) fn config_vars() -> Vec<ConfigVar> {
    vec![
        ConfigVar::new(
            BG_COLOR_KEY,
            "Background color for public legal pages (empty = use design token default)",
            "",
        )
        .name("Background color")
        .input_type(InputType::Color)
        .optional(),
        ConfigVar::new(
            BACK_URL_KEY,
            "Back button URL in the header (e.g., your website homepage)",
            "/",
        )
        .name("Back button URL")
        .input_type(InputType::Url),
        ConfigVar::new(FOOTER_KEY, "Custom footer text (HTML allowed)", "")
            .name("Footer text")
            .input_type(InputType::Textarea)
            .optional(),
    ]
}

/// The document id `{id}` as the route table bound it, or the 400 a missing
/// one turns into. A message that never went through
/// `endpoint_match::dispatch` binds nothing and is refused here rather than
/// parsed out of the path.
fn document_id(msg: &Message) -> Result<&str, OutputStream> {
    crud::path_id(msg, "Document")
}

impl LegalPagesBlock {
    async fn handle_get_public(
        &self,
        ctx: &dyn Context,
        msg: &Message,
        doc_type: DocumentType,
    ) -> OutputStream {
        use wafer_core::clients::config;

        let chrome = async {
            Ok::<_, wafer_run::WaferError>((
                SiteConfig::load(ctx, msg).await?,
                config::get_default(ctx, BG_COLOR_KEY, "").await?,
                config::get_default(ctx, BACK_URL_KEY, "/").await?,
                config::get_default(ctx, FOOTER_KEY, "").await?,
                config::get_default(ctx, PRIMARY_COLOR_KEY, "").await?,
            ))
        };
        let (site, bg_color, back_url, custom_footer, primary_color) = match chrome.await {
            Ok(chrome) => chrome,
            Err(e) => return crud::db_error_internal(e, "legalpages: page config read failed"),
        };

        let published = match documents::find_published(ctx, doc_type).await {
            Ok(row) => row,
            Err(e) => {
                return crud::db_error_internal(e, "legalpages: published document read failed")
            }
        };

        let (title, content, version, meta) = match published {
            None => (
                doc_type.title().to_string(),
                markdown_to_html("This document is not published."),
                0,
                String::new(),
            ),
            Some(doc) => {
                // A row stored before blank titles were refused still gets a
                // heading and a tab title.
                let title = if doc.title.trim().is_empty() {
                    doc_type.title().to_string()
                } else {
                    doc.title
                };
                let content = markdown_to_html(&doc.content);
                let published_at = doc.published_at.unwrap_or_default();
                let meta = if published_at.is_empty() {
                    String::new()
                } else {
                    format!(
                        "Last updated: {}",
                        published_at.get(..10).unwrap_or(&published_at),
                    )
                };
                (title, content, doc.version, meta)
            }
        };

        let markup = render_legal_page(LegalPageInputs {
            site: &site,
            title: &title,
            content: &content,
            version,
            meta: &meta,
            back_url: &back_url,
            bg_color: &bg_color,
            primary_color: &primary_color,
            custom_footer: &custom_footer,
        });
        ResponseBuilder::new().body(
            markup.into_string().into_bytes(),
            "text/html; charset=utf-8",
        )
    }

    async fn handle_admin_list(&self, ctx: &dyn Context, msg: &Message) -> OutputStream {
        let (page, page_size, _) = msg.pagination_params(20);
        // A `?type=` outside the set is refused rather than answered with
        // an empty page: "no such document type" and "this type has no
        // documents" are different sentences and the client can act on only
        // one of them.
        let doc_type = match crud::enum_query::<DocumentType>(msg, "type") {
            Ok(value) => value,
            Err(resp) => return resp,
        };
        match documents::list_page(ctx, doc_type, page as i64, page_size as u32).await {
            Ok(page) => ok_json(&DocumentListView::from_page(&page)),
            Err(e) => crud::db_error_internal(e, "Database error"),
        }
    }

    async fn handle_admin_create(
        &self,
        ctx: &dyn Context,
        msg: &Message,
        input: InputStream,
    ) -> OutputStream {
        let raw = match input.collect_to_bytes().await {
            Ok(bytes) => bytes,
            Err(e) => return OutputStream::error(e),
        };
        let body: CreateDocumentRequest = match serde_json::from_slice(&raw) {
            Ok(b) => b,
            Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
        };

        // Shared with the admin editor's save handler in `pages.rs`.
        match service::create_draft(
            ctx,
            NewDraft {
                doc_type: body.doc_type,
                title: &body.title,
                content: &body.content,
                created_by: msg.user_id(),
            },
        )
        .await
        {
            Ok(saved) => saved_document(&saved),
            Err(e) => save_failed(e),
        }
    }

    async fn handle_admin_publish(&self, ctx: &dyn Context, msg: &Message) -> OutputStream {
        let id = match document_id(msg) {
            Ok(id) => id,
            Err(resp) => return resp,
        };

        // Fetch the document first: its `doc_type` drives version
        // computation and which published siblings get archived.
        let doc = match documents::get(ctx, id)
            .await
            .map_err(|e| crud::db_error(e, "Document not found", "Database error"))
            .and_then(|row| require_row(row, "Document not found"))
        {
            Ok(doc) => doc,
            Err(response) => return response,
        };

        match service::publish_document(
            ctx,
            service::PublishRequest {
                doc_type: doc.doc_type,
                doc_id: id,
                title: None,
                content: None,
                created_by: msg.user_id(),
            },
        )
        .await
        {
            Ok(published) => ok_json(&DocumentView::from_row(&published.row)),
            Err(e) => publish_failed(e),
        }
    }

    /// `GET /b/legalpages/api/documents/{id}`: the row.
    async fn handle_admin_get(&self, ctx: &dyn Context, msg: &Message) -> OutputStream {
        let id = match document_id(msg) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        match documents::get(ctx, id)
            .await
            .map_err(|e| crud::db_error(e, "Document not found", "Database error"))
            .and_then(|row| require_row(row, "Document not found"))
        {
            Ok(row) => ok_json(&DocumentView::from_row(&row)),
            Err(response) => response,
        }
    }

    /// `PATCH /b/legalpages/api/documents/{id}`: the document's text, by the
    /// one edit rule ([`service::edit_text`]): a draft is edited in place, an
    /// edit to a published or archived version becomes a new draft, an edit
    /// that arrives at the live text leaves none, and the response is the row
    /// that holds the text with what the save did.
    ///
    /// The body is a typed [`UpdateDocumentRequest`], not a column map. That
    /// is the B10 fix: the handler used to hand whatever arrived to
    /// `crud::update_record`, which writes every key as a column, so
    /// `{"status":"published"}` published a document without going through
    /// `service::publish_document` — and therefore without archiving the row
    /// that was published before it. `deny_unknown_fields` makes the refusal
    /// a 400 naming the field rather than a silently ignored key.
    async fn handle_admin_update(
        &self,
        ctx: &dyn Context,
        msg: &Message,
        input: InputStream,
    ) -> OutputStream {
        let id = match document_id(msg) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        let body: UpdateDocumentRequest = match crud::read_json_body(input).await {
            Ok(body) => body,
            Err(resp) => return resp,
        };
        let row = match documents::get(ctx, id)
            .await
            .map_err(|e| crud::db_error(e, "Document not found", "Database error"))
            .and_then(|row| require_row(row, "Document not found"))
        {
            Ok(row) => row,
            Err(response) => return response,
        };
        match service::edit_text(
            ctx,
            &row,
            body.title.as_deref(),
            body.content.as_deref(),
            msg.user_id(),
        )
        .await
        {
            Ok(saved) => saved_document(&saved),
            Err(e) => save_failed(e),
        }
    }

    /// `DELETE /b/legalpages/api/documents/{id}`.
    async fn handle_admin_delete(&self, ctx: &dyn Context, msg: &Message) -> OutputStream {
        let id = match document_id(msg) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        match documents::delete(ctx, id).await {
            Ok(()) => ok_json(&crud::Deleted::done()),
            Err(e) => crud::db_error(e, "Document not found", "Database error"),
        }
    }
}

/// The 400 for a blank title or content, for every surface that writes a
/// document's text. Its `code` says which field, so the editor can show the
/// message there.
fn blank_field(field: service::BlankField) -> OutputStream {
    OutputStream::error(
        WaferError::new(ErrorCode::InvalidArgument, field.message()).with_detail_code(field.code()),
    )
}

/// The response for a save, for the JSON API's two save endpoints.
fn saved_document(saved: &service::Saved) -> OutputStream {
    ok_json(&SavedDocumentView {
        document: DocumentView::from_row(saved.row()),
        outcome: saved.outcome(),
    })
}

/// The response for a draft that was not saved, for both save surfaces (the
/// editor's and the JSON API's).
fn save_failed(error: service::SaveError) -> OutputStream {
    match error {
        service::SaveError::Blank(field) => blank_field(field),
        service::SaveError::Db(e) => crud::db_error_internal(e, "Failed to save legal-page draft"),
    }
}

/// The error `code` of a publish refused because its text is already live:
/// the editor reports it as information, not as a failure.
const ALREADY_LIVE_CODE: &str = "legalpages.already_live";

/// The sentence for a publish refused because its text is already live.
fn already_live_message(version: i64, draft_removed: bool, draft: Option<&str>) -> String {
    let removed = if draft_removed {
        ", so the draft was removed"
    } else {
        ""
    };
    let other = draft.map_or_else(String::new, |id| {
        format!(". Publish the draft {id} to make its edit live")
    });
    format!("Nothing to publish: this text is already live as v{version}{removed}{other}")
}

/// The response for a publish that did not happen, for both publish
/// surfaces (the editor's and the JSON API's).
fn publish_failed(error: service::PublishError) -> OutputStream {
    use service::PublishError;
    match error {
        PublishError::Blank(field) => blank_field(field),
        PublishError::Removed => {
            crate::http::err_conflict("This draft was removed meanwhile, so nothing was published")
        }
        PublishError::WrongType => {
            err_bad_request("The document is not of the type being published")
        }
        PublishError::AlreadyPublished => crate::http::err_conflict(
            "This draft was published by someone else meanwhile; reload to see what is live",
        ),
        PublishError::AlreadyLive {
            live,
            draft_removed,
            draft,
        } => OutputStream::error(
            WaferError::new(
                ErrorCode::AlreadyExists,
                already_live_message(live.version, draft_removed, draft.as_deref()),
            )
            .with_detail_code(ALREADY_LIVE_CODE),
        ),
        PublishError::Contended => crate::http::err_conflict(
            "Other publishes of this document kept taking the next version; try again",
        ),
        PublishError::Db(e) => crud::db_error_internal(e, "Failed to publish legal page"),
    }
}

// ---------------------------------------------------------------------------
// Public page rendering
// ---------------------------------------------------------------------------

struct LegalPageInputs<'a> {
    site: &'a SiteConfig,
    title: &'a str,
    content: &'a str, // rendered HTML (output of markdown_to_html)
    version: i64,
    meta: &'a str,
    back_url: &'a str,
    bg_color: &'a str,      // empty string = use template default
    primary_color: &'a str, // empty string = use template default
    custom_footer: &'a str, // empty string = auto "© YEAR APP_NAME"
}

/// Render the legal-document body (title + meta + content) and delegate to
/// `templates::public_page` for the chrome.
fn render_legal_page(inputs: LegalPageInputs<'_>) -> Markup {
    let body = html! {
        div .public-page__head {
            h1 { (inputs.title) }
            @if !inputs.meta.is_empty() || inputs.version > 0 {
                div .public-page__meta {
                    @if !inputs.meta.is_empty() { span { (inputs.meta) } }
                    @if inputs.version > 0 {
                        span .public-page__version { "v" (inputs.version) }
                    }
                }
            }
        }
        div .public-page__content { (PreEscaped(inputs.content)) }
    };

    let footer_text = if !inputs.custom_footer.is_empty() {
        inputs.custom_footer.to_string()
    } else if !inputs.site.app_name.is_empty() {
        let year = chrono::Utc::now().format("%Y");
        format!(
            "\u{00a9} {} {}. All rights reserved.",
            year, inputs.site.app_name
        )
    } else {
        String::new()
    };
    let footer = if footer_text.is_empty() {
        None
    } else {
        // `custom_footer` allows admin-authored HTML; rendered with PreEscaped
        // here matches prior behavior. No user input on this path beyond what
        // the admin set.
        Some(html! { (PreEscaped(footer_text)) })
    };

    let bg_color = if inputs.bg_color.is_empty() {
        None
    } else {
        Some(inputs.bg_color)
    };
    let accent_color = if inputs.primary_color.is_empty() {
        None
    } else {
        Some(inputs.primary_color)
    };
    let back_url = if inputs.back_url.is_empty() {
        None
    } else {
        Some(inputs.back_url)
    };

    templates::public_page(
        templates::PublicPage {
            title: inputs.title,
            config: inputs.site,
            meta_description: None,
            back_url,
            bg_color,
            accent_color,
            footer,
        },
        body,
    )
}

/// Render admin-authored Markdown to HTML.
///
/// Uses `pulldown-cmark` with raw-HTML passthrough disabled (the default).
/// `<script>`, inline event handlers, and any other arbitrary HTML in the
/// source are emitted as escaped text rather than parsed — XSS-safe by
/// construction, replacing the previous ammonia sanitizer.
///
/// A table is wrapped in `.public-page__table`, the box a wide one scrolls in.
///
/// Link and image URLs are filtered at the event-stream level (before
/// HTML generation) so dangerous schemes like `javascript:` /
/// `JavaScript:` (case-insensitive), `data:`, and `vbscript:` are
/// rewritten to `#`. Matches ammonia's default behaviour of allowing
/// only `http`, `https`, `mailto`, `tel`, `ftp`, and `magnet`.
pub(super) fn markdown_to_html(input: &str) -> String {
    use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);

    // Filter raw HTML events (emitted as Event::Html or Event::InlineHtml)
    // so that `<script>` and other HTML in the source is not passed through,
    // then remap Link/Image dest_url through the scheme allow-list.
    let parser = Parser::new_ext(input, opts)
        .filter(|event| !matches!(event, Event::Html(_) | Event::InlineHtml(_)))
        .map(|event| match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => Event::Start(Tag::Link {
                link_type,
                dest_url: safe_url(dest_url),
                title,
                id,
            }),
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => Event::Start(Tag::Image {
                link_type,
                dest_url: safe_url(dest_url),
                title,
                id,
            }),
            other => other,
        })
        .flat_map(|event| match event {
            Event::Start(Tag::Table(_)) => [
                Some(Event::Html(CowStr::Borrowed(
                    r#"<div class="public-page__table">"#,
                ))),
                Some(event),
            ],
            Event::End(TagEnd::Table) => {
                [Some(event), Some(Event::Html(CowStr::Borrowed("</div>")))]
            }
            other => [Some(other), None],
        })
        .flatten();

    let mut out = String::with_capacity(input.len() + input.len() / 4);
    html::push_html(&mut out, parser);
    out
}

/// Allow-list URL schemes that ammonia's default config permitted.
/// Anything else (`javascript:`, `data:`, `vbscript:`, custom schemes)
/// becomes `#`. Scheme detection is case-insensitive per RFC 3986.
fn safe_url(url: pulldown_cmark::CowStr<'_>) -> pulldown_cmark::CowStr<'_> {
    const ALLOWED: &[&str] = &["http", "https", "mailto", "tel", "ftp", "magnet"];
    // Relative URLs (no scheme) are always safe.
    let scheme = match url.find(':') {
        Some(i) => &url[..i],
        None => return url,
    };
    // Fragment-only / query-only / path-only links never contain ':' at all
    // and were caught above. A leading `//` (protocol-relative URL) or `/`
    // (absolute path) starts with a non-alpha char, so won't match here.
    if !scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
    {
        return url;
    }
    if ALLOWED.iter().any(|s| scheme.eq_ignore_ascii_case(s)) {
        url
    } else {
        pulldown_cmark::CowStr::Borrowed("#")
    }
}

// ---------------------------------------------------------------------------
// Block trait implementation
// ---------------------------------------------------------------------------

crate::impresspress_feature_block! {
    /// Legal pages management with versioning and publishing (`impresspress/legalpages`).
    pub struct LegalPagesBlock;
    name: "impresspress/legalpages",
    info: |_this| {
        BlockInfo::new("impresspress/legalpages", "0.0.1", "http-handler@v1", "Legal pages management with versioning and publishing")
            .instance_mode(InstanceMode::Singleton)
            // `wafer-run/config`: `handle_get_public` reads this block's three
            // theming keys plus `WAFER_RUN_SHARED__PRIMARY_COLOR`, and
            // `SiteConfig::load` reads the shared site keys; without the
            // entry the runtime refuses every one of those calls and the
            // public page answers the refusal.
            .requires(vec![
                "wafer-run/database".into(),
                "wafer-run/config".into(),
                // The styles and scripts of its public pages.
                "impresspress/system".into(),
            ])
            .category(wafer_run::BlockCategory::Feature)
            .description("Legal document management with versioning and publishing. Create and manage terms of service, privacy policies, and other legal documents. Supports draft/published workflow with version tracking.")
            .endpoints(endpoint_match::declare(ROUTES))
            .config_keys(config_vars())
            .admin_url("/b/legalpages/admin")
            .can_disable(true)
            // Ships enabled. This is the value the boot seed has written since
            // it was introduced; the declaration used to say `false` and only
            // the seed table was read, so nothing observed the disagreement.
            // Whether legal pages *should* default off is a product decision
            // (spec 5.6), and changing this line now re-seeds every row that
            // an admin has not toggled.
            .default_enabled(true)
    },
    handle: |this, ctx, mut msg, input| {
        // Auth is enforced centrally by `route_to_block` from the declared
        // endpoint `AuthLevel` (public reads, admin everything else) — the
        // block holds no `is_admin` preamble. Dispatch matches the same
        // declared templates, extracting `{id}` into `req.param.id`.
        let route = match endpoint_match::resolve(ctx, &mut msg, ROUTES).await {
            Ok(route) => route,
            Err(not_found) => return not_found,
        };
        match route {
            Route::PublicTerms => this.handle_get_public(ctx, &msg, DocumentType::Terms).await,
            Route::PublicPrivacy => this.handle_get_public(ctx, &msg, DocumentType::Privacy).await,
            Route::EditorPrivacy => pages::editor_page(ctx, &msg, DocumentType::Privacy).await,
            Route::EditorTerms => pages::editor_page(ctx, &msg, DocumentType::Terms).await,
            Route::SettingsPage => pages::settings_page(ctx, &msg).await,
            Route::EndpointsPage => pages::endpoints_page(ctx, &msg).await,
            Route::AdminSave => pages::handle_save(ctx, &msg, input).await,
            Route::AdminRenderPreview => pages::handle_render_preview(ctx, input).await,
            Route::AdminPublish => pages::handle_publish(ctx, &msg, input).await,
            Route::ApiList => this.handle_admin_list(ctx, &msg).await,
            Route::ApiGet => this.handle_admin_get(ctx, &msg).await,
            Route::ApiCreate => this.handle_admin_create(ctx, &msg, input).await,
            Route::ApiPublish => this.handle_admin_publish(ctx, &msg).await,
            Route::ApiUpdate => this.handle_admin_update(ctx, &msg, input).await,
            Route::ApiDelete => this.handle_admin_delete(ctx, &msg).await,
        }
    },
    lifecycle: |_this, ctx, event| {
        // Applies the block's migrations and nothing else: no document is
        // seeded here, so Init reads nothing from the documents table on any
        // boot.
        crate::migration_helper::lifecycle_init(
            ctx,
            &event,
            &migrations::MIGRATIONS)
        .await
        .map(drop)
    },
}

/// A fresh install: a `TestContext` with the block's migrations applied
/// through the real runner, which leave no document, so a test writes exactly
/// the rows it reasons about. Shared by every test module in the block so the
/// fixture exists once.
#[cfg(test)]
pub(super) async fn test_ctx() -> crate::test_support::TestContext {
    let ctx = crate::test_support::TestContext::with_admin()
        .await
        .running_as(crate::blocks::legalpages::LegalPagesBlock::BLOCK_NAME);
    crate::migration_helper::apply_migrations(&ctx, &migrations::MIGRATIONS)
        .await
        .expect("apply legalpages migrations");
    ctx
}

/// One stored document in whichever status the test needs, built the way the
/// block builds one: a draft, optionally put straight into a published or
/// archived state as `version` (a draft is unnumbered and ignores it), with
/// nothing archived around it. Nothing outside `repo::documents` spells the
/// table.
#[cfg(test)]
pub(super) async fn seed_doc(
    ctx: &dyn Context,
    doc_type: DocumentType,
    title: &str,
    status: contracts::DocumentStatus,
    version: i64,
) -> documents::DocumentRow {
    use contracts::DocumentStatus;

    let draft = documents::insert_draft(
        ctx,
        NewDraft {
            doc_type,
            title,
            content: "body",
            created_by: "seed",
        },
    )
    .await
    .expect("seed draft");

    match status {
        DocumentStatus::Draft => draft,
        DocumentStatus::Published | DocumentStatus::Archived => {
            documents::set_state_for_test(ctx, &draft.id, status, version)
                .await
                .expect("seed status")
        }
    }
}

/// The document `id`, which the caller knows exists.
#[cfg(test)]
pub(super) async fn stored(ctx: &dyn Context, id: &str) -> documents::DocumentRow {
    documents::get(ctx, id)
        .await
        .expect("read document")
        .expect("the document exists")
}

/// Every way a legalpages write used to be lost, each pinned as a regression.
///
/// Three of them are review bug B10: the generic PATCH that applied `status`
/// and so bypassed `service::publish_document`, the save handler that read a
/// lookup *error* as "create a new draft", and the Init seed that re-ran on a
/// count error. Two more are the errors the publish path swallowed: a
/// `latest_version` read that answered `0` on failure, and an archive pass
/// that logged its failures at `warn` and answered `200`.
#[cfg(test)]
mod write_loss_tests {
    use wafer_run::{Block as _, InputStream, LifecycleEvent, LifecycleType};

    use super::{contracts::DocumentStatus, *};
    use crate::test_support::{admin_msg, output_http_status, FailingDbOpContext};

    /// Every document of `doc_type` currently in `published`, by id.
    async fn published_ids(ctx: &dyn Context, doc_type: DocumentType) -> Vec<String> {
        let mut ids: Vec<String> = documents::list_published(ctx, doc_type)
            .await
            .expect("list published")
            .into_iter()
            .map(|row| row.id)
            .collect();
        ids.sort();
        ids
    }

    async fn row_count(ctx: &dyn Context) -> i64 {
        documents::count(ctx).await.expect("count rows")
    }

    /// B10, defect 1. `PATCH /b/legalpages/api/documents/{id}` applies the
    /// request body as a column map, so a client can set `status` directly
    /// and skip `service::publish_document` — which is the only code that
    /// archives the previously published sibling. The doc type is then left
    /// with two rows claiming to be published, and the public page shows
    /// whichever sorts first.
    #[tokio::test]
    async fn patch_cannot_write_the_status_column() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Draft Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let out = LegalPagesBlock::new()
            .handle(
                &ctx,
                admin_msg(
                    "update",
                    &format!("/b/legalpages/api/documents/{}", draft.id),
                ),
                InputStream::from_bytes(br#"{"status":"published"}"#.to_vec()),
            )
            .await;

        let status = output_http_status(out).await;
        assert_eq!(
            published_ids(&ctx, DocumentType::Terms).await,
            vec![live.id],
            "publish must stay the only transition into `published`"
        );
        assert_eq!(
            status, 400,
            "PATCH must refuse a body that names a column it does not own"
        );
    }

    /// B10, defect 2. `handle_save` mapped the lookup's `Err(_)` onto "create
    /// a new draft", so a transient read failure silently forked the document
    /// the admin was editing into a second row instead of reporting.
    #[tokio::test]
    async fn save_reports_a_failed_lookup_instead_of_forking_the_document() {
        let ctx = test_ctx().await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Draft Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.get", documents::TABLE)]);
        let body = serde_json::to_vec(&serde_json::json!({
            "doc_type": "terms",
            "title": "Draft Terms",
            "content": "edited",
            "doc_id": draft.id,
            "version": 1,
        }))
        .expect("serialize save body");

        let out = pages::handle_save(
            &failing,
            &admin_msg("create", "/b/legalpages/admin/save"),
            InputStream::from_bytes(body),
        )
        .await;

        let status = output_http_status(out).await;
        assert_eq!(
            row_count(&ctx).await,
            1,
            "the failed save must not have created a second document"
        );
        assert_eq!(
            status, 500,
            "a failed lookup must be reported, not read as `create a new draft`"
        );
    }

    /// B10, defect 3, was the Init seed reading its "is the table already
    /// seeded?" count through `unwrap_or(0)`, so a count that failed seeded a
    /// duplicate set of documents. Init seeds no document: it neither reads
    /// nor writes the documents table.
    /// On the very state the old seed acted on, a migrated database whose
    /// table is empty, Init seeds nothing; and with every read of the table
    /// failing, Init still succeeds. Any Init seed restored, counting or
    /// probing, fails the first half, because the table is empty; the second
    /// pins that Init depends on no read of the table at all.
    #[tokio::test]
    async fn init_reads_nothing_from_the_documents_table() {
        let ctx = test_ctx().await;
        let init = || LifecycleEvent {
            event_type: LifecycleType::Init,
            data: Vec::new(),
        };

        LegalPagesBlock::new()
            .lifecycle(&ctx, init())
            .await
            .expect("Init");
        assert_eq!(
            row_count(&ctx).await,
            0,
            "Init must not seed: deleting every document is final once 003 has run"
        );

        let failing = FailingDbOpContext::new(
            ctx.clone(),
            vec![
                ("database.count", documents::TABLE),
                ("database.list", documents::TABLE),
                ("database.get", documents::TABLE),
            ],
        );

        LegalPagesBlock::new()
            .lifecycle(&failing, init())
            .await
            .expect("Init reads no document, so a failing read cannot fail it");
        assert_eq!(row_count(&ctx).await, 0);
    }

    /// A `latest_version` that could not be read used to answer `0`, so the
    /// next publish restarted the type at version 1 — and then, because the
    /// publish itself succeeded, archived the real live document behind it.
    /// The read now reports and nothing moves.
    #[tokio::test]
    async fn a_failed_version_read_stops_the_publish() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            5,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Next Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", documents::TABLE)]);
        let result = service::publish_document(
            &failing,
            service::PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &draft.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
        )
        .await;

        assert!(
            result.is_err(),
            "a version read that failed must not be read as `this type has no versions`"
        );
        let untouched = stored(&ctx, &live.id).await;
        assert_eq!(untouched.status, DocumentStatus::Published);
        assert_eq!(untouched.version, 5);
        assert_eq!(stored(&ctx, &draft.id).await.status, DocumentStatus::Draft);
    }

    /// The archive runs after the new version is live, so a failure there
    /// leaves the type with two published rows. That is the caller's error —
    /// an operator has to be told — and the newer one is still the live one,
    /// because the archive only ever names lower numbers and every reader
    /// takes the highest-numbered published row.
    #[tokio::test]
    async fn a_failed_archive_pass_surfaces_and_the_new_version_is_live() {
        let ctx = test_ctx().await;
        let old = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            5,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Next Terms",
            DocumentStatus::Draft,
            0,
        )
        .await;

        // The draft's publish is `database.update_where_count`; the archive
        // is the `database.update_where` that follows it.
        let failing = FailingDbOpContext::new(
            ctx.clone(),
            vec![("database.update_where", documents::TABLE)],
        );
        let result = service::publish_document(
            &failing,
            service::PublishRequest {
                doc_type: DocumentType::Terms,
                doc_id: &draft.id,
                title: None,
                content: None,
                created_by: "admin_1",
            },
        )
        .await;

        assert!(
            result.is_err(),
            "an archive pass that failed must be reported, not logged and answered 200"
        );
        assert_eq!(
            stored(&ctx, &old.id).await.status,
            DocumentStatus::Published
        );
        let live = documents::find_published(&ctx, DocumentType::Terms)
            .await
            .expect("read live")
            .expect("a live version");
        assert_eq!((live.id, live.version), (draft.id, 6));
    }

    /// A PATCH never changes a published or archived version: the edit lands
    /// in a new draft of the same type, which is what the response is.
    #[tokio::test]
    async fn patch_on_a_published_or_archived_version_lands_in_a_new_draft() {
        let ctx = test_ctx().await;
        for (status, version) in [
            (DocumentStatus::Published, 7),
            (DocumentStatus::Archived, 6),
        ] {
            let kept = seed_doc(&ctx, DocumentType::Terms, "Kept Terms", status, version).await;

            let out = LegalPagesBlock::new()
                .handle(
                    &ctx,
                    admin_msg(
                        "update",
                        &format!("/b/legalpages/api/documents/{}", kept.id),
                    ),
                    InputStream::from_bytes(br#"{"content":"an edit"}"#.to_vec()),
                )
                .await;
            let body = crate::test_support::output_json(out).await;

            let draft_id = body["id"].as_str().expect("the response is a record");
            assert_ne!(draft_id, kept.id, "{status:?}");
            let draft = stored(&ctx, draft_id).await;
            assert_eq!(draft.status, DocumentStatus::Draft);
            assert_eq!(draft.version, 0);
            assert_eq!(draft.doc_type, DocumentType::Terms);
            assert_eq!(
                draft.title, "Kept Terms",
                "an absent field starts from the version"
            );
            assert_eq!(draft.content, "an edit");
            assert_eq!(
                stored(&ctx, &kept.id).await,
                kept,
                "{status:?} is unchanged"
            );
        }
    }

    /// The editor's Save follows the same rule for an archived version.
    #[tokio::test]
    async fn saving_an_archived_version_creates_a_draft() {
        let ctx = test_ctx().await;
        let old = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Old",
            DocumentStatus::Archived,
            1,
        )
        .await;

        let body = serde_json::to_vec(&serde_json::json!({
            "doc_type": "terms",
            "title": "Old",
            "content": "an edit",
            "doc_id": old.id,
        }))
        .expect("serialize save body");
        let out = pages::handle_save(
            &ctx,
            &admin_msg("create", "/b/legalpages/admin/save"),
            InputStream::from_bytes(body),
        )
        .await;
        assert_eq!(output_http_status(out).await, 200);
        assert_eq!(stored(&ctx, &old.id).await, old);
        assert_eq!(row_count(&ctx).await, 2);
    }

    /// The typed PATCH still does what a PATCH is for.
    #[tokio::test]
    async fn patch_updates_the_text_and_nothing_else() {
        let ctx = test_ctx().await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Draft Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let out = LegalPagesBlock::new()
            .handle(
                &ctx,
                admin_msg(
                    "update",
                    &format!("/b/legalpages/api/documents/{}", draft.id),
                ),
                InputStream::from_bytes(br#"{"title":"Revised Terms"}"#.to_vec()),
            )
            .await;
        assert_eq!(output_http_status(out).await, 200);

        let after = stored(&ctx, &draft.id).await;
        assert_eq!(after.title, "Revised Terms");
        assert_eq!(after.content, draft.content, "content was not sent");
        assert_eq!(after.status, DocumentStatus::Draft);
        assert_eq!(after.version, draft.version);
    }

    /// `version` is refused by name for the same reason `status` is: neither
    /// is a column this endpoint owns.
    #[tokio::test]
    async fn patch_cannot_write_the_version_column() {
        let ctx = test_ctx().await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Draft Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        let out = LegalPagesBlock::new()
            .handle(
                &ctx,
                admin_msg(
                    "update",
                    &format!("/b/legalpages/api/documents/{}", draft.id),
                ),
                InputStream::from_bytes(br#"{"version":99}"#.to_vec()),
            )
            .await;

        assert_eq!(output_http_status(out).await, 400);
        assert_eq!(stored(&ctx, &draft.id).await.version, 0);
    }

    /// The editor's save handler on a *published* document still forks a new
    /// draft rather than editing the live text — the `Ok(Some)` branch that
    /// the three-way match had to keep.
    #[tokio::test]
    async fn saving_a_published_document_creates_a_draft() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live Terms",
            DocumentStatus::Published,
            2,
        )
        .await;

        let body = serde_json::to_vec(&serde_json::json!({
            "doc_type": "terms",
            "title": "Live Terms",
            "content": "an edit",
            "doc_id": live.id,
            "version": 2,
        }))
        .expect("serialize save body");
        let out = pages::handle_save(
            &ctx,
            &admin_msg("create", "/b/legalpages/admin/save"),
            InputStream::from_bytes(body),
        )
        .await;
        assert_eq!(output_http_status(out).await, 200);

        assert_eq!(row_count(&ctx).await, 2, "a new draft was created");
        let untouched = stored(&ctx, &live.id).await;
        assert_eq!(untouched.status, DocumentStatus::Published);
        assert_eq!(untouched.content, "body", "the live text is untouched");
    }

    /// Saving a *draft* edits it in place. Two saves in a row must leave one
    /// row, not three.
    #[tokio::test]
    async fn saving_a_draft_edits_it_in_place() {
        let ctx = test_ctx().await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Draft Terms",
            DocumentStatus::Draft,
            1,
        )
        .await;

        for text in ["first edit", "second edit"] {
            let body = serde_json::to_vec(&serde_json::json!({
                "doc_type": "terms",
                "title": "Draft Terms",
                "content": text,
                "doc_id": draft.id,
                "version": 1,
            }))
            .expect("serialize save body");
            let out = pages::handle_save(
                &ctx,
                &admin_msg("create", "/b/legalpages/admin/save"),
                InputStream::from_bytes(body),
            )
            .await;
            assert_eq!(output_http_status(out).await, 200);
        }

        assert_eq!(row_count(&ctx).await, 1);
        assert_eq!(stored(&ctx, &draft.id).await.content, "second edit");
    }

    /// Both surfaces that resolve "the published document of this type" now
    /// go through one repo function, so a type that legacy data left with two
    /// published rows resolves to the same one on both. `version` desc is the
    /// order that answers "the latest published version".
    #[tokio::test]
    async fn the_public_page_and_the_editor_agree_on_which_row_is_published() {
        use crate::test_support::{anon_msg, output_html};

        let ctx = test_ctx().await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Older Terms",
            DocumentStatus::Published,
            1,
        )
        .await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Newer Terms",
            DocumentStatus::Published,
            9,
        )
        .await;

        let public = output_html(
            LegalPagesBlock::new()
                .handle(
                    &ctx,
                    anon_msg("retrieve", "/b/legalpages/terms"),
                    InputStream::from_bytes(Vec::new()),
                )
                .await,
        )
        .await;
        assert!(public.contains("Newer Terms"), "{public}");

        let editor = output_html(
            pages::editor_page(
                &ctx,
                &admin_msg("retrieve", "/b/legalpages/admin/terms"),
                DocumentType::Terms,
            )
            .await,
        )
        .await;
        assert!(editor.contains("Newer Terms"), "{editor}");
    }

    /// The public page's theming comes out of config, so the block has to be
    /// allowed to call the config block.
    ///
    /// Found by the requires sweep that Bug 2 (the files block calling
    /// `wafer-run/crypto` undeclared) prompted: this block reads four config
    /// keys in `handle_get_public` while `info().requires` named only
    /// `wafer-run/database`, so the runtime refused every one of those calls
    /// at the `call_block` boundary and the page rendered unthemed. A refused
    /// read now fails the page instead, so without the entry this test sees
    /// an error rather than an unthemed page.
    ///
    /// The fixture must run as the block (`running_as`) or the bug is
    /// invisible here exactly as it was invisible in CI: the fixture's own
    /// frame is unrestricted.
    #[tokio::test]
    async fn the_public_page_reads_its_theming_config() {
        use crate::test_support::{anon_msg, output_html};

        let mut ctx = test_ctx().await;
        ctx.set_config(BG_COLOR_KEY, "#123456");
        let ctx = ctx.running_as(LegalPagesBlock::BLOCK_NAME);
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Published Terms",
            DocumentStatus::Published,
            1,
        )
        .await;

        let html = output_html(
            LegalPagesBlock::new()
                .handle(
                    &ctx,
                    anon_msg("retrieve", "/b/legalpages/terms"),
                    InputStream::from_bytes(Vec::new()),
                )
                .await,
        )
        .await;

        assert!(
            html.contains("#123456"),
            "the configured background colour must reach the rendered page: {html}"
        );
    }
}

/// What the block does not store — a blank title or content, a draft or a
/// version of the text already live — on every surface that writes a
/// document, through the block's dispatch.
#[cfg(test)]
mod refusal_tests {
    use serde_json::json;
    use wafer_run::{Block, InputStream};

    use super::*;
    use crate::{
        blocks::legalpages::contracts::DocumentStatus,
        test_support::{admin_msg, anon_msg, output_html, TestContext},
    };

    /// Dispatch a JSON request; the HTTP status and the JSON body.
    async fn send(
        ctx: &TestContext,
        action: &str,
        path: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let out = LegalPagesBlock::new()
            .handle(
                ctx,
                admin_msg(action, path),
                InputStream::from_bytes(body.to_string().into_bytes()),
            )
            .await;
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        let body = serde_json::from_slice(&parts.body).unwrap_or_else(|e| {
            panic!(
                "{path}: not JSON ({e}): {:?}",
                String::from_utf8_lossy(&parts.body)
            )
        });
        (parts.status, body)
    }

    /// Every document as stored, for comparing before and after.
    async fn all(ctx: &TestContext) -> Vec<documents::DocumentRow> {
        documents::list_page(ctx, None, 1, 100)
            .await
            .expect("list")
            .rows
    }

    #[tokio::test]
    async fn a_blank_title_or_content_is_refused_on_every_surface() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Privacy,
            "Live",
            DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Privacy,
            "Draft",
            DocumentStatus::Draft,
            0,
        )
        .await;
        let before = all(&ctx).await;

        for (title, content, code, message) in [
            ("", "text", "legalpages.title_required", "Enter a title"),
            (
                "  \t ",
                "text",
                "legalpages.title_required",
                "Enter a title",
            ),
            (
                "Title",
                "",
                "legalpages.content_required",
                "Enter the content",
            ),
            (
                "Title",
                " \n\n ",
                "legalpages.content_required",
                "Enter the content",
            ),
        ] {
            let editor = |doc_id: &str| json!({"doc_type": "privacy", "doc_id": doc_id, "title": title, "content": content});
            let patch = json!({"title": title, "content": content});
            for (action, path, body) in [
                ("create", "/b/legalpages/admin/save".to_string(), editor("")),
                (
                    "create",
                    "/b/legalpages/admin/save".to_string(),
                    editor(&draft.id),
                ),
                (
                    "create",
                    "/b/legalpages/admin/save".to_string(),
                    editor(&live.id),
                ),
                (
                    "create",
                    "/b/legalpages/admin/publish".to_string(),
                    editor(""),
                ),
                (
                    "create",
                    "/b/legalpages/admin/publish".to_string(),
                    editor(&draft.id),
                ),
                (
                    "create",
                    "/b/legalpages/admin/publish".to_string(),
                    editor(&live.id),
                ),
                (
                    "create",
                    "/b/legalpages/api/documents".to_string(),
                    editor(""),
                ),
                (
                    "update",
                    format!("/b/legalpages/api/documents/{}", draft.id),
                    patch.clone(),
                ),
                (
                    "update",
                    format!("/b/legalpages/api/documents/{}", live.id),
                    patch.clone(),
                ),
            ] {
                let (status, answer) = send(&ctx, action, &path, body.clone()).await;
                assert_eq!(status, 400, "{path} {body}: {answer}");
                assert_eq!(answer["code"], code, "{path} {body}: {answer}");
                assert_eq!(answer["message"], message, "{path} {body}: {answer}");
            }
        }
        assert_eq!(all(&ctx).await, before, "a refusal writes nothing");
    }

    /// The JSON publish sends no text, so what it checks is the stored one: a
    /// blank draft from before the rule stays unpublished.
    #[tokio::test]
    async fn a_blank_draft_already_stored_is_not_published() {
        let ctx = test_ctx().await;
        let draft = documents::insert_draft(
            &ctx,
            NewDraft {
                doc_type: DocumentType::Terms,
                title: "Terms",
                content: "",
                created_by: "seed",
            },
        )
        .await
        .expect("a legacy blank draft");
        let path = format!("/b/legalpages/api/documents/{}/publish", draft.id);
        let (status, answer) = send(&ctx, "update", &path, json!({})).await;
        assert_eq!(
            (status, &answer["code"]),
            (400, &json!("legalpages.content_required")),
            "{answer}"
        );
        assert_eq!(stored(&ctx, &draft.id).await, draft);
    }

    /// Publishing what is already live makes no version, whichever row the
    /// editor holds and however the browser normalised the text; a real edit
    /// still publishes.
    #[tokio::test]
    async fn publishing_the_live_text_makes_no_version_and_says_so() {
        let ctx = test_ctx().await;
        let publish = |doc_id: String, content: &'static str| {
            let ctx = &ctx;
            async move {
                send(
                    ctx,
                    "create",
                    "/b/legalpages/admin/publish",
                    json!({"doc_type": "terms", "doc_id": doc_id, "title": "Terms", "content": content}),
                )
                .await
            }
        };
        let (status, first) = publish(String::new(), "\r\n## Use\r\n\r\nText.\r\n").await;
        assert_eq!((status, &first["version"]), (200, &json!(1)), "{first}");
        let live_id = first["doc_id"].as_str().expect("doc_id").to_string();

        let before = all(&ctx).await;
        for doc_id in [live_id.clone(), String::new()] {
            let (status, answer) = publish(doc_id.clone(), "## Use\n\nText.\n").await;
            assert_eq!(status, 409, "{doc_id:?}: {answer}");
            assert_eq!(answer["code"], ALREADY_LIVE_CODE, "{answer}");
            assert_eq!(
                answer["message"],
                "Nothing to publish: this text is already live as v1"
            );
            // Where the editor goes from there: the live version.
            assert_eq!(
                (&answer["doc_id"], &answer["status"], &answer["version"]),
                (&json!(live_id), &json!("published"), &json!(1)),
                "{answer}"
            );
        }
        assert_eq!(all(&ctx).await, before, "a refusal writes nothing");

        // Leading spaces on a line are Markdown, not noise.
        let (status, second) = publish(live_id, "## Use\n\n    Text.").await;
        assert_eq!((status, &second["version"]), (200, &json!(2)), "{second}");
    }

    /// The editor's request body for a Terms text.
    fn terms(doc_id: &str, title: &str, content: &str) -> serde_json::Value {
        json!({"doc_type": "terms", "doc_id": doc_id, "title": title, "content": content})
    }

    /// Saving the live text, from the live version, stores nothing and says
    /// so, on every save surface; the editor stays on the published version.
    #[tokio::test]
    async fn saving_the_live_text_writes_nothing_and_says_so() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Published,
            2,
        )
        .await;
        let before = all(&ctx).await;

        for (doc_id, content) in [(live.id.as_str(), "body"), ("", "body\r\n")] {
            let (status, answer) = send(
                &ctx,
                "create",
                "/b/legalpages/admin/save",
                terms(doc_id, "Terms", content),
            )
            .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["outcome"], "unchanged", "{answer}");
            assert_eq!(
                answer["message"],
                "No changes to save: this is the text live as v2."
            );
            assert_eq!(
                (&answer["doc_id"], &answer["status"], &answer["version"]),
                (&json!(live.id), &json!("published"), &json!(2)),
                "{answer}"
            );
        }

        let document = format!("/b/legalpages/api/documents/{}", live.id);
        for (action, path, body) in [
            (
                "create",
                "/b/legalpages/api/documents",
                terms("", "Terms", "body"),
            ),
            ("update", &document, json!({"content": "body\n"})),
            ("update", &document, json!({})),
        ] {
            let (status, answer) = send(&ctx, action, path, body.clone()).await;
            assert_eq!(status, 200, "{action} {body}: {answer}");
            assert_eq!(answer["outcome"], "unchanged", "{action} {body}: {answer}");
            assert_eq!(answer["id"], json!(live.id), "{action} {body}: {answer}");
            assert_eq!(answer["data"]["status"], "published", "{answer}");
        }
        assert_eq!(all(&ctx).await, before);
        assert_eq!(all(&ctx).await.len(), 1, "no draft was made");
    }

    /// The live text's own draft does not outlive the edit that arrives back
    /// at it, whichever surface saves; the editor page then shows the
    /// published version.
    #[tokio::test]
    async fn a_draft_edited_back_to_the_live_text_is_removed() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Published,
            2,
        )
        .await;
        for through_the_api in [false, true] {
            let (status, draft) = send(
                &ctx,
                "create",
                "/b/legalpages/admin/save",
                terms(&live.id, "Terms", "an edit"),
            )
            .await;
            assert_eq!(status, 200, "{draft}");
            assert_eq!(
                (&draft["outcome"], &draft["status"]),
                (&json!("draft_saved"), &json!("draft")),
                "{draft}"
            );
            let draft_id = draft["doc_id"].as_str().expect("doc_id").to_string();
            assert_ne!(draft_id, live.id);

            if through_the_api {
                let path = format!("/b/legalpages/api/documents/{draft_id}");
                let (status, answer) =
                    send(&ctx, "update", &path, json!({"content": "body"})).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["outcome"], "draft_removed", "{answer}");
                assert_eq!(answer["id"], json!(live.id), "{answer}");
            } else {
                let (status, answer) = send(
                    &ctx,
                    "create",
                    "/b/legalpages/admin/save",
                    terms(&draft_id, "Terms", "body"),
                )
                .await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["outcome"], "draft_removed", "{answer}");
                assert_eq!(
                    answer["message"],
                    "This is the text already live as v2, so the draft was removed."
                );
                assert_eq!(
                    (&answer["doc_id"], &answer["status"], &answer["version"]),
                    (&json!(live.id), &json!("published"), &json!(2)),
                    "{answer}"
                );
            }
            assert_eq!(
                all(&ctx).await,
                std::slice::from_ref(&live),
                "only the live version"
            );

            let page = output_html(
                LegalPagesBlock::new()
                    .handle(
                        &ctx,
                        admin_msg("retrieve", "/b/legalpages/admin/terms"),
                        InputStream::empty(),
                    )
                    .await,
            )
            .await;
            assert!(
                page.contains(&format!(r#"data-doc-id="{}""#, live.id)),
                "{page}"
            );
        }
    }

    /// A draft that shows the live text all the same (stored before the rule,
    /// or by a race) goes with the publish that is refused for it, so the
    /// refusal is not the document's last word.
    #[tokio::test]
    async fn a_refused_publish_removes_the_draft_that_shows_the_live_text() {
        for through_the_api in [false, true] {
            let ctx = test_ctx().await;
            let live = seed_doc(
                &ctx,
                DocumentType::Terms,
                "Terms",
                DocumentStatus::Published,
                2,
            )
            .await;
            let twin = seed_doc(&ctx, DocumentType::Terms, "Terms", DocumentStatus::Draft, 0).await;
            let editor = terms(&twin.id, "Terms", "body");
            let by_id = format!("/b/legalpages/api/documents/{}/publish", twin.id);
            let (action, path, body) = if through_the_api {
                ("update", by_id.as_str(), json!({}))
            } else {
                ("create", "/b/legalpages/admin/publish", editor.clone())
            };
            let (status, answer) = send(&ctx, action, path, body).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(answer["code"], ALREADY_LIVE_CODE, "{answer}");
            assert_eq!(
                answer["message"],
                "Nothing to publish: this text is already live as v2, so the draft was removed"
            );
            assert_eq!(
                all(&ctx).await,
                std::slice::from_ref(&live),
                "the draft is gone"
            );

            // The editor still open on the removed draft gets the same answer.
            let (status, answer) =
                send(&ctx, "create", "/b/legalpages/admin/publish", editor).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                answer["message"],
                "Nothing to publish: this text is already live as v2"
            );
            assert_eq!(all(&ctx).await, [live], "no draft is left");
        }
    }

    /// Publishing the live version while a draft waits points at that draft,
    /// but not at one that holds nothing.
    #[tokio::test]
    async fn a_refused_publish_points_only_at_a_draft_that_differs() {
        let ctx = test_ctx().await;
        let live = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Published,
            2,
        )
        .await;
        let edit = seed_doc(&ctx, DocumentType::Terms, "Edit", DocumentStatus::Draft, 0).await;
        let twin = seed_doc(&ctx, DocumentType::Terms, "Terms", DocumentStatus::Draft, 0).await;
        let path = format!("/b/legalpages/api/documents/{}/publish", live.id);
        let (status, answer) = send(&ctx, "update", &path, json!({})).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            answer["message"],
            format!(
                "Nothing to publish: this text is already live as v2. Publish the draft {} to \
                 make its edit live",
                edit.id
            )
        );
        assert_eq!(documents::get(&ctx, &twin.id).await.expect("read"), None);
        assert_eq!(stored(&ctx, &edit.id).await, edit);
    }

    /// An archived version saved unchanged is how an old text comes back: a
    /// draft when it differs from the live one, nothing when it does not. And
    /// with nothing live, a first draft stands whatever its text.
    #[tokio::test]
    async fn an_archived_version_saved_unchanged_is_a_draft_when_it_differs_from_live() {
        let ctx = test_ctx().await;
        let old = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Old",
            DocumentStatus::Archived,
            1,
        )
        .await;
        let same = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Archived,
            2,
        )
        .await;
        for (live, expected) in [(false, "draft_saved"), (true, "unchanged")] {
            if live {
                seed_doc(
                    &ctx,
                    DocumentType::Terms,
                    "Terms",
                    DocumentStatus::Published,
                    3,
                )
                .await;
            }
            for (row, expected) in [(&old, "draft_saved"), (&same, expected)] {
                let before = all(&ctx).await.len();
                let (status, answer) = send(
                    &ctx,
                    "create",
                    "/b/legalpages/admin/save",
                    terms(&row.id, &row.title, &row.content),
                )
                .await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["outcome"], expected, "{}: {answer}", row.title);
                let added = usize::from(expected == "draft_saved");
                assert_eq!(all(&ctx).await.len(), before + added, "{answer}");
                assert_eq!(stored(&ctx, &row.id).await, *row);
            }
        }
    }

    /// A version published with a title of spaces, before such titles were
    /// refused, is shown under the document's own name.
    #[tokio::test]
    async fn a_live_version_with_a_title_of_spaces_gets_the_documents_name() {
        let ctx = test_ctx().await;
        seed_doc(
            &ctx,
            DocumentType::Privacy,
            "   ",
            DocumentStatus::Published,
            4,
        )
        .await;
        let html = output_html(
            LegalPagesBlock::new()
                .handle(
                    &ctx,
                    anon_msg("retrieve", "/b/legalpages/privacy"),
                    InputStream::empty(),
                )
                .await,
        )
        .await;
        assert!(html.contains("<h1>Privacy policy</h1>"), "{html}");
        assert!(html.contains("<title>Privacy policy"), "{html}");
    }
}

/// What a publish answers when the ground moves under it: another request
/// between its read of the draft and its write, or a database that fails once
/// the new version is live. Through the block's dispatch.
#[cfg(test)]
mod publish_race_tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value};
    use wafer_run::{Block, InputStream};

    use super::*;
    use crate::{
        blocks::legalpages::contracts::DocumentStatus,
        test_support::{admin_msg, FailingDbOpContext, TestContext},
    };

    /// One request to the block: action, path and JSON body.
    type Request = (&'static str, String, Value);

    /// The HTTP status and JSON body the block answers `request` with.
    async fn send(ctx: &dyn Context, request: Request) -> (u16, Value) {
        let (action, path, body) = request;
        let out = LegalPagesBlock::new()
            .handle(
                ctx,
                admin_msg(action, &path),
                InputStream::from_bytes(body.to_string().into_bytes()),
            )
            .await;
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        let body = serde_json::from_slice(&parts.body).expect("a JSON body");
        (parts.status, body)
    }

    fn editor(action: &str, doc_id: &str, title: &str, content: &str) -> Request {
        (
            "create",
            format!("/b/legalpages/admin/{action}"),
            json!({"doc_type": "terms", "doc_id": doc_id, "title": title, "content": content}),
        )
    }

    fn publish_by_id(doc_id: &str) -> Request {
        (
            "update",
            format!("/b/legalpages/api/documents/{doc_id}/publish"),
            json!({}),
        )
    }

    /// A context on which another tab's request is served, whole, just before
    /// the first write that would publish a draft: after everything that
    /// publish read, before what it writes.
    #[derive(Clone)]
    struct Meanwhile {
        inner: TestContext,
        request: Arc<Mutex<Option<Request>>>,
    }

    impl Meanwhile {
        fn new(inner: &TestContext, request: Request) -> Self {
            Self {
                inner: inner.clone(),
                request: Arc::new(Mutex::new(Some(request))),
            }
        }
    }

    #[async_trait::async_trait]
    impl Context for Meanwhile {
        fn check_resource_access(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> Result<(), WaferError> {
            self.inner
                .check_resource_access(resource, resource_type, access)
        }

        fn resource_access_admitted(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> bool {
            self.inner
                .resource_access_admitted(resource, resource_type, access)
        }

        async fn call_block(&self, name: &str, msg: Message, input: InputStream) -> OutputStream {
            if name == "wafer-run/database" && msg.action() == "database.update_guarded" {
                let request = self.request.lock().expect("not poisoned").take();
                if let Some(request) = request {
                    let (status, answer) = send(&self.inner, request).await;
                    assert_eq!(status, 200, "the other tab's request: {answer}");
                }
            }
            self.inner.call_block(name, msg, input).await
        }

        fn is_cancelled(&self) -> bool {
            self.inner.is_cancelled()
        }

        fn registered_blocks(&self) -> &[Arc<BlockInfo>] {
            self.inner.registered_blocks()
        }

        fn config_get(&self, key: &str) -> Option<&str> {
            self.inner.config_get(key)
        }

        fn clone_arc(&self) -> Arc<dyn Context> {
            Arc::new(self.clone())
        }
    }

    /// Terms live as v2 with the text `body`, and a draft of another title.
    async fn live_and_draft(ctx: &TestContext) -> (documents::DocumentRow, documents::DocumentRow) {
        let live = seed_doc(
            ctx,
            DocumentType::Terms,
            "Terms",
            DocumentStatus::Published,
            2,
        )
        .await;
        let draft = seed_doc(ctx, DocumentType::Terms, "Draft", DocumentStatus::Draft, 0).await;
        (live, draft)
    }

    /// Another tab saves the draft back to the live text, which removes it.
    /// The editor's publish brings its text, so the text is published; the
    /// JSON publish has none and says what happened.
    #[tokio::test]
    async fn a_draft_removed_while_it_is_being_published() {
        let ctx = test_ctx().await;
        let (live, draft) = live_and_draft(&ctx).await;
        let racing = Meanwhile::new(&ctx, editor("save", &draft.id, "Terms", "body"));
        let (status, answer) = send(&racing, editor("publish", &draft.id, "Mine", "my text")).await;
        assert_eq!((status, &answer["version"]), (200, &json!(3)), "{answer}");
        assert_eq!(answer["message"], "Published as v3");
        let now = documents::find_published(&ctx, DocumentType::Terms)
            .await
            .expect("read")
            .expect("a live version");
        assert_eq!(
            (now.title.as_str(), now.content.as_str(), now.version),
            ("Mine", "my text", 3)
        );
        assert_ne!(now.id, draft.id, "the removed draft does not come back");
        assert_eq!(
            stored(&ctx, &live.id).await.status,
            DocumentStatus::Archived
        );

        let ctx = test_ctx().await;
        let (live, draft) = live_and_draft(&ctx).await;
        let racing = Meanwhile::new(&ctx, editor("save", &draft.id, "Terms", "body"));
        let (status, answer) = send(&racing, publish_by_id(&draft.id)).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            answer["message"],
            "This draft was removed meanwhile, so nothing was published"
        );
        assert_eq!(documents::count(&ctx).await.expect("count"), 1);
        assert_eq!(stored(&ctx, &live.id).await, live, "nothing was published");
    }

    /// Another tab publishes the draft first: this publish is refused, for
    /// that reason, whether or not it brings a text.
    #[tokio::test]
    async fn a_draft_published_while_it_is_being_published() {
        for with_text in [true, false] {
            let ctx = test_ctx().await;
            let (_, draft) = live_and_draft(&ctx).await;
            let racing = Meanwhile::new(&ctx, publish_by_id(&draft.id));
            let request = if with_text {
                editor("publish", &draft.id, "Mine", "my text")
            } else {
                publish_by_id(&draft.id)
            };
            let (status, answer) = send(&racing, request).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                answer["message"],
                "This draft was published by someone else meanwhile; reload to see what is live"
            );
            let now = stored(&ctx, &draft.id).await;
            assert_eq!(
                (now.status, now.version, now.title.as_str()),
                (DocumentStatus::Published, 3, "Draft")
            );
            assert_eq!(documents::count(&ctx).await.expect("count"), 2);
        }
    }

    /// The new version is live before the drafts showing its text are
    /// cleared, so a database that fails then, on the read or on the delete,
    /// does not make the publish a failure. The next save of the draft left
    /// behind clears it.
    #[tokio::test]
    async fn a_failed_clean_up_does_not_fail_a_publish_that_is_live() {
        // The publish itself lists twice: the live version, then the highest
        // number. The third list is the clean-up's.
        for (op, passes) in [("database.list", 2), ("database.delete_where_count", 0)] {
            let ctx = test_ctx().await;
            seed_doc(
                &ctx,
                DocumentType::Terms,
                "Terms",
                DocumentStatus::Published,
                2,
            )
            .await;
            let twin = seed_doc(&ctx, DocumentType::Terms, "New", DocumentStatus::Draft, 0).await;
            let failing = FailingDbOpContext::new(ctx.clone(), vec![(op, documents::TABLE)])
                .after_passing(passes);
            let (status, answer) = send(&failing, editor("publish", "", "New", "body")).await;
            assert_eq!(status, 200, "{op}: {answer}");
            assert_eq!(
                (&answer["version"], &answer["status"]),
                (&json!(3), &json!("published")),
                "{op}: {answer}"
            );
            assert_eq!(stored(&ctx, &twin.id).await, twin, "{op}: left behind");

            let (status, answer) = send(&ctx, editor("save", &twin.id, "New", "body")).await;
            assert_eq!(status, 200, "{op}: {answer}");
            assert_eq!(answer["outcome"], "draft_removed", "{op}: {answer}");
            assert_eq!(
                documents::get(&ctx, &twin.id).await.expect("read"),
                None,
                "{op}"
            );
        }
    }

    /// Nor does it change a refusal: the text is live whether or not the
    /// draft that shows it can be removed now.
    #[tokio::test]
    async fn a_failed_clean_up_does_not_change_a_refusal() {
        for (op, passes) in [("database.list", 1), ("database.delete_where_count", 0)] {
            let ctx = test_ctx().await;
            seed_doc(
                &ctx,
                DocumentType::Terms,
                "Terms",
                DocumentStatus::Published,
                2,
            )
            .await;
            let twin = seed_doc(&ctx, DocumentType::Terms, "Terms", DocumentStatus::Draft, 0).await;
            let failing = FailingDbOpContext::new(ctx.clone(), vec![(op, documents::TABLE)])
                .after_passing(passes);
            let (status, answer) = send(&failing, publish_by_id(&twin.id)).await;
            assert_eq!(status, 409, "{op}: {answer}");
            assert_eq!(answer["code"], ALREADY_LIVE_CODE, "{op}: {answer}");
            let removed = documents::get(&ctx, &twin.id)
                .await
                .expect("read")
                .is_none();
            assert_eq!(removed, op == "database.list", "{op}");
            let message = answer["message"].as_str().expect("message");
            assert_eq!(
                message.ends_with("so the draft was removed"),
                removed,
                "{op}: only what happened: {message}"
            );
        }
    }
}

/// What the pages show on a database that has just been migrated, new or
/// upgraded, and once its first text is live: the placeholder documents of
/// migration 003 are on no page, the editor included. Through the block's
/// dispatch.
#[cfg(test)]
mod default_documents_tests {
    use serde_json::{json, Value};
    use wafer_run::Block as _;

    use super::*;
    use crate::{
        test_support::{admin_msg, anon_msg, output_html, TestContext},
        util::wire_str,
    };

    /// Both placeholders' last words, so a page holding either is caught.
    const PLACEHOLDER: &str = "in the admin panel.";
    const NOT_PUBLISHED: &str = "<p>This document is not published.</p>";
    const DRAFT_BADGE: &str =
        r#"<span id="document-status"><span class="badge badge-warning">Draft"#;
    const PUBLISHED_BADGE: &str =
        r#"<span id="document-status"><span class="badge badge-success">Published"#;

    async fn public_page(ctx: &TestContext, doc_type: &str) -> String {
        let msg = anon_msg("retrieve", &format!("/b/legalpages/{doc_type}"));
        output_html(
            LegalPagesBlock::new()
                .handle(ctx, msg, InputStream::empty())
                .await,
        )
        .await
    }

    async fn editor_page(ctx: &TestContext, doc_type: &str) -> String {
        let mut msg = admin_msg("retrieve", &format!("/b/legalpages/admin/{doc_type}"));
        msg.set_meta("http.header.accept", "text/html");
        output_html(
            LegalPagesBlock::new()
                .handle(ctx, msg, InputStream::empty())
                .await,
        )
        .await
    }

    /// The JSON body of a request the block answers with 200.
    async fn send(ctx: &TestContext, action: &str, path: &str, body: Value) -> Value {
        let out = LegalPagesBlock::new()
            .handle(
                ctx,
                admin_msg(action, path),
                InputStream::from_bytes(body.to_string().into_bytes()),
            )
            .await;
        let parts = wafer_block::http_codec::collect_http_response(out).await;
        let text = String::from_utf8_lossy(&parts.body);
        assert_eq!(parts.status, 200, "{path}: {text}");
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}: {text}"))
    }

    /// The editor holds `content`, published, with no draft beside it.
    async fn assert_editor_shows_live(ctx: &TestContext, doc_type: &str, content: &str) {
        let html = editor_page(ctx, doc_type).await;
        assert!(html.contains(content), "{doc_type}: {html}");
        assert!(html.contains(PUBLISHED_BADGE), "{doc_type}: {html}");
        assert!(!html.contains(DRAFT_BADGE), "{doc_type}: {html}");
        assert!(!html.contains(PLACEHOLDER), "{doc_type}: {html}");
    }

    #[tokio::test]
    async fn a_fresh_install_has_no_document_and_the_editor_offers_to_write_one() {
        let ctx = test_ctx().await;
        for doc_type in [DocumentType::Terms, DocumentType::Privacy] {
            let (wire, title) = (wire_str(&doc_type), doc_type.title());
            let html = public_page(&ctx, &wire).await;
            assert!(html.contains(title), "{wire}: no {title:?}: {html}");
            assert!(html.contains(NOT_PUBLISHED), "{wire}: {html}");
            assert!(!html.contains(PLACEHOLDER), "{wire}: {html}");
            assert!(
                !html.contains("public-page__version"),
                "{wire}: nothing is published, so there is no version: {html}"
            );

            let editor = editor_page(&ctx, &wire).await;
            let lower = title.to_lowercase();
            assert!(
                editor.contains(&format!("{title} not published")),
                "{wire}: {editor}"
            );
            assert!(
                editor.contains(&format!("Write the {lower}")),
                "{wire}: {editor}"
            );
            assert!(!editor.contains(PLACEHOLDER), "{wire}: {editor}");
            assert!(!editor.contains(DRAFT_BADGE), "{wire}: {editor}");
            assert!(
                editor.contains(&format!(r#"value="{title}""#)),
                "{wire}: the title starts as the type's name: {editor}"
            );
            assert!(editor.contains("Publishes as v1"), "{wire}: {editor}");
        }
    }

    /// A first publish that makes a row of its own (the JSON API's create and
    /// publish, the editor's publish with no document id) leaves the editor on
    /// that text: there is no other document for it to open.
    #[tokio::test]
    async fn after_a_fresh_installs_first_publish_the_editor_shows_it() {
        let ctx = test_ctx().await;
        let created = send(
            &ctx,
            "create",
            "/b/legalpages/api/documents",
            json!({"doc_type": "terms", "title": "Terms", "content": "Our own terms."}),
        )
        .await;
        let id = created["id"].as_str().expect("the new document's id");
        send(
            &ctx,
            "update",
            &format!("/b/legalpages/api/documents/{id}/publish"),
            json!({}),
        )
        .await;
        assert_editor_shows_live(&ctx, "terms", "Our own terms.").await;

        send(
            &ctx,
            "create",
            "/b/legalpages/admin/publish",
            json!({"doc_type": "privacy", "doc_id": "", "title": "Privacy", "content": "Our own policy."}),
        )
        .await;
        assert_editor_shows_live(&ctx, "privacy", "Our own policy.").await;
        assert_eq!(documents::count(&ctx).await.expect("count"), 2);
    }

    /// Deleting the live version leaves the ones it replaced, archived. The
    /// document has been published before, so no page says "yet", and the next
    /// publish is numbered after the archived version.
    #[tokio::test]
    async fn with_only_an_archived_version_the_pages_say_not_published() {
        let ctx = test_ctx().await;
        let mut live = String::new();
        for content in ["The first policy.", "The second policy."] {
            let published = send(
                &ctx,
                "create",
                "/b/legalpages/admin/publish",
                json!({"doc_type": "privacy", "doc_id": live, "title": "Privacy", "content": content}),
            )
            .await;
            live = published["doc_id"].as_str().expect("doc_id").to_string();
        }
        send(
            &ctx,
            "delete",
            &format!("/b/legalpages/api/documents/{live}"),
            json!({}),
        )
        .await;
        assert_eq!(documents::count(&ctx).await.expect("count"), 1);

        assert!(public_page(&ctx, "privacy").await.contains(NOT_PUBLISHED));
        let editor = editor_page(&ctx, "privacy").await;
        for text in [
            "Privacy policy not published",
            "There is no draft and no published version",
            "Write the privacy policy",
            "Publishes as v2",
        ] {
            assert!(editor.contains(text), "{text:?}: {editor}");
        }

        send(
            &ctx,
            "create",
            "/b/legalpages/admin/save",
            json!({"doc_type": "privacy", "doc_id": "", "title": "Privacy", "content": "A third."}),
        )
        .await;
        let draft = editor_page(&ctx, "privacy").await;
        assert!(draft.contains("Nothing is live: visitors"), "{draft}");
        for html in [&editor, &draft] {
            for claim in ["published yet", "live yet", "policy yet"] {
                assert!(!html.contains(claim), "{claim:?}: {html}");
            }
        }
    }

    /// A database from the release that shipped 003, with its placeholders
    /// live and an admin's draft beside one of them, upgraded: the draft is
    /// what the editor opens, and publishing it leaves nothing else to open.
    #[tokio::test]
    async fn after_an_upgrade_the_admins_draft_is_the_only_document_of_its_type() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(LegalPagesBlock::BLOCK_NAME);
        let files = migrations::SQLITE_MIGRATIONS;
        let shipped = files
            .iter()
            .position(|(name, _)| *name == migrations::DEFAULT_DOCUMENTS)
            .expect("003 is listed")
            + 1;
        let block = LegalPagesBlock::BLOCK_NAME;
        crate::migration_helper::apply_pending(&ctx, block, &files[..shipped], &[])
            .await
            .expect("apply up to 003");
        assert!(public_page(&ctx, "terms").await.contains(PLACEHOLDER));
        let draft = send(
            &ctx,
            "create",
            "/b/legalpages/api/documents",
            json!({"doc_type": "terms", "title": "Terms", "content": "Our own terms."}),
        )
        .await;

        ctx.set_config(crate::migration_helper::RUN_MIGRATIONS_KEY, "1");
        crate::migration_helper::apply_pending(&ctx, block, files, &[])
            .await
            .expect("upgrade");

        for doc_type in ["terms", "privacy"] {
            let html = public_page(&ctx, doc_type).await;
            assert!(html.contains(NOT_PUBLISHED), "{doc_type}: {html}");
        }
        let editor = editor_page(&ctx, "terms").await;
        assert!(editor.contains("Our own terms."), "{editor}");
        assert!(editor.contains(DRAFT_BADGE), "{editor}");
        assert!(editor.contains(r#"id="unpublished-note""#), "{editor}");

        send(
            &ctx,
            "create",
            "/b/legalpages/admin/publish",
            json!({
                "doc_type": "terms", "doc_id": draft["id"],
                "title": "Terms", "content": "Our own terms.",
            }),
        )
        .await;
        assert_editor_shows_live(&ctx, "terms", "Our own terms.").await;
        assert_eq!(documents::count(&ctx).await.expect("count"), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> SiteConfig {
        SiteConfig {
            app_name: "Acme".to_string(),
            logo_url: String::new(),
            logo_icon_url: String::new(),
            favicon_url: "/favicon.ico".to_string(),
            primary_color: String::new(),
            embedded_scripts: Vec::new(),
            has_tools: true,
            auth_headline: String::new(),
            auth_tagline: String::new(),
        }
    }

    #[test]
    fn render_legal_page_uses_public_page_template() {
        let site_cfg = site();
        let html = render_legal_page(LegalPageInputs {
            site: &site_cfg,
            title: "Terms of Service",
            content: "<p>The terms.</p>",
            version: 3,
            meta: "Last updated: 2026-04-01",
            back_url: "/",
            bg_color: "#fafafa",
            primary_color: "#6366f1",
            custom_footer: "",
        })
        .into_string();

        // Came from the shared template, not bare page chrome in this file.
        // grep-guard-html.sh forbids the page-chrome literals here, so we
        // assert on the public_page wrapper class instead.
        assert!(html.contains(r#"<main class="public-page">"#));
        assert!(html.contains("public-page__head"));
        assert!(html.contains("public-page__content"));
        assert!(html.contains("public-page__version"));
        assert!(html.contains(">v3<"));
        assert!(html.contains("Last updated: 2026-04-01"));
        assert!(html.contains("Terms of Service"));
        assert!(html.contains("The terms."));
        // Color overrides applied as inline custom properties.
        assert!(html.contains("--public-page-bg:#fafafa"));
        assert!(html.contains("--public-page-accent:#6366f1"));
        // Auto footer (year + app name).
        assert!(html.contains("public-page__footer"));
        assert!(html.contains("Acme"));
        assert!(html.contains("All rights reserved"));
        // Standard CSS bundle (not bespoke inline blob).
        assert!(html.contains(r#"<link rel="stylesheet" href="/b/static/app-"#));
    }

    #[test]
    fn render_legal_page_omits_color_inline_when_empty() {
        let site_cfg = site();
        let html = render_legal_page(LegalPageInputs {
            site: &site_cfg,
            title: "Privacy Policy",
            content: "<p>x</p>",
            version: 1,
            meta: "",
            back_url: "/",
            bg_color: "",
            primary_color: "",
            custom_footer: "Custom <strong>footer</strong>",
        })
        .into_string();

        assert!(!html.contains("--public-page-bg"));
        assert!(!html.contains("--public-page-accent"));
        // Custom footer renders verbatim (PreEscaped).
        assert!(html.contains("Custom <strong>footer</strong>"));
    }

    #[test]
    fn render_legal_page_no_meta_section_when_meta_empty_and_version_zero() {
        let site_cfg = site();
        let html = render_legal_page(LegalPageInputs {
            site: &site_cfg,
            title: "x",
            content: "",
            version: 0,
            meta: "",
            back_url: "/",
            bg_color: "",
            primary_color: "",
            custom_footer: "",
        })
        .into_string();
        assert!(!html.contains("public-page__meta"));
    }

    #[test]
    fn markdown_to_html_renders_basic_commonmark() {
        let md = "# Heading\n\nParagraph with **bold** and *italic*.\n\n- one\n- two\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<h1>Heading</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>italic</em>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li>one</li>"));
    }

    #[test]
    fn markdown_to_html_drops_raw_script_tags() {
        // pulldown-cmark default config does NOT pass raw HTML through —
        // the `html` writer treats `<script>` as plain text. Verify that
        // assumption holds (it's the whole reason we ditched ammonia).
        let md = "Hello\n\n<script>alert('xss')</script>\n";
        let html = markdown_to_html(md);
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn markdown_to_html_renders_links_safely() {
        let md = "[OK](https://example.com)\n\n[BAD](javascript:alert(1))\n";
        let html = markdown_to_html(md);
        assert!(html.contains(r#"href="https://example.com""#));
        // pulldown-cmark does not filter javascript: URLs on its own —
        // we filter in markdown_to_html. Verify the filter holds.
        assert!(!html.contains("javascript:"));
    }

    #[test]
    fn markdown_to_html_filters_uppercase_javascript_scheme() {
        let md = "[BAD](JAVASCRIPT:alert(1))\n\n[BAD](JavaScript:alert(1))\n";
        let html = markdown_to_html(md);
        assert!(!html.to_ascii_lowercase().contains("javascript:"));
    }

    #[test]
    fn markdown_to_html_filters_data_and_vbscript_schemes() {
        let md = "[X](data:text/html,<script>alert(1)</script>)\n\n[Y](vbscript:msgbox)\n";
        let html = markdown_to_html(md);
        assert!(!html.contains("data:"));
        assert!(!html.contains("vbscript:"));
    }

    #[test]
    fn markdown_to_html_allows_safe_schemes_and_relative_urls() {
        let md = "[a](https://x.test) [b](http://y.test) [c](mailto:z@x.test) [d](tel:+1234) [e](/local/path) [f](#anchor)\n";
        let html = markdown_to_html(md);
        assert!(html.contains(r#"href="https://x.test""#));
        assert!(html.contains(r#"href="http://y.test""#));
        assert!(html.contains(r#"href="mailto:z@x.test""#));
        assert!(html.contains(r#"href="tel:+1234""#));
        assert!(html.contains(r#"href="/local/path""#));
        assert!(html.contains("href=\"#anchor\""));
    }

    #[test]
    fn render_preview_fragment_returns_rendered_html() {
        let md = "## Section\n\nHello **world**.";
        let html = super::pages::render_preview_fragment(md);
        assert!(html.contains("<h2>Section</h2>"));
        assert!(html.contains("<strong>world</strong>"));
        // Wrapped in the public-page__content div so it picks up the same
        // typography as the live page.
        assert!(html.starts_with(r#"<div class="public-page__content">"#));
    }

    fn draft_row(title: &str, content: &str) -> documents::DocumentRow {
        documents::DocumentRow {
            id: "doc-123".to_string(),
            doc_type: DocumentType::Terms,
            title: title.to_string(),
            content: content.to_string(),
            status: contracts::DocumentStatus::Draft,
            version: 0,
            created_by: "admin_1".to_string(),
            published_at: None,
            created_at: "2026-05-19T00:00:00Z".to_string(),
            updated_at: "2026-05-19T00:00:00Z".to_string(),
        }
    }

    fn editor(current: Option<documents::DocumentRow>) -> super::pages::EditorView<'static> {
        super::pages::editor_view(
            DocumentType::Terms,
            &super::pages::EditorState {
                current,
                live_version: Some(3),
                next_version: 4,
            },
            "/b/legalpages/terms",
        )
    }

    /// The view's header, rendered by the topbar as the shell renders it,
    /// and its body.
    fn split(view: super::pages::EditorView<'_>) -> (String, String) {
        let header = crate::ui::shell::Topbar {
            secondary_actions: view.secondary_actions,
            primary_action: Some(view.primary_action),
            show_palette: false,
            ..crate::ui::shell::Topbar::default()
        }
        .render()
        .into_string();
        (header, view.body.into_string())
    }

    #[test]
    fn editor_page_uses_textarea_not_contenteditable() {
        let view = editor(Some(draft_row("Terms of Service", "## Use\n\nbody")));
        let (actions, s) = split(view);
        assert!(s.contains("<textarea"), "editor must use <textarea>");
        assert!(!s.contains("contenteditable"), "no contenteditable allowed");
        assert!(s.contains("/b/legalpages/admin/render-preview"));
        // The page actions ride in the topbar, not in a body header row.
        assert!(actions.contains(r#"id="btn-save""#) && actions.contains(r#"id="btn-publish""#));
        assert!(!s.contains(r#"id="btn-publish""#));
    }

    /// The header's three actions, in the topbar's slots: the public page and
    /// Save draft are secondaries, Publish the one primary, last. Each keeps
    /// what `editor.js` and a keyboard user rely on: the ids the script
    /// finds, the `data-legal-editor-action` marker it reveals, Save's
    /// shortcut, and the new-tab link saying it opens one.
    #[test]
    fn the_editor_header_is_two_secondaries_then_publish() {
        let (actions, _) = split(editor(Some(draft_row("Terms", "body"))));
        assert_eq!(
            actions,
            concat!(
                r#"<header class="topbar"><div class="topbar__heading"></div><div class="topbar__actions">"#,
                r#"<a class="btn btn--secondary" href="/b/legalpages/terms" target="_blank" rel="noopener">Open public page<span class="sr-only"> (opens in a new tab)</span></a>"#,
                r#"<button data-legal-editor-action="" class="btn btn--secondary" id="btn-save" title="Save draft (Ctrl+S)" aria-keyshortcuts="Control+S Meta+S" type="button" data-action="legalpages-save">Save draft</button>"#,
                r#"<button data-legal-editor-action="" class="btn btn--primary" id="btn-publish" type="button" data-action="legalpages-publish">Publish</button>"#,
                r#"</div></header>"#,
            )
        );
    }

    /// Every editor control has a visible `<label for>`; none relies on a
    /// placeholder for its name.
    #[test]
    fn editor_fields_are_labelled() {
        let s = editor(Some(draft_row("Terms of Service", "body")))
            .body
            .into_string();
        for (id, label, code) in [
            ("title-input", "Title", service::BlankField::Title.code()),
            ("editor", "Content", service::BlankField::Content.code()),
        ] {
            // Both are marked required, which is what the server enforces …
            assert!(
                s.contains(&format!(
                    r#"<label class="form-label required" for="{id}">{label}</label>"#
                )),
                "{id} must be labelled {label:?}: {s}"
            );
            let at = s.find(&format!(r#"id="{id}""#)).expect("the field renders");
            let tag = &s[at..at + s[at..].find('>').expect("the tag closes")];
            assert!(tag.contains(" required"), "{id}: {tag}");
            // … and each names the refusal shown in its slot.
            assert!(
                tag.contains(&format!(r#"data-required-code="{code}""#)),
                "{id}: {tag}"
            );
            assert!(tag.contains(&format!("{id}-error")), "{id}: {tag}");
            assert!(
                s.contains(&format!(
                    r#"<p class="form-error" id="{id}-error" role="alert" hidden></p>"#
                )),
                "{id}: {s}"
            );
        }
        assert!(!s.contains("placeholder="), "no placeholder-only field");
        // The server numbers a publish; nothing on the page sets the version.
        assert!(!s.contains(r#"name="version""#));
        assert!(!s.contains("prompt("), "no prompt() version control");
    }

    /// The editor is a region the shared unsaved-changes guard (`chrome.js`)
    /// watches, and its status row holds the guard's marker, hidden until a
    /// field changes.
    #[test]
    fn the_editor_is_guarded_against_losing_unsaved_changes() {
        let s = editor(Some(draft_row("Terms", "body"))).body.into_string();
        let at = s.find(r#"id="legal-editor""#).expect("the editor renders");
        let tag = &s[at..at + s[at..].find('>').expect("the tag closes")];
        assert!(tag.contains(" data-unsaved-guard"), "{tag}");
        assert!(
            s.contains(concat!(
                r#"<span class="legal-editor__unsaved" role="status"><span data-unsaved-marker hidden>"#,
                r#"<span class="badge badge-warning">Unsaved changes</span></span></span>"#
            )),
            "{s}"
        );
    }

    /// The note that nothing is live belongs to a document with a draft and
    /// no published version.
    #[test]
    fn the_unpublished_note_shows_only_while_nothing_is_live() {
        let live = editor(Some(draft_row("Terms", "body"))).body.into_string();
        assert!(!live.contains(r#"id="unpublished-note""#), "{live}");
        let unpublished = super::pages::editor_view(
            DocumentType::Terms,
            &super::pages::EditorState {
                current: Some(draft_row("Terms", "body")),
                live_version: None,
                next_version: 1,
            },
            "/b/legalpages/terms",
        )
        .body
        .into_string();
        assert!(
            unpublished.contains(r#"id="unpublished-note""#),
            "{unpublished}"
        );
    }

    /// A table is wrapped in the box a wide one scrolls in; raw HTML in the
    /// source is still dropped, the wrapper's own markup included.
    #[test]
    fn markdown_to_html_wraps_a_table_in_its_scroll_box() {
        let html = markdown_to_html("| a |\n|---|\n| b |\n\n<div class=\"x\">raw</div>\n");
        assert_eq!(html.matches("<div").count(), 1, "{html}");
        assert!(
            html.starts_with(r#"<div class="public-page__table"><table>"#),
            "{html}"
        );
        assert!(html.contains("</table>\n</div>"), "{html}");
    }

    /// The Edit/Preview strip is a WAI-ARIA tablist drawn as the shared
    /// `.tabs` strip: each tab names the panel it controls, the panels name
    /// their tab, and only the selected tab is in the tab order.
    #[test]
    fn editor_tabs_follow_the_tabs_pattern() {
        let s = editor(Some(draft_row("Terms of Service", "body")))
            .body
            .into_string();
        assert!(s.contains(r#"role="tablist" aria-label="Content view""#));
        assert!(s.contains(
            r#"<div class="tabs legal-editor__tabs" role="tablist" aria-label="Content view"><button class="tab active" id="editor-tab-edit" type="button" role="tab" aria-selected="true" aria-controls="editor-edit-pane" data-tab="edit" data-action="legalpages-editor-tab">Edit</button>"#
        ));
        assert!(s.contains(
            r#"<button class="tab" id="editor-tab-preview" type="button" role="tab" aria-selected="false" aria-controls="editor-preview-pane" tabindex="-1" data-tab="preview" data-action="legalpages-editor-tab">Preview</button></div>"#
        ));
        assert!(s.contains(
            r#"class="editor-pane" id="editor-edit-pane" role="tabpanel" aria-labelledby="editor-tab-edit""#
        ));
        assert!(s.contains(
            r#"class="editor-pane" id="editor-preview-pane" role="tabpanel" aria-labelledby="editor-tab-preview" tabindex="0" hidden"#
        ));
    }

    /// The document's name is the topbar's `h1` and the Title field's value;
    /// the body says it nowhere else.
    #[test]
    fn editor_body_names_the_document_once() {
        let s = editor(Some(draft_row("Terms of Service", "## Use")))
            .body
            .into_string();
        assert_eq!(s.matches("Terms of Service").count(), 1, "{s}");
        assert!(s.contains(r#"value="Terms of Service""#));
    }

    /// A draft is unnumbered until it is published, so the status row shows
    /// the LIVE version and, read-only, the number the server will give the
    /// next publish.
    #[test]
    fn the_status_row_shows_the_live_and_the_next_version() {
        let s = editor(Some(draft_row("Terms of Service", "body")))
            .body
            .into_string();
        assert!(s.contains("Live: v3"), "{s}");
        assert!(
            s.contains(r#"id="next-version">Publishes as v4</span>"#),
            "{s}"
        );
        assert!(s.contains(r#"<span class="badge badge-warning">Draft</span>"#));
    }

    /// No row yet: an empty state with the action that starts the first
    /// version; the editor and its Save/Publish actions wait for it.
    #[test]
    fn a_missing_document_renders_the_empty_state() {
        let view = super::pages::editor_view(
            DocumentType::Privacy,
            &super::pages::EditorState {
                current: None,
                live_version: None,
                next_version: 1,
            },
            "/b/legalpages/privacy",
        );
        let (actions, s) = split(view);
        assert!(
            s.contains(r#"<h2 class="empty__title">Privacy policy not published</h2>"#),
            "{s}"
        );
        assert!(s.contains(r#"data-action="legalpages-start">Write the privacy policy</button>"#));
        assert!(s.contains(r#"id="legal-editor" hidden"#), "{s}");
        assert!(
            s.contains(r#"id="live-version">Not published</span>"#),
            "{s}"
        );
        for id in ["btn-save", "btn-publish"] {
            let at = actions
                .find(&format!(r#"id="{id}""#))
                .expect("action renders");
            let tag = &actions[at..at + actions[at..].find('>').expect("tag closes")];
            assert!(
                tag.contains(" hidden"),
                "{id} waits for the empty state: {tag}"
            );
        }
    }

    /// With a document, the empty state is absent and the editor is shown.
    #[test]
    fn an_existing_document_skips_the_empty_state() {
        let view = editor(Some(draft_row("Terms", "body")));
        let (actions, s) = split(view);
        assert!(!s.contains(r#"id="legal-editor-empty""#));
        assert!(
            s.contains(r#"id="legal-editor" data-doc-type="terms" data-doc-id="doc-123""#),
            "{s}"
        );
        assert!(!actions.contains(" hidden"), "{actions}");
    }

    /// The endpoints reference is generated from `ROUTES`: every route is a
    /// row with its method badge and summary, and no row is invented.
    #[test]
    fn endpoints_reference_lists_every_route() {
        let s = super::pages::endpoints_view().into_string();
        let declared = endpoint_match::declare(ROUTES);
        assert_eq!(declared.len(), ROUTES.len());
        let mut listed = 0;
        for (level, title) in [
            (wafer_run::AuthLevel::Public, "Public"),
            (wafer_run::AuthLevel::Authenticated, "Signed in"),
            (wafer_run::AuthLevel::Admin, "Admin"),
        ] {
            let group: Vec<wafer_run::BlockEndpoint> = declared
                .iter()
                .filter(|ep| ep.auth == level)
                .cloned()
                .collect();
            if group.is_empty() {
                assert!(!s.contains(&format!("{title} endpoints")), "{title}");
                continue;
            }
            listed += group.len();
            let table =
                crate::ui::components::endpoint_table(&format!("{title} endpoints"), &group)
                    .into_string();
            assert!(
                s.contains(&table),
                "the {title} group is the shared table\n{s}"
            );
        }
        assert_eq!(listed, ROUTES.len(), "every route is listed once");
        assert!(!s.contains("HTML content"), "content is Markdown");
    }

    /// The settings page is one aligned settings form: the Appearance card,
    /// then the Preview card, then the Save row with the page's one primary.
    #[tokio::test]
    async fn the_settings_page_puts_the_preview_card_between_the_form_and_save() {
        use crate::test_support::{admin_msg, output_html};

        let ctx = test_ctx().await;
        let html = output_html(
            pages::settings_page(&ctx, &admin_msg("retrieve", "/b/legalpages/admin/settings"))
                .await,
        )
        .await;
        let appearance = html
            .find(r#"<h2 class="card__title">Appearance</h2>"#)
            .expect("the Appearance card");
        let preview = html
            .find(r#"<h2 class="card__title">Preview</h2><p class="card__subtitle">See how your changes look on the public pages.</p>"#)
            .expect("the Preview card");
        let save = html
            .find(r#"<div class="form-actions"><button class="btn btn--primary" type="submit">Save settings</button></div></form>"#)
            .expect("the Save row ends the form");
        assert!(appearance < preview && preview < save, "{html}");
        assert!(
            html.contains(r#"<a class="btn btn--quiet" href="/b/legalpages/terms" target="_blank" rel="noopener">"#),
            "{html}"
        );
        assert_eq!(
            crate::test_support::dom::visible_primaries(&html).0,
            [r#"button.btn.btn--primary "Save settings""#],
            "{html}"
        );
    }
}

#[cfg(test)]
mod editor_state_tests {
    use super::*;

    /// The editor edits the newest draft, shows the published version as
    /// live, and offers one past the highest version for the next publish.
    #[tokio::test]
    async fn the_editor_edits_the_draft_and_offers_the_next_version() {
        let ctx = test_ctx().await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Old",
            contracts::DocumentStatus::Archived,
            1,
        )
        .await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live",
            contracts::DocumentStatus::Published,
            3,
        )
        .await;
        let draft = seed_doc(
            &ctx,
            DocumentType::Terms,
            "Next",
            contracts::DocumentStatus::Draft,
            1,
        )
        .await;

        let state = pages::load_editor_state(&ctx, DocumentType::Terms)
            .await
            .expect("state reads");
        assert_eq!(state.current.map(|row| row.id), Some(draft.id));
        assert_eq!(state.live_version, Some(3));
        assert_eq!(state.next_version, 4);
    }

    /// No row of the type: nothing to edit, nothing live, version 1 next.
    #[tokio::test]
    async fn an_empty_type_starts_at_version_one() {
        let ctx = test_ctx().await;
        seed_doc(
            &ctx,
            DocumentType::Terms,
            "Live",
            contracts::DocumentStatus::Published,
            5,
        )
        .await;

        let state = pages::load_editor_state(&ctx, DocumentType::Privacy)
            .await
            .expect("state reads");
        assert!(state.current.is_none());
        assert_eq!(state.live_version, None);
        assert_eq!(state.next_version, 1);
    }
}

#[cfg(test)]
mod table_tests {
    use wafer_run::Block as _;

    use super::*;

    /// `info().endpoints` is generated from `ROUTES`; nothing else declares
    /// an endpoint for this block.
    #[test]
    fn info_endpoints_come_from_the_table() {
        let declared = LegalPagesBlock::new().info().endpoints;
        assert_eq!(declared.len(), ROUTES.len());
        for (ep, row) in declared.iter().zip(ROUTES) {
            assert_eq!(ep.method, row.method, "{}", row.template);
            assert_eq!(ep.path, row.template);
            assert_eq!(ep.auth, row.auth, "{}", row.template);
        }
    }

    /// The JSON handlers read the id the table bound, nothing else: an
    /// unrouted message with an id in its path is refused, and the same
    /// message routed through `ROUTES` binds the id.
    #[tokio::test]
    async fn publish_reads_only_the_bound_id() {
        use crate::test_support::{admin_msg, output_is_error, TestContext};

        let ctx = TestContext::with_auth()
            .await
            .running_as(crate::blocks::legalpages::LegalPagesBlock::BLOCK_NAME);
        let path = "/b/legalpages/api/documents/doc-7/publish";

        let unrouted = LegalPagesBlock::new()
            .handle_admin_publish(&ctx, &admin_msg("update", path))
            .await;
        assert!(
            output_is_error(unrouted, "InvalidArgument").await,
            "an unrouted message binds no id and must be refused, not parsed"
        );

        let mut msg = admin_msg("update", path);
        assert!(matches!(
            endpoint_match::dispatch(&mut msg, ROUTES),
            Some(Route::ApiPublish)
        ));
        assert_eq!(msg.var("id"), "doc-7");
    }

    /// A WRAP refusal on the document read is a **403**, not the
    /// `500 Internal server error (ref: …)` the old `Err(e) => err_internal`
    /// tail produced. Before `crud::db_error` there was no arm in this repo
    /// that could tell a missing grant from a corrupt row.
    #[tokio::test]
    async fn a_denied_document_read_is_403_not_500() {
        use crate::test_support::{admin_msg, output_http_status, TestContext};

        let ctx = TestContext::with_auth().await.running_as("test/ungranted");
        let mut msg = admin_msg("retrieve", "/b/legalpages/api/documents/doc-7");
        assert!(matches!(
            endpoint_match::dispatch(&mut msg, ROUTES),
            Some(Route::ApiGet)
        ));

        let out = LegalPagesBlock::new().handle_admin_get(&ctx, &msg).await;
        assert_eq!(output_http_status(out).await, 403);
    }

    /// `doc_type` reached the column straight from the request body, and the
    /// two routes that serve a document are hardcoded to `terms` and
    /// `privacy` — so `{"doc_type":"cookies"}` created a row that every
    /// public route 404s and no editor page can reach. It is a 400 now, and
    /// the two spellings the block serves are the two `DocumentType`
    /// defines.
    #[tokio::test]
    async fn a_doc_type_no_route_can_serve_is_refused() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = test_ctx().await;
        let body = serde_json::json!({
            "doc_type": "cookies",
            "title": "Cookie Policy",
            "content": "# Cookies",
        });
        let out = LegalPagesBlock::new()
            .handle_admin_create(
                &ctx,
                &admin_msg("create", "/b/legalpages/api/documents"),
                InputStream::from_bytes(serde_json::to_vec(&body).expect("body")),
            )
            .await;
        assert_eq!(output_http_status(out).await, 400);
        assert_eq!(
            documents::count(&ctx).await.expect("count"),
            0,
            "an unservable doc_type must not reach the table"
        );

        // The two the block does serve still create.
        for doc_type in ["terms", "privacy"] {
            let body = serde_json::json!({
                "doc_type": doc_type,
                "title": "T",
                "content": "# T",
            });
            let out = LegalPagesBlock::new()
                .handle_admin_create(
                    &ctx,
                    &admin_msg("create", "/b/legalpages/api/documents"),
                    InputStream::from_bytes(serde_json::to_vec(&body).expect("body")),
                )
                .await;
            assert_eq!(output_http_status(out).await, 200, "{doc_type} must create");
        }
    }

    /// The editor's save and publish handlers take `doc_type` from their own
    /// body, so they are a second door onto the same column.
    #[tokio::test]
    async fn the_editor_refuses_a_doc_type_no_route_can_serve() {
        use crate::test_support::{admin_msg, output_http_status};

        let ctx = test_ctx().await;
        let body = serde_json::to_vec(&serde_json::json!({
            "doc_type": "cookies",
            "title": "Cookie Policy",
            "content": "# Cookies",
        }))
        .expect("body");

        let saved = pages::handle_save(
            &ctx,
            &admin_msg("create", "/b/legalpages/admin/save"),
            InputStream::from_bytes(body.clone()),
        )
        .await;
        assert_eq!(output_http_status(saved).await, 400);

        let published = pages::handle_publish(
            &ctx,
            &admin_msg("create", "/b/legalpages/admin/publish"),
            InputStream::from_bytes(body),
        )
        .await;
        assert_eq!(output_http_status(published).await, 400);
        assert_eq!(documents::count(&ctx).await.expect("count"), 0);
    }
}
