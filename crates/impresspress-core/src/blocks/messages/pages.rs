//! SSR pages for the messages block.
//!
//! Provides:
//! - Context list page (`GET /b/messages/`)
//! - Context detail page (`GET /b/messages/contexts/{id}`)

use maud::{html, Markup};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, Message, OutputStream, WaferError};

use super::{
    contracts::{EntryKind, EntryRole, TITLE_MAX_LEN},
    service::{self, ListContextsParams, ListEntriesParams},
};
use crate::{
    ui::{
        self,
        components::{
            self, humanize, Action, ActionTarget, Badge, BadgeVariant, Card, HeaderAction,
            HeaderStatus, Modal,
        },
        icons,
        shell::Crumb,
    },
    util::{enum_column_or, wire_str, RecordExt},
};

/// The list page, where a context page's trail and its Delete lead.
pub const LIST_PATH: &str = "/b/messages/";

/// The `id`s of the block's three forms: a refusal redraws the form over
/// itself by them (`rest::refused_field`).
pub const NEW_FORM_ID: &str = "new-context-form";
pub const ENTRY_FORM_ID: &str = "entry-form";
pub const RENAME_FORM_ID: &str = "rename-form";

const RENAME_MODAL_ID: &str = "rename-context";

/// The two statuses the page itself writes: the one `service::create_context`
/// gives a new context, and that of one its owner has closed. The column holds
/// any string an API caller sets.
const ACTIVE: &str = "active";
const CLOSED: &str = "closed";

/// How many entries a context page draws: the newest ones.
const ENTRIES_SHOWN: u32 = 200;

/// What a context of this type is called in a sentence. "Context" is the
/// API's word for all of them and never appears on a page. A type is any
/// string an API caller sends, so one the page does not offer is an "item".
fn noun(context_type: &str) -> &'static str {
    match context_type {
        "conversation" => "conversation",
        "task" => "task",
        "notification" => "notification",
        _ => "item",
    }
}

/// Render one context as the list page's row.
///
/// Shared with `rest::create_context`, which answers the new-context form's
/// htmx post with this same row so the swapped-in markup is the markup a
/// reload would render. A second, fragment-only copy of it would be free to
/// drift from the list it is prepended to.
pub fn context_card(record: &db::Record) -> Markup {
    let id = record.id.as_str();
    let title = record.str_field("title");
    let context_type = record.str_field("type");
    let status = record.str_field("status");
    let updated_at = record.str_field("updated_at");

    html! {
        a .messages-list__item href={"/b/messages/contexts/" (id)} {
            span .messages-list__type {
                (components::badge(BadgeVariant::Secondary, &humanize(context_type)))
            }
            span .messages-list__title {
                @if title.is_empty() { "Untitled" } @else { (title) }
            }
            span .messages-list__status { (components::status_badge(status)) }
            @if !updated_at.is_empty() {
                span .messages-list__date .text-muted { (components::timestamp(updated_at)) }
            }
        }
    }
}

/// Render one entry.
///
/// `kind` and `role` are decoded through the crate's one enum door, so a
/// column holding a value the contract does not define stops the page rather
/// than being drawn as whatever the fall-through arm happened to be. Both
/// empty cases are the ones the table's own DDL produces: `kind` defaults to
/// `message`, `role` defaults to `''`, and a role-less entry has never
/// carried a role badge.
pub fn entry_card(record: &db::Record) -> Result<Markup, WaferError> {
    let kind: EntryKind = enum_column_or(record, "kind", EntryKind::Message)?;
    let role: Option<EntryRole> = enum_column_or(record, "role", None)?;
    let content = record.str_field("content");
    let content_type = record.str_field("content_type");
    let created_at = record.str_field("created_at");

    // Card accents: the person's own entries get a quiet slate tint, machine
    // entries stay neutral, and only genuinely semantic kinds keep a semantic
    // hue (notification/system = warning yellow). Keep in sync with
    // `messageCard` in blocks/llm/assets/llm-chat.js — same cards,
    // JS-rendered.
    let (card_variant, kind_badge) = match kind {
        EntryKind::Artifact | EntryKind::Status => {
            ("message-card--neutral", BadgeVariant::Secondary)
        }
        EntryKind::Notification => ("message-card--warning", BadgeVariant::Warning),
        EntryKind::Message => match role {
            Some(EntryRole::User) => ("message-card--user", BadgeVariant::Secondary),
            Some(EntryRole::Assistant) | None => ("message-card--neutral", BadgeVariant::Secondary),
            Some(EntryRole::System) => ("message-card--warning", BadgeVariant::Warning),
        },
    };

    Ok(html! {
        div .message-card .(card_variant) {
            div .message-card__head {
                // Kind and role in sentence case, written here as llm-chat.js
                // writes the role of the cards it builds.
                (components::badge(kind_badge, &humanize(&wire_str(&kind))))
                @if let Some(role) = role {
                    (components::badge(BadgeVariant::Secondary, &humanize(&wire_str(&role))))
                }
                @if kind == EntryKind::Artifact
                    && !content_type.is_empty()
                    && content_type != "text/plain"
                {
                    span .text-muted { (content_type) }
                }
                @if !created_at.is_empty() {
                    span .message-card__date { (components::timestamp(created_at)) }
                }
            }
            p .message-card__content { (content) }
        }
    })
}

pub async fn context_list_page(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let params = ListContextsParams {
        owner_id: None, // admin SSR — explicit bypass, admins see all
        context_type: None,
        status: None,
        sender_id: None,
        parent_id: None,
        page_size: 50,
        offset: 0,
    };

    // "No messages yet" is the empty state a fresh
    // deployment renders; a failed read must never reach it.
    let contexts = match service::list_contexts(ctx, &params).await {
        Ok(r) => r.records,
        Err(e) => {
            return ui::shell_error_page(
                ctx,
                msg,
                list_shell(),
                None,
                ui::BackLink::ADMIN_DASHBOARD,
                e,
                "messages context list page: read failed",
            )
            .await
        }
    };

    let content = html! {
        (Card::titled("New conversation, task or notification", new_form("conversation", "", None)).render())

        div #context-list .messages-list {
            @if contexts.is_empty() {
                div #context-list-empty {
                    (components::empty_state(
                        icons::message_square(),
                        "No messages yet",
                        "Start a conversation, a task or a notification with the form above.",
                        None,
                    ))
                }
            } @else {
                @for context in &contexts {
                    (context_card(context))
                }
            }
        }
    };

    ui::shell_page(ctx, msg, list_shell(), content).await
}

/// The list page's form for a new conversation, task or notification, with
/// `context_type` chosen and `title` typed.
///
/// `error` is the refusal of that title: `rest::create_context` answers a
/// refused submit with this form as it was sent and the sentence under the
/// title box.
pub fn new_form(context_type: &str, title: &str, error: Option<&str>) -> Markup {
    html! {
        form #(NEW_FORM_ID) .messages-new__form
            hx-post="/b/messages/api/contexts"
            hx-target="#context-list"
            hx-swap="afterbegin"
            // The swap has just put a row in the list, so the empty
            // state is now false. It is removed here rather than
            // re-rendered server-side: the response is one row, and
            // re-sending the whole list to delete one sentence would
            // cost every reader the scroll position. The effects are
            // applied by `ui/assets/chrome.js` (section 5).
            data-reset-on-success
            data-remove-on-success="context-list-empty"
        {
            (new_fields(context_type, title, error))
            @if error.is_some() {
                (components::blank_form(new_fields("conversation", "", None)))
            }
        }
    }
}

fn new_fields(context_type: &str, title: &str, error: Option<&str>) -> Markup {
    html! {
        div .form-group .messages-new__type {
            label .form-label for="new-context-type" { "Type" }
            select .form-input #new-context-type name="type" {
                @for value in ["conversation", "task", "notification"] {
                    option value=(value) selected[value == context_type] { (humanize(value)) }
                }
            }
        }
        div .form-group .messages-new__title {
            label .form-label for="new-context-title" { "Title" }
            (title_input("new-context-title", title, error))
        }
        @if let Some(message) = error {
            p .form-error #new-context-title-error role="alert" { (message) }
        }
        // The page's one primary.
        (Action::primary("Create", ActionTarget::Submit { form: None }).render())
    }
}

/// A title box: `maxlength` is the server's own limit, counted the same way
/// (`contracts::TITLE_MAX_LEN`). The browser applies it to what is typed, so a
/// longer title stored before the limit existed is shown whole and can be
/// shortened.
///
/// With an `error`, the box names the element `{id}-error` that the caller
/// renders the sentence in, and takes focus.
fn title_input(id: &str, title: &str, error: Option<&str>) -> Markup {
    let error_id = format!("{id}-error");
    html! {
        input .form-input id=(id) type="text" name="title" value=(title)
            placeholder="e.g. Deploy planning" maxlength=(TITLE_MAX_LEN) required
            aria-invalid=[error.map(|_| "true")]
            aria-describedby=[error.map(|_| error_id.as_str())]
            autofocus[error.is_some()];
    }
}

/// The Rename form, inside its modal, with `title` in the box. `error` is the
/// refusal of that title, drawn as [`new_form`] draws one.
pub fn rename_form(context_id: &str, title: &str, error: Option<&str>) -> Markup {
    html! {
        form #(RENAME_FORM_ID) hx-patch={"/b/messages/api/contexts/" (context_id)} hx-swap="none" {
            div .form-group {
                label .form-label for="rename-title" { "Title" }
                (title_input("rename-title", title, error))
                @if let Some(message) = error {
                    p .form-error #rename-title-error role="alert" { (message) }
                }
            }
            (components::modal_footer(html! {
                (components::modal_cancel())
                (Action::primary("Rename", ActionTarget::Submit { form: None }).render())
            }))
        }
    }
}

/// The context list's chrome — its page and its error page share it. Named
/// "Messages", as the sidebar names it.
fn list_shell() -> ui::Shell<'static> {
    ui::Shell::admin("Messages", "Messages").subtitle("Conversations, tasks, and notifications")
}

/// A context page's trail: "Messages ›" above the context's title, whatever
/// its type.
fn detail_trail(title: &str) -> Vec<Crumb<'_>> {
    vec![
        Crumb {
            label: "Messages",
            href: Some(LIST_PATH),
        },
        Crumb {
            label: title,
            href: None,
        },
    ]
}

/// A context page whose read failed: drawn in the shell under the
/// "Messages" trail, with a link back to the list.
async fn detail_error_page(
    ctx: &dyn Context,
    msg: &Message,
    error: WaferError,
    context: &str,
) -> OutputStream {
    ui::shell_error_page(
        ctx,
        msg,
        ui::Shell::admin("Messages", "Messages").trail(detail_trail("Details")),
        None,
        ui::BackLink {
            label: "Back to Messages",
            href: LIST_PATH,
        },
        error,
        context,
    )
    .await
}

pub async fn context_detail_page(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let context_id = msg.var("id");

    if context_id.is_empty() {
        return ui::not_found_response(msg);
    }

    let context = match service::get_context(ctx, context_id).await {
        Ok(r) => r,
        Err(e) if e.code == ErrorCode::NotFound => return ui::not_found_response(msg),
        // The 404 above is the SSR not-found *page*, so only the tail goes
        // through the one mapping — which is what makes a WRAP denial a 403
        // here instead of the 500 it used to be.
        Err(e) => {
            return detail_error_page(ctx, msg, e, "messages detail page: context read failed")
                .await
        }
    };

    let entries_params = ListEntriesParams {
        kind: None,
        role: None,
        newest_first: true,
        page_size: ENTRIES_SHOWN,
        offset: 0,
    };

    // A conversation rendered with no messages in it is what an empty
    // conversation looks like, so the read failing has to fail the page.
    let (entries, total) = match service::list_entries(ctx, context_id, &entries_params).await {
        // Read newest first, so that a context with more than one page of
        // entries shows its end; drawn oldest first, as it is read.
        Ok(mut r) => {
            r.records.reverse();
            (r.records, r.total_count)
        }
        Err(e) => {
            return detail_error_page(ctx, msg, e, "messages detail page: entry list failed").await
        }
    };

    // Sibling conversations only loaded when this is a conversation context;
    // the chat_page template needs them for the thread-list pane.
    let siblings = if context.str_field("type") == "conversation" {
        let sibling_params = ListContextsParams {
            owner_id: None, // admin SSR — explicit bypass, admins see all
            context_type: Some("conversation".to_string()),
            status: None,
            sender_id: None,
            parent_id: None,
            page_size: 50,
            offset: 0,
        };
        // An empty sibling list renders as "this is the only conversation",
        // which is a claim about the caller's data — not something a failed
        // read is entitled to make.
        match service::list_contexts(ctx, &sibling_params).await {
            Ok(r) => r.records,
            Err(e) => {
                return detail_error_page(ctx, msg, e, "messages detail page: sibling list failed")
                    .await
            }
        }
    } else {
        vec![]
    };

    let context_title = context.str_field("title");
    let display_title = if context_title.is_empty() {
        "Untitled"
    } else {
        context_title
    };

    let body = match render_context_detail_body(&context, &entries, total, &siblings, context_id) {
        Ok(body) => body,
        Err(e) => {
            return detail_error_page(ctx, msg, e, "messages detail page: entry decode failed")
                .await
        }
    };

    // A task or notification shows its type and status beside its title. A
    // conversation is a chat and shows neither while it is active, but says so
    // when it is not. Both read in sentence case: the type through `humanize`,
    // the status through `status_badge`, which labels with the same function.
    let context_type = context.str_field("type");
    let status = context.str_field("status");
    let mut shell =
        ui::Shell::admin(display_title, display_title).trail(detail_trail(display_title));
    if context_type != "conversation" {
        shell = shell.status(HeaderStatus::badge(
            Badge::new(BadgeVariant::Secondary),
            &humanize(context_type),
        ));
    }
    if context_type != "conversation" || status != ACTIVE {
        shell = shell.status(HeaderStatus::status(status));
    }

    // This page shows every user's contexts, and the API changes only the
    // caller's own (`rest::owned_record`), so the controls are drawn only for
    // the owner.
    if context.str_field("owner_id") != msg.user_id() {
        return ui::shell_page(ctx, msg, shell, body).await;
    }
    let url = format!("/b/messages/api/contexts/{context_id}");
    let noun = noun(context_type);
    let (toggle, new_status) = if status == CLOSED {
        ("Reopen", ACTIVE)
    } else {
        ("Mark as closed", CLOSED)
    };
    let question = format!(
        "Delete \u{201c}{display_title}\u{201d} and everything in it? This cannot be undone."
    );
    let delete_label = format!("Delete {noun}");
    let shell = shell
        .secondary_action(HeaderAction::new(
            "Rename",
            ActionTarget::Modal(RENAME_MODAL_ID),
        ))
        .secondary_action(HeaderAction::new(
            toggle,
            ActionTarget::HxPatch {
                url: &url,
                field: "status",
                value: new_status,
            },
        ))
        .secondary_action(HeaderAction::new(
            "Delete",
            ActionTarget::HxDelete {
                url: &url,
                question: &question,
                confirm_label: &delete_label,
            },
        ));
    let rename_title = format!("Rename {noun}");
    let body = html! {
        (body)
        (Modal::new(RENAME_MODAL_ID, &rename_title)
            .render(rename_form(context_id, context_title, None)))
    };
    ui::shell_page(ctx, msg, shell, body).await
}

/// Pure render helper: branches on `context.type`. Conversation contexts
/// use the canonical chat_page template (no right rail). Other types keep
/// the existing single-pane shell.
///
/// Why split: keeps the async data-loading shell separate from the markup,
/// so unit tests can exercise both branches without mocking Context.
fn render_context_detail_body(
    context: &db::Record,
    entries: &[db::Record],
    total: i64,
    siblings: &[db::Record],
    context_id: &str,
) -> Result<Markup, WaferError> {
    let context_type = context.str_field("type");

    // Why type=conversation diverges: conversation contexts are chat-shaped,
    // so they reuse the canonical chat_page template — same lens the LLM
    // block's /b/llm/ surface uses. Other types (task, notification) hold
    // artifacts and status updates that don't fit a chat composer.
    if context_type == "conversation" {
        return render_conversation_view(context, entries, total, siblings, context_id);
    }

    // Existing single-pane render path for non-conversation types.
    render_default_view(context, entries, total)
}

/// Conversation-type view: chat_page template with sibling thread list,
/// entries via `entry_card`, simplified composer (kind=message/role=user).
fn render_conversation_view(
    context: &db::Record,
    entries: &[db::Record],
    total: i64,
    siblings: &[db::Record],
    context_id: &str,
) -> Result<Markup, WaferError> {
    // Ensure the active context is always present in the thread list (a
    // freshly created conversation may not yet appear in the sibling query
    // results; without this the active marker would have nothing to attach
    // to).
    let mut combined: Vec<&db::Record> = Vec::with_capacity(siblings.len() + 1);
    if !siblings.iter().any(|s| s.id == context.id) {
        combined.push(context);
    }
    combined.extend(siblings.iter());

    let thread_list = render_conversation_thread_list(&combined, context_id);
    let messages_pane = render_conversation_messages(entries, total)?;
    let composer = entry_form(context, &EntryDraft::EMPTY);

    Ok(crate::ui::templates::chat_page(
        crate::ui::templates::ChatFocus::Conversation,
        crate::ui::templates::ChatPane {
            label: "Conversations",
            body: thread_list,
        },
        messages_pane,
        composer,
        None,
    ))
}

/// Default single-pane view for task/notification/etc.
fn render_default_view(
    context: &db::Record,
    entries: &[db::Record],
    total: i64,
) -> Result<Markup, WaferError> {
    // Rendered up front rather than inside the `@for`: maud's loop body has
    // no way to carry a `?` out, and a card that cannot be decoded must stop
    // the page rather than be skipped.
    let cards = entries
        .iter()
        .map(entry_card)
        .collect::<Result<Vec<_>, _>>()?;
    let card_title = format!("Add to this {}", noun(context.str_field("type")));

    Ok(html! {
        // The newest entry is the last one: `data-open-at-end` opens the list
        // there (`ui/assets/chrome.js`, section 5).
        div #entries-list .entries-list--scroll .mb-6 data-open-at-end="entries-list" {
            (earlier_note(entries.len(), total))
            @if entries.is_empty() {
                // One line in the list, not a framed surface: the entries are
                // the list's, and the form under it is how one is added.
                div #entries-empty {
                    (components::empty_note("Nothing here yet. Add the first message below.", None))
                }
            } @else {
                @for card in &cards {
                    (card)
                }
            }
        }

        (Card::titled(&card_title, entry_form(context, &EntryDraft::EMPTY)).render())
    })
}

/// The line above the entries when the page leaves earlier ones out.
fn earlier_note(shown: usize, total: i64) -> Markup {
    html! {
        @if total > shown as i64 {
            p .text-muted { "Showing the latest " (shown) " of " (total) " messages." }
        }
    }
}

/// What an entry form holds when it is drawn.
pub struct EntryDraft<'a> {
    pub kind: EntryKind,
    pub role: EntryRole,
    pub content: &'a str,
    /// Why `content` was refused, shown under its box.
    pub error: Option<&'a str>,
}

impl EntryDraft<'_> {
    /// The form as a page opens with it.
    const EMPTY: EntryDraft<'static> = EntryDraft {
        kind: EntryKind::message(),
        role: EntryRole::user(),
        content: "",
        error: None,
    };
}

/// The form that adds an entry to `context`: a conversation's composer, or a
/// task's or notification's, which also asks what is being added and who it
/// is from.
///
/// `rest::add_entry` answers a refused submit with this form as it was sent
/// and the sentence under the text box.
pub fn entry_form(context: &db::Record, draft: &EntryDraft<'_>) -> Markup {
    let conversation = context.str_field("type") == "conversation";
    // What scrolls: the `chat_page` template's pane around `#entries-list` in
    // a conversation (see `render_conversation_messages`), the list itself
    // elsewhere.
    let scroller = if conversation {
        crate::ui::templates::CHAT_MESSAGES_ID
    } else {
        "entries-list"
    };
    html! {
        form #(ENTRY_FORM_ID)
            hx-post={"/b/messages/api/contexts/" (context.id) "/entries"}
            hx-target="#entries-list"
            hx-swap="beforeend"
            // `#entries-empty` is the line saying there is nothing yet,
            // contradicted by the entry this swap appended. The effects are
            // applied by `ui/assets/chrome.js` (section 5).
            data-reset-on-success
            data-remove-on-success="entries-empty"
            data-scroll-on-success=(scroller)
        {
            (entry_fields(conversation, draft))
            @if draft.error.is_some() {
                (components::blank_form(entry_fields(conversation, &EntryDraft::EMPTY)))
            }
        }
    }
}

fn entry_fields(conversation: bool, draft: &EntryDraft<'_>) -> Markup {
    let (kind, role) = (wire_str(&draft.kind), wire_str(&draft.role));
    html! {
        @if conversation {
            // A conversation's composer sends one thing, a message from
            // the person; the API can post the other kinds and roles.
            input type="hidden" name="kind" value=(kind);
            input type="hidden" name="role" value=(role);
            (composer("message-content", "Type your message…", "Send", draft))
        } @else {
            div .entry-form__meta {
                div .form-group {
                    label .form-label for="entry-kind" { "Type" }
                    select .form-input #entry-kind name="kind" {
                        @for value in ["message", "artifact", "notification", "status"] {
                            option value=(value) selected[value == kind] { (humanize(value)) }
                        }
                    }
                }
                div .form-group {
                    label .form-label for="entry-role" { "From" }
                    select .form-input #entry-role name="role" {
                        // `assistant`, not `agent`: both reach the same
                        // stored value (`agent` is a deserialisation
                        // alias of it) and this is the spelling the
                        // column holds and the schema publishes.
                        @for value in ["user", "assistant", "system"] {
                            option value=(value) selected[value == role] { (humanize(value)) }
                        }
                    }
                }
            }
            (composer("entry-content", "Write a message…", "Add", draft))
        }
    }
}

/// An entry form's text box and its submit button on one row: the box takes
/// the width, the button keeps its own and sits at the box's bottom edge. The
/// box is named by a visually hidden label — a placeholder is not a name.
/// The button is the page's one primary (Send, or Add on a task).
///
/// Every composer follows one rule, stated under the box: Enter submits,
/// Shift+Enter starts a new line (`data-submit-on-enter`, `chrome.js`).
fn composer(id: &str, placeholder: &str, submit: &str, draft: &EntryDraft<'_>) -> Markup {
    let hint_id = format!("{id}-hint");
    let error_id = format!("{id}-error");
    let described_by = match draft.error {
        Some(_) => format!("{hint_id} {error_id}"),
        None => hint_id.clone(),
    };
    html! {
        div .composer {
            label .sr-only for=(id) { "Message" }
            textarea .form-input .composer__input
                id=(id)
                name="content"
                placeholder=(placeholder)
                rows="3"
                required
                data-submit-on-enter
                aria-invalid=[draft.error.map(|_| "true")]
                aria-describedby=(described_by)
                autofocus[draft.error.is_some()]
            { (draft.content) }
            (Action::primary(submit, ActionTarget::Submit { form: None }).render())
        }
        @if let Some(message) = draft.error {
            p .form-error id=(error_id) role="alert" { (message) }
        }
        p .form-hint id=(hint_id) {
            "Enter to " (submit.to_lowercase()) ", Shift+Enter for a new line"
        }
    }
}

fn render_conversation_thread_list(siblings: &[&db::Record], active_id: &str) -> Markup {
    html! {
        div .thread-pane {
            div .thread-pane__head {
                h2 .thread-pane__title {
                    "Conversations"
                }
            }
            div #conversation-list .thread-pane__scroll {
                @if siblings.is_empty() {
                    (components::empty_note("No conversations yet.", None))
                } @else {
                    @for c in siblings {
                        @let id = c.id.as_str();
                        @let title = c.str_field("title");
                        @let updated_at = c.str_field("updated_at");
                        @let is_active = id == active_id;
                        a
                            .thread-card
                            href={"/b/messages/contexts/" (id)}
                            data-context-id=(id)
                            data-active=(if is_active { "true" } else { "false" })
                            aria-current=[is_active.then_some("page")]
                        {
                            div .thread-card__row {
                                span .thread-card__title {
                                    @if title.is_empty() { "Untitled" } @else { (title) }
                                }
                                @if !updated_at.is_empty() {
                                    span .text-muted .thread-card__date {
                                        (components::timestamp(updated_at))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_conversation_messages(entries: &[db::Record], total: i64) -> Result<Markup, WaferError> {
    // See `render_default_view`: the cards are decoded before the markup so
    // a bad row is an error, not a silently missing message.
    let cards = entries
        .iter()
        .map(entry_card)
        .collect::<Result<Vec<_>, _>>()?;
    // The `chat_page` template's `.chat-messages` wrapper already owns
    // scroll, padding, and background for this pane (see
    // styles/layouts/page.css `.page--chat .chat-messages`). We just need
    // the #entries-list ID
    // for the htmx composer's hx-target — no extra scroll container or
    // we double-scroll and end up with a boxed-inside-boxed look.
    Ok(html! {
        // The newest message is the last one: `data-open-at-end` opens the
        // pane there (`ui/assets/chrome.js`, section 5).
        div #entries-list data-open-at-end=(crate::ui::templates::CHAT_MESSAGES_ID) {
            (earlier_note(entries.len(), total))
            @if cards.is_empty() {
                // The pane is the chat's framed surface already: one line in
                // it, as the LLM chat's placeholder is.
                div #entries-empty {
                    (components::empty_note("No messages yet. Send the first one below.", None))
                }
            } @else {
                @for card in &cards {
                    (card)
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_record(id: &str) -> db::Record {
        db::Record {
            id: id.to_string(),
            data: Default::default(),
        }
    }

    #[test]
    fn context_detail_body_uses_chat_page_for_conversation_type() {
        let mut ctx_rec = make_record("ctx-1");
        ctx_rec
            .data
            .insert("type".to_string(), serde_json::json!("conversation"));
        ctx_rec
            .data
            .insert("title".to_string(), serde_json::json!("Hello"));
        ctx_rec
            .data
            .insert("status".to_string(), serde_json::json!("active"));

        let html = render_context_detail_body(&ctx_rec, &[], 0, &[], "ctx-1")
            .expect("the fixture rows decode")
            .into_string();
        assert!(
            html.contains(r#"class="page--chat""#),
            "conversation type should use chat_page template; got: {html}"
        );
        // Messages does NOT enable the right rail.
        assert!(
            !html.contains(r#"class="chat-rail""#),
            "Messages chat view should NOT enable the right rail; got: {html}"
        );
    }

    #[test]
    fn context_detail_body_uses_default_shell_for_task_type() {
        let mut ctx_rec = make_record("ctx-1");
        ctx_rec
            .data
            .insert("type".to_string(), serde_json::json!("task"));
        ctx_rec
            .data
            .insert("title".to_string(), serde_json::json!("Do thing"));
        ctx_rec
            .data
            .insert("status".to_string(), serde_json::json!("open"));

        let html = render_context_detail_body(&ctx_rec, &[], 0, &[], "ctx-1")
            .expect("the fixture rows decode")
            .into_string();
        assert!(
            !html.contains(r#"class="page--chat""#),
            "task type should keep the existing single-pane shell"
        );
        assert!(
            html.contains(r#"id="entries-list""#),
            "single-pane shell still has the entries-list container"
        );
        // The title is the topbar's; the body repeats no heading for it and
        // draws no second way back beside the trail.
        assert!(!html.contains("Do thing"), "{html}");
        // The body's one heading is the "Add to this task" card's, an h2 under the
        // topbar's h1; the entries sit beside that card, not in it, and an
        // empty list is one line, not a framed surface.
        assert_eq!(
            crate::test_support::dom::heading_outline(&html),
            vec![(2, "Add to this task".to_string())],
            "{html}"
        );
        assert!(
            html.contains(concat!(
                r#"<div id="entries-empty"><p class="empty-note">"#,
                "Nothing here yet. Add the first message below.</p></div>"
            )),
            "{html}"
        );
        assert!(
            html.contains(r#"<h2 class="card__title">Add to this task</h2>"#),
            "the form is a titled card: {html}"
        );
        assert!(
            crate::test_support::dom::card_level_inside_card(&html).is_empty(),
            "{html}"
        );
        // Both pickers are labelled, and the composer is the shared row.
        assert!(
            html.contains(r#"<label class="form-label" for="entry-kind">Type</label>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<label class="form-label" for="entry-role">From</label>"#),
            "{html}"
        );
        assert!(
            html.contains(
                r#"<div class="composer"><label class="sr-only" for="entry-content">Message</label>"#
            ),
            "{html}"
        );
    }

    fn entry(role: &str) -> db::Record {
        let mut r = make_record("e-1");
        r.data
            .insert("kind".to_string(), serde_json::json!("message"));
        r.data.insert("role".to_string(), serde_json::json!(role));
        r.data
            .insert("content".to_string(), serde_json::json!("hi"));
        r.data.insert(
            "created_at".to_string(),
            serde_json::json!("2026-05-06T10:00:00Z"),
        );
        r
    }

    /// Entry badges come from the shared component: neutral for kind and
    /// role, warning for a system turn. The person's own turn is the
    /// `--user` card (a slate tint, see card.css), never a danger colour.
    #[test]
    fn entry_cards_draw_shared_badges() {
        let user = entry_card(&entry("user")).expect("decodes").into_string();
        assert!(
            user.contains(r#"class="message-card message-card--user""#),
            "{user}"
        );
        // Kind and role in sentence case at the source: no class transforms
        // their case.
        assert!(
            user.contains(r#"<span class="badge badge-secondary">Message</span>"#),
            "{user}"
        );
        assert!(
            user.contains(r#"<span class="badge badge-secondary">User</span>"#),
            "{user}"
        );
        assert!(user.contains("<time"), "the date is a timestamp: {user}");
        assert!(!user.contains("danger"), "{user}");

        let system = entry_card(&entry("system")).expect("decodes").into_string();
        assert!(
            system.contains(r#"<span class="badge badge-warning">Message</span>"#),
            "{system}"
        );
    }

    #[test]
    fn a_list_row_draws_shared_badges() {
        let mut r = make_record("c-1");
        r.data.insert("type".to_string(), serde_json::json!("task"));
        r.data
            .insert("status".to_string(), serde_json::json!("active"));
        r.data
            .insert("title".to_string(), serde_json::json!("Rotate keys"));
        let html = context_card(&r).into_string();
        assert!(
            html.contains(r#"<span class="badge badge-secondary">Task</span>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<span class="badge badge-success">Active</span>"#),
            "{html}"
        );
    }

    #[test]
    fn context_detail_body_conversation_renders_sibling_thread_list() {
        let mut active = make_record("ctx-1");
        active
            .data
            .insert("type".to_string(), serde_json::json!("conversation"));
        active
            .data
            .insert("title".to_string(), serde_json::json!("Active"));

        let mut sibling = make_record("ctx-2");
        sibling
            .data
            .insert("type".to_string(), serde_json::json!("conversation"));
        sibling
            .data
            .insert("title".to_string(), serde_json::json!("Sibling"));
        sibling.data.insert(
            "updated_at".to_string(),
            serde_json::json!("2026-05-04T10:00:00Z"),
        );

        let html =
            render_context_detail_body(&active, &[], 0, std::slice::from_ref(&sibling), "ctx-1")
                .expect("the fixture rows decode")
                .into_string();
        assert!(
            html.contains(r#"href="/b/messages/contexts/ctx-2""#),
            "sibling link missing: {html}"
        );
        assert!(html.contains("Sibling"));
        assert!(html.contains("Conversations"), "thread-list header missing");
        // A conversation is a link in the list, not a page-level `Card`.
        assert!(
            html.contains(r#"<a class="thread-card" href="/b/messages/contexts/ctx-2""#),
            "{html}"
        );
        assert!(!html.contains(r#"class="card"#), "{html}");
        // Active marker on the active context, not the sibling.
        assert!(html.contains(r#"data-context-id="ctx-1""#));
        assert!(html.contains(r#"data-active="true""#));
    }

    /// An empty conversation is one line in the chat's message pane, the
    /// LLM chat's placeholder, not a framed empty state inside the chat's
    /// frame; the composer's Send is the page's one primary.
    #[test]
    fn an_empty_conversation_is_a_note_in_the_pane_under_one_primary() {
        let mut ctx_rec = make_record("ctx-1");
        ctx_rec
            .data
            .insert("type".to_string(), serde_json::json!("conversation"));
        let html = render_context_detail_body(&ctx_rec, &[], 0, &[], "ctx-1")
            .expect("the fixture rows decode")
            .into_string();
        assert!(
            html.contains(concat!(
                r#"<div id="entries-empty"><p class="empty-note">"#,
                "No messages yet. Send the first one below.</p></div>"
            )),
            "{html}"
        );
        assert!(!html.contains(r#"class="empty""#), "{html}");
        assert_eq!(
            crate::test_support::dom::visible_primaries(&html).0,
            vec![r#"button.btn.btn--primary "Send""#.to_string()],
            "{html}"
        );
    }

    #[test]
    fn context_detail_body_conversation_messages_pane_has_no_inner_scroll() {
        let mut ctx_rec = make_record("ctx-1");
        ctx_rec
            .data
            .insert("type".to_string(), serde_json::json!("conversation"));
        ctx_rec
            .data
            .insert("title".to_string(), serde_json::json!("Hello"));

        let html = render_context_detail_body(&ctx_rec, &[], 0, &[], "ctx-1")
            .expect("the fixture rows decode")
            .into_string();

        // #entries-list still exists for htmx hx-target.
        assert!(html.contains(r#"id="entries-list""#));
        // But it must not carry the redundant overflow/height styling — the
        // .chat-messages wrapper from the chat_page template owns scroll.
        // Heuristic: the entries-list opening tag should NOT include
        // height:100% or overflow-y:auto in its style attribute.
        let entries_pos = html
            .find(r#"id="entries-list""#)
            .expect("entries-list must exist");
        // Walk back from entries-list to the opening `<div`.
        let div_start = html[..entries_pos].rfind("<div").expect("opening div");
        let tag_end = html[div_start..].find('>').expect("tag close") + div_start;
        let opening_tag = &html[div_start..=tag_end];
        assert!(
            !opening_tag.contains("height:100%"),
            "conversation entries-list opening tag still has height:100% — double scroll: {opening_tag}"
        );
        assert!(
            !opening_tag.contains("overflow-y:auto"),
            "conversation entries-list opening tag still has overflow-y:auto — double scroll: {opening_tag}"
        );
    }
}

#[cfg(test)]
mod outage_tests {
    //! The two messages pages during a database outage.
    //!
    //! These were the block's only three swallow sites, and the only ones
    //! that did not even log — while four lines above the entries read, the
    //! context lookup already routes its tail through
    //! `crud::db_error_internal`.

    use super::*;
    use crate::{
        blocks::messages::{
            contracts::Title,
            service::{self, CONTEXTS_TABLE, ENTRIES_TABLE},
            test_support::{ctx_with_messages, routed},
        },
        test_support::{admin_msg, output_http_status, FailingDbOpContext, TestContext},
    };

    async fn seed_conversation(ctx: &TestContext) -> String {
        service::create_context(
            ctx,
            "admin_1",
            "conversation",
            &Title::parse("Renewal").expect("a title"),
            "",
            "",
            None,
            None,
        )
        .await
        .expect("seed a context")
        .id
    }

    /// "No messages yet" is what a fresh deployment renders. An outage
    /// rendered the same empty state.
    #[tokio::test]
    async fn a_failing_context_list_renders_the_error_page_not_no_contexts_yet() {
        let ctx = ctx_with_messages().await.break_reads();
        let out = context_list_page(&ctx, &routed(admin_msg("retrieve", "/b/messages/"))).await;
        assert_eq!(output_http_status(out).await, 500);
    }

    /// The context itself is found and only its entries fail: the page used
    /// to render the conversation with no messages in it.
    #[tokio::test]
    async fn a_failing_entry_list_renders_the_error_page_not_an_empty_conversation() {
        let ctx = ctx_with_messages().await;
        let id = seed_conversation(&ctx).await;

        let failing = FailingDbOpContext::new(ctx.clone(), vec![("database.list", ENTRIES_TABLE)]);
        let msg = routed(admin_msg("retrieve", &format!("/b/messages/contexts/{id}")));
        assert_eq!(
            output_http_status(context_detail_page(&failing, &msg).await).await,
            500
        );
    }

    /// The sibling thread list feeds the conversation view's thread pane —
    /// the same pane whose emptiness hid a dead read in the llm chat page for
    /// several PRs. A failed read must not render as "this is the only
    /// conversation".
    #[tokio::test]
    async fn a_failing_sibling_list_renders_the_error_page_not_a_lone_thread() {
        let ctx = ctx_with_messages().await;
        let id = seed_conversation(&ctx).await;

        // The context lookup is a `database.get` and still lands; only the
        // sibling listing on the contexts table fails.
        let failing = FailingDbOpContext::new(ctx.clone(), vec![("database.list", CONTEXTS_TABLE)]);
        let msg = routed(admin_msg("retrieve", &format!("/b/messages/contexts/{id}")));
        assert_eq!(
            output_http_status(context_detail_page(&failing, &msg).await).await,
            500
        );
    }
}

#[cfg(test)]
mod form_contract_tests {
    //! What the block's three htmx forms put on the wire.
    //!
    //! None of them declares an encoding — and no encoding extension is
    //! shipped with the chrome, so declaring one would change nothing — which
    //! means htmx submits them as `application/x-www-form-urlencoded` with
    //! these field names. `rest.rs`'s handler tests post exactly these bytes;
    //! this module is what keeps the two halves of that contract from
    //! drifting apart.

    use super::*;
    use crate::{
        blocks::messages::{
            contracts::Title,
            test_support::{ctx_with_messages, routed},
        },
        test_support::{admin_msg, output_html},
    };

    fn context_of_type(context_type: &str) -> db::Record {
        let mut record = db::Record {
            id: "ctx-1".to_string(),
            data: Default::default(),
        };
        record
            .data
            .insert("type".to_string(), serde_json::json!(context_type));
        record
    }

    /// The empty state an empty list renders, and the handler that removes it,
    /// name the same element.
    ///
    /// A successful swap has just put a row into the list, so the sentence
    /// saying there is none is false from that moment until the next page
    /// load. Asserted on both ends because an id that only one side spells is
    /// exactly how this stops working.
    fn assert_drops_empty_state(html: &str, id: &str) {
        assert!(
            html.contains(&format!(r#"id="{id}""#)),
            "an empty list must render #{id}; got: {html}"
        );
        assert!(
            html.contains(&format!(r#"data-remove-on-success="{id}""#)),
            "the form that fills the list must drop #{id}; got: {html}"
        );
    }

    fn assert_posts_form_fields(html: &str, post_url: &str, fields: &[&str]) {
        assert!(
            html.contains(&format!(r#"hx-post="{post_url}""#)),
            "form must post to {post_url}; got: {html}"
        );
        assert!(
            !html.contains("hx-ext"),
            "an encoding extension would be inert — none is shipped — so the \
             body is form-encoded either way; got: {html}"
        );
        for field in fields {
            assert!(
                html.contains(&format!(r#"name="{field}""#)),
                "form must send `{field}`; got: {html}"
            );
        }
    }

    /// The list is "Messages" in the topbar, as it is in the sidebar, and a
    /// context's trail leads back to it under the same name.
    #[tokio::test]
    async fn the_pages_are_named_messages_as_the_nav_names_them() {
        let ctx = ctx_with_messages().await;
        let html = output_html(
            context_list_page(&ctx, &routed(admin_msg("retrieve", "/b/messages/"))).await,
        )
        .await;
        assert!(
            html.contains(r#"<h1 class="topbar__title">Messages</h1>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<h2 class="empty__title">No messages yet</h2>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<button class="btn btn--primary" type="submit">Create</button>"#),
            "{html}"
        );
        assert_eq!(
            crate::test_support::dom::visible_primaries(&html).0,
            vec![r#"button.btn.btn--primary "Create""#.to_string()],
            "the form's Create is the page's one primary: {html}"
        );
        // The form is its own card; the list and its empty state
        // sit beside it on the page, not inside it.
        assert_eq!(
            crate::test_support::dom::heading_outline(&html),
            vec![
                (1, "Messages".to_string()),
                (2, "New conversation, task or notification".to_string()),
                (2, "No messages yet".to_string())
            ],
            "{html}"
        );
        assert!(
            crate::test_support::dom::card_level_inside_card(&html).is_empty(),
            "{html}"
        );
    }

    /// "Context" and "entry" are the API's words. Neither reaches a reader:
    /// checked on the text of all three pages, outside the tags that carry
    /// ids and URLs.
    #[tokio::test]
    async fn no_page_says_context_or_entry() {
        let ctx = ctx_with_messages().await;
        let mut paths = vec!["/b/messages/".to_string()];
        for context_type in ["conversation", "task", "notification"] {
            let id = owned_by_admin(&ctx, context_type).await;
            paths.push(format!("/b/messages/contexts/{id}"));
        }
        for path in paths {
            let html = page(&ctx, &path).await;
            let main = &html[html.find("<header class=\"topbar\"").expect("a topbar")..];
            let text: String = main
                .split('<')
                .filter_map(|chunk| chunk.split_once('>').map(|(_, text)| text))
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            for word in ["context", "entry", "entries"] {
                assert!(!text.contains(word), "{path} says {word:?}: {text}");
            }
        }
    }

    /// The admin's own row, through the service.
    async fn owned_by_admin(ctx: &crate::test_support::TestContext, context_type: &str) -> String {
        owned_by(
            ctx,
            admin_msg("retrieve", "/b/messages/").user_id(),
            context_type,
        )
        .await
    }

    async fn owned_by(
        ctx: &crate::test_support::TestContext,
        owner: &str,
        context_type: &str,
    ) -> String {
        let title = Title::parse("Renewal").expect("a title");
        service::create_context(ctx, owner, context_type, &title, "", "", None, None)
            .await
            .expect("seed a row")
            .id
    }

    async fn page(ctx: &crate::test_support::TestContext, path: &str) -> String {
        let msg = routed(admin_msg("retrieve", path));
        output_html(if path == LIST_PATH {
            context_list_page(ctx, &msg).await
        } else {
            context_detail_page(ctx, &msg).await
        })
        .await
    }

    /// The owner gets Rename, Mark as closed and Delete in the header; the
    /// API refuses them to anyone else, so another admin is offered none.
    #[tokio::test]
    async fn only_the_owner_is_offered_the_controls() {
        let ctx = ctx_with_messages().await;
        for context_type in ["conversation", "task", "notification"] {
            let id = owned_by_admin(&ctx, context_type).await;
            let html = page(&ctx, &format!("/b/messages/contexts/{id}")).await;
            let url = format!("/b/messages/api/contexts/{id}");
            for expected in [
                r#"data-modal-target="rename-context">Rename</button>"#.to_string(),
                format!(r#"<form id="rename-form" hx-patch="{url}""#),
                format!(
                    r#"hx-patch="{url}" hx-vals="{{&quot;status&quot;:&quot;closed&quot;}}" hx-swap="none">Mark as closed</button>"#
                ),
                format!(r#"hx-delete="{url}""#),
                format!(r#"data-confirm-label="Delete {context_type}""#),
            ] {
                assert!(html.contains(&expected), "{expected} missing: {html}");
            }

            let other = owned_by(&ctx, "someone-else", context_type).await;
            let html = page(&ctx, &format!("/b/messages/contexts/{other}")).await;
            for control in ["Rename", "Mark as closed", "hx-delete", "hx-patch"] {
                assert!(!html.contains(control), "{control} offered: {html}");
            }
        }
    }

    /// A closed conversation says so and offers Reopen.
    #[tokio::test]
    async fn a_closed_conversation_shows_its_status_and_reopens() {
        let ctx = ctx_with_messages().await;
        let id = owned_by_admin(&ctx, "conversation").await;
        let path = format!("/b/messages/contexts/{id}");
        assert!(!page(&ctx, &path).await.contains("topbar__status"));
        service::update_context(&ctx, &id, Some(CLOSED.to_string()), None, None)
            .await
            .expect("close it");
        let html = page(&ctx, &path).await;
        assert!(
            html.contains(r#"<span class="badge badge-info">Closed</span>"#),
            "{html}"
        );
        assert!(html.contains(">Reopen</button>"), "{html}");
        assert!(!html.contains("Mark as closed"), "{html}");
    }

    /// A context with more entries than one page shows its newest, oldest
    /// first, says how many it leaves out, and names what scrolls to the end.
    #[tokio::test]
    async fn a_long_context_opens_at_its_newest_entries() {
        let ctx = ctx_with_messages().await;
        for (context_type, scroller) in
            [("conversation", "chat-messages"), ("task", "entries-list")]
        {
            let id = owned_by_admin(&ctx, context_type).await;
            for n in 0..=ENTRIES_SHOWN {
                wafer_core::clients::database::create(
                    &ctx,
                    service::ENTRIES_TABLE,
                    crate::util::json_map(serde_json::json!({
                        "context_id": id,
                        "kind": "message",
                        "role": "user",
                        "content": format!("entry-{n:03}."),
                        "created_at": format!("2026-01-01T{:02}:{:02}:00Z", n / 60, n % 60),
                    })),
                )
                .await
                .expect("seed an entry");
            }
            let html = page(&ctx, &format!("/b/messages/contexts/{id}")).await;
            assert!(
                !html.contains("entry-000."),
                "the oldest is the one left out"
            );
            let first = html.find("entry-001.").expect("the second oldest is shown");
            let last = html.find("entry-200.").expect("the newest is shown");
            assert!(first < last, "drawn oldest first");
            assert!(
                html.contains("Showing the latest 200 of 201 messages."),
                "{html}"
            );
            assert!(
                html.contains(&format!(r#"data-open-at-end="{scroller}""#))
                    && html.contains(&format!(r#"id="{scroller}""#)),
                "{html}"
            );
        }
    }

    /// Enter submits in both composers, and both say so under the box.
    #[test]
    fn both_composers_follow_one_enter_rule() {
        for (context_type, hint) in [
            ("conversation", "Enter to send, Shift+Enter for a new line"),
            ("task", "Enter to add, Shift+Enter for a new line"),
        ] {
            let html = entry_form(&context_of_type(context_type), &EntryDraft::EMPTY).into_string();
            assert!(html.contains("data-submit-on-enter"), "{html}");
            assert!(html.contains(hint), "{html}");
        }
    }

    /// The conversation list shows the time beside the date.
    #[test]
    fn the_conversation_list_shows_the_time() {
        let mut record = context_of_type("conversation");
        record.data.insert(
            "updated_at".to_string(),
            serde_json::json!("2026-05-04T10:07:00Z"),
        );
        let html = render_conversation_thread_list(&[&record], "ctx-1").into_string();
        assert!(html.contains("2026-05-04 10:07 UTC</time>"), "{html}");
    }

    /// A title stored before the limit existed is drawn whole in the Rename
    /// box, where it can be shortened.
    #[test]
    fn an_over_long_stored_title_is_whole_in_the_rename_box() {
        let long = "L".repeat(TITLE_MAX_LEN + 1);
        let html = rename_form("ctx-1", &long, None).into_string();
        assert!(html.contains(&format!(r#"value="{long}""#)), "{html}");
        assert!(
            html.contains(&format!(r#"maxlength="{TITLE_MAX_LEN}""#)),
            "{html}"
        );
    }

    #[tokio::test]
    async fn the_new_context_form_posts_the_fields_create_context_reads() {
        let ctx = ctx_with_messages().await;
        let html = output_html(
            context_list_page(&ctx, &routed(admin_msg("retrieve", "/b/messages/"))).await,
        )
        .await;
        assert_posts_form_fields(&html, "/b/messages/api/contexts", &["type", "title"]);
        assert_drops_empty_state(&html, "context-list-empty");
    }

    #[test]
    fn the_conversation_composer_posts_the_fields_add_entry_reads() {
        let html =
            render_context_detail_body(&context_of_type("conversation"), &[], 0, &[], "ctx-1")
                .expect("the fixture row decodes")
                .into_string();
        assert_posts_form_fields(
            &html,
            "/b/messages/api/contexts/ctx-1/entries",
            &["kind", "role", "content"],
        );
        assert_drops_empty_state(&html, "entries-empty");
    }

    #[test]
    fn the_default_view_composer_posts_the_fields_add_entry_reads() {
        let html = render_context_detail_body(&context_of_type("task"), &[], 0, &[], "ctx-1")
            .expect("the fixture row decodes")
            .into_string();
        assert_posts_form_fields(
            &html,
            "/b/messages/api/contexts/ctx-1/entries",
            &["kind", "role", "content"],
        );
        assert_drops_empty_state(&html, "entries-empty");
    }
}
