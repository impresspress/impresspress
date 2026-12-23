//! Server-rendered administration pages for tickets and ticket types.
//!
//! Every write these pages make goes through an htmx form posted to one of
//! the block's own admin routes (`forms`), which answers with the region it
//! changed and a toast — never `fetch` plus a page reload.

use std::collections::HashMap;

use maud::{html, Markup};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ConfigVar, Message, OutputStream, WaferError};

use super::{
    config::SecurityReadiness,
    models::{
        ActorType, EscalationKind, FieldRefusal, Priority, TicketField, TicketSource, TicketStatus,
        NOTE_MAX_CHARS, REASON_MAX_CHARS,
    },
    people::{self, People},
    repo, service,
};
use crate::{
    blocks::{admin::masked_config::MaskedValue, auth::repo::users::UserIdentity},
    endpoint_match,
    ui::{
        self,
        components::{
            self, humanize, Action, ActionTarget, BadgeVariant, CalloutTone, Card, DataTable,
            HeaderAction, Modal, TableCol, TableRow,
        },
        icons,
        shell::Crumb,
        templates::{self, DetailMeta},
    },
    util::RecordExt,
};

/// The inbox, and the prefix of every ticket's own page.
pub(super) const INBOX: &str = "/b/tickets/admin/tickets";
/// The ticket types page, and the prefix of every type's update route.
pub(super) const TYPES: &str = "/b/tickets/admin/types";
/// The "New ticket" modal on the inbox.
const CREATE_TICKET_MODAL: &str = "create-ticket";
/// The "New ticket type" modal on the types page.
pub(super) const CREATE_TYPE_MODAL: &str = "create-type";
/// The inbox's New ticket trigger: the header's primary and the empty
/// inbox's secondary copy are drawn from this one label, target and icon.
const NEW_TICKET: (&str, ActionTarget<'static>, fn() -> Markup) = (
    "New ticket",
    ActionTarget::Modal(CREATE_TICKET_MODAL),
    icons::plus,
);
/// The types page's New type trigger, likewise for the header and the empty
/// list.
const NEW_TYPE: (&str, ActionTarget<'static>, fn() -> Markup) = (
    "New type",
    ActionTarget::Modal(CREATE_TYPE_MODAL),
    icons::plus,
);
/// The element a ticket's workflow and note forms swap with the re-rendered
/// ticket.
pub(super) const DETAIL_REGION: &str = "ticket-detail";
/// The Workflow form, which a refused save swaps with itself: as it was sent,
/// with the refusal at the field it is about.
pub(super) const WORKFLOW_FORM: &str = "ticket-workflow";
/// The note form and the New ticket form, each swapped with itself in the
/// same way when it is refused.
pub(super) const NOTE_FORM: &str = "ticket-note-form";
pub(super) const NEW_TICKET_FORM: &str = "new-ticket-form";
/// The element the type forms swap with the re-rendered type list.
pub(super) const TYPES_REGION: &str = "ticket-types";
/// The inbox's filter parameters, in the order the pagination links carry
/// them.
const FILTER_KEYS: [&str; 5] = ["status", "priority", "type_id", "source", "assignee_id"];
/// What every submit button carries: htmx disables it while its request is
/// in flight, so a slow answer cannot be submitted twice.
const DISABLE_WHILE_SENDING: &str = "find button[type='submit']";

pub async fn inbox(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let (_, page_size, offset) = msg.pagination_params(25);
    let assignees = match InboxAssignees::load(ctx, msg.query("assignee_id")).await {
        Ok(assignees) => assignees,
        Err(error) => {
            return error_page(
                ctx,
                msg,
                Section::Inbox,
                error,
                "Could not load the ticket assignees",
            )
            .await
        }
    };
    let filters = repo::TicketFilters {
        status: option(msg.query("status")),
        priority: option(msg.query("priority")),
        type_id: option(msg.query("type_id")),
        source: option(msg.query("source")),
        assignee: people::assignee_filter(msg.query("assignee_id"), &assignees.assignable),
    };
    let tickets =
        match repo::list_tickets(ctx, &filters, page_size.min(100) as u32, offset as i64).await {
            Ok(rows) => rows,
            Err(error) => {
                return error_page(ctx, msg, Section::Inbox, error, "Could not load tickets").await
            }
        };
    // The type filter and the New ticket form are drawn from this list, so an
    // empty one would say the deployment has no ticket types; a failed read
    // fails the page instead.
    let types = match repo::list_types(ctx, false, 100, 0).await {
        Ok(rows) => rows.records,
        Err(error) => {
            return error_page(
                ctx,
                msg,
                Section::Inbox,
                error,
                "Could not load ticket types",
            )
            .await
        }
    };
    // A type past the first hundred can still be what the list is filtered
    // by, and is then offered under its title too.
    let mut filter_types = types.clone();
    let filtered_type = msg.query("type_id");
    if !filtered_type.is_empty() && !types.iter().any(|kind| kind.id == filtered_type) {
        match repo::get_type(ctx, filtered_type).await {
            Ok(kind) => filter_types.push(kind),
            Err(error) if error.code == wafer_run::ErrorCode::NotFound => {}
            Err(error) => {
                return error_page(
                    ctx,
                    msg,
                    Section::Inbox,
                    error,
                    "Could not load ticket types",
                )
                .await
            }
        }
    }
    let filtered = FILTER_KEYS.iter().any(|key| !msg.query(key).is_empty());
    let pagination = std::num::NonZeroU32::new(page_size.min(100) as u32).map(|per_page| {
        components::pagination(
            tickets.page as u32,
            per_page,
            tickets.total_count as u32,
            &inbox_pagination_base(msg),
        )
    });
    let content = html! {
        (templates::list_page(
            Some(filter_form(
                msg,
                &filter_types,
                &assignees.options(), filtered)),
            ticket_table(&tickets.records, inbox_empty_state(msg)),
            pagination,
        ))
        (create_ticket_modal(&types))
    };
    let (new_ticket, new_ticket_target, new_ticket_icon) = NEW_TICKET;
    shell(
        ctx,
        msg,
        ui::Shell::admin("Tickets", "Tickets")
            .subtitle("Public reports and internal work items")
            .primary_action(
                HeaderAction::new(new_ticket, new_ticket_target).icon(new_ticket_icon()),
            ),
        Section::Inbox,
        content,
    )
    .await
}

pub async fn detail(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let view = match TicketPage::load(ctx, msg.var("id")).await {
        Ok(view) => view,
        Err(error) if error.code == wafer_run::ErrorCode::NotFound => {
            return ui::not_found_response(ctx, msg).await
        }
        Err(error) => {
            return error_page(ctx, msg, Section::Inbox, error, "Could not load ticket").await
        }
    };
    let title = view.title();
    shell(
        ctx,
        msg,
        ui::Shell::admin(&title, &title).trail(tickets_trail(&title)),
        Section::Inbox,
        detail_region(&view, Keep::Neither),
    )
    .await
}

pub async fn types(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let types = match repo::list_types(ctx, false, 100, 0).await {
        Ok(rows) => rows.records,
        Err(error) => {
            return error_page(
                ctx,
                msg,
                Section::Types,
                error,
                "Could not load ticket types",
            )
            .await
        }
    };
    let content = html! {
        (types_region(&types))
        (Modal::new(CREATE_TYPE_MODAL, "New ticket type").render(html! {
            form hx-post=(TYPES) hx-target={ "#" (TYPES_REGION) } hx-swap="outerHTML"
                hx-disabled-elt=(DISABLE_WHILE_SENDING) data-reset-on-success {
                (type_fields("type-new", None))
                (components::modal_footer(html! {
                    (components::modal_cancel())
                    (Action::primary("Create type", ActionTarget::Submit { form: None }).render())
                }))
            }
        }))
    };
    let (new_type, new_type_target, new_type_icon) = NEW_TYPE;
    shell(
        ctx,
        msg,
        ui::Shell::admin("Ticket types", "Types")
            .trail(tickets_trail("Types"))
            .subtitle("The categories every ticket is filed under")
            .primary_action(HeaderAction::new(new_type, new_type_target).icon(new_type_icon())),
        Section::Types,
        content,
    )
    .await
}

pub async fn settings(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let readiness = match SecurityReadiness::load(ctx, msg).await {
        Ok(readiness) => readiness,
        Err(e) => {
            return error_page(
                ctx,
                msg,
                Section::Settings,
                e,
                "ticket settings page: config read failed",
            )
            .await
        }
    };
    let vars = super::config::config_vars();
    // Masked by the admin block, which owns the variables table and the
    // rule (the stored sensitive flag included) for what may be shown.
    let current = match crate::blocks::admin::masked_config::read_own(ctx).await {
        Ok(values) => values,
        Err(e) => {
            return error_page(
                ctx,
                msg,
                Section::Settings,
                e,
                "ticket settings page: masked config read failed",
            )
            .await
        }
    };
    let public_form = html! {
        a .btn .btn--secondary href="/b/tickets/submit" target="_blank" rel="noopener" {
            "Open the public form"
        }
    };
    let rows = vars
        .iter()
        .map(|var| {
            let value = current.iter().find(|value| value.key == var.key);
            TableRow::new(vec![
                html! {
                    span .data-table__title { (var.name) }
                    code .ticket-setting-key { (components::breakable_id(&var.key)) }
                },
                setting_value(var, value),
                html! { (var.description) },
            ])
        })
        .collect();
    let content = html! {
        @if readiness.ready {
            (components::callout(
                CalloutTone::Info,
                "Public reporting is on",
                html! { p { "The public form accepts reports. Every check below passes." } },
                Some(public_form),
            ))
        } @else {
            (components::callout(
                CalloutTone::Warning,
                "Public reporting is off",
                html! {
                    p { "The public form accepts reports only once all of these are fixed:" }
                    ul .ticket-reasons { @for reason in &readiness.reasons { li { (humanize(reason)) } } }
                },
                Some(public_form),
            ))
        }
        (Card::titled("Configuration", DataTable::new(&SETTING_COLUMNS).rows(rows).render())
            .subtitle(
                "These settings are changed on the Variables page. Secrets are never shown \
                 here, only whether they are set. Open tickets and tickets under legal hold \
                 are never deleted, whatever the retention settings say.",
            )
            .action(Action::secondary(
                "Edit in variables",
                ActionTarget::Link(&crate::blocks::admin::variables_search_href(
                    super::config::KEY_PREFIX,
                )),
            ))
            .flush()
            .render())
    };
    shell(
        ctx,
        msg,
        ui::Shell::admin("Ticket settings", "Settings")
            .trail(tickets_trail("Settings"))
            .subtitle("Public reporting and retention"),
        Section::Settings,
        content,
    )
    .await
}

pub async fn endpoints(ctx: &dyn Context, msg: &Message) -> OutputStream {
    // A row that answers JSON publishes its response schema; every other row
    // is a page or a form action of these admin pages.
    let (api, pages): (Vec<_>, Vec<_>) = endpoint_match::declare(super::ROUTES)
        .into_iter()
        .partition(|endpoint| endpoint.output_schema.is_some());
    let content = html! {
        (Card::titled("JSON API", components::endpoint_table("JSON API endpoints", &api))
            .subtitle(
                "For scripts and agents. Admin routes need an administrator's session or \
                 API key.",
            )
            .flush()
            .render())
        (Card::titled(
            "Pages and form actions",
            components::endpoint_table("Page and form action endpoints", &pages),
        )
        .subtitle("The public report form, and what these admin pages load and submit.")
        .flush()
        .render())
    };
    shell(
        ctx,
        msg,
        ui::Shell::admin("Ticket endpoints", "Endpoints")
            .trail(tickets_trail("Endpoints"))
            .subtitle("Every route the tickets block serves"),
        Section::Endpoints,
        content,
    )
    .await
}

// ---------------------------------------------------------------------------
// Inbox
// ---------------------------------------------------------------------------

/// The inbox's columns. Narrow, the type, source and date move to a line under
/// the subject (table.css `.ticket-table--inbox`, which hides headers and cells
/// by their label: a column renamed here is renamed there).
const TICKET_COLUMNS: [TableCol<'static>; 6] = [
    TableCol::new("Ticket").primary(),
    TableCol::new("Status"),
    TableCol::new("Priority"),
    TableCol::new("Type").optional(),
    TableCol::new("Source"),
    TableCol::new("Created"),
];

/// The empty inbox's New ticket: the header's trigger again, as a secondary
/// — the header holds the page's one primary.
fn new_ticket_button() -> Markup {
    let (label, target, icon) = NEW_TICKET;
    Action::secondary(label, target).icon(icon()).render()
}

/// Whom the inbox's Assignee filter can narrow the list to.
struct InboxAssignees {
    assignable: Vec<UserIdentity>,
    /// The other assignees tickets hold, and the filter's own value when it
    /// is an id that is none of the above.
    others: Vec<String>,
    /// The accounts behind `others`.
    people: People,
}

impl InboxAssignees {
    async fn load(ctx: &dyn Context, filter: &str) -> Result<Self, WaferError> {
        let assignable = people::assignable(ctx).await?;
        let mut others = repo::held_assignees(ctx).await?;
        if !["", people::UNASSIGNED, people::NOT_ADMINISTRATOR].contains(&filter)
            && !others.iter().any(|id| id == filter)
        {
            others.push(filter.to_string());
        }
        others.retain(|id| !assignable.iter().any(|person| person.id == *id));
        let ids: Vec<&str> = others.iter().map(String::as_str).collect();
        let people = people::named(ctx, &ids).await?;
        Ok(Self {
            assignable,
            others,
            people,
        })
    }

    /// Unassigned, the active administrators, then everyone else tickets are
    /// assigned to: together, and one by one as the ticket page names them.
    fn options(&self) -> Vec<(String, String)> {
        let mut options = vec![(people::UNASSIGNED.to_string(), "Unassigned".to_string())];
        options.extend(assignee_options(&self.assignable, &self.people, None));
        options.push((
            people::NOT_ADMINISTRATOR.to_string(),
            "Not an active administrator".to_string(),
        ));
        let mut others: Vec<(String, String)> = self
            .others
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    assignee_name(&self.assignable, &self.people, id),
                )
            })
            .collect();
        others.sort_by_cached_key(|(id, name)| (name.to_lowercase(), id.clone()));
        options.extend(others);
        options
    }
}

/// The inbox filters: one labelled control per filter, every option drawn
/// from the value set the list endpoint accepts.
fn filter_form(
    msg: &Message,
    types: &[db::Record],
    assignees: &[(String, String)],
    filtered: bool,
) -> Markup {
    let statuses: Vec<(&str, String)> = TicketStatus::ALL
        .iter()
        .map(|s| (s.as_str(), humanize(s.as_str())))
        .collect();
    let priorities: Vec<(&str, String)> = Priority::ALL
        .iter()
        .map(|p| (p.as_str(), humanize(p.as_str())))
        .collect();
    let kinds: Vec<(&str, String)> = types
        .iter()
        .map(|kind| {
            (
                kind.id.as_str(),
                service::str_field(kind, "title").to_string(),
            )
        })
        .collect();
    let sources: Vec<(&str, String)> = TicketSource::ALL
        .iter()
        .map(|s| (s.as_str(), source_label(s.as_str()).to_string()))
        .collect();
    let assignees: Vec<(&str, String)> = assignees
        .iter()
        .map(|(value, label)| (value.as_str(), label.clone()))
        .collect();
    let active = FILTER_KEYS
        .iter()
        .filter(|key| !msg.query(key).is_empty())
        .count();
    html! {
        // A disclosure below 720px, so a phone sees the tickets first; above
        // it the summary is hidden and the filters always show
        // (`.ticket-filters-disclosure` in card.css).
        details .ticket-filters-disclosure {
        summary .ticket-filters-disclosure__summary {
            "Filters" @if active > 0 { " (" (active) ")" }
        }
        form .ticket-filters method="get" action=(INBOX) {
            (filter_select("status", "Status", "All statuses", &statuses, msg))
            (filter_select("priority", "Priority", "All priorities", &priorities, msg))
            (filter_select("type_id", "Type", "All types", &kinds, msg))
            (filter_select("source", "Source", "All sources", &sources, msg))
            (filter_select("assignee_id", "Assignee", "Anyone or no one", &assignees, msg))
            div .ticket-filters__actions {
                (Action::secondary("Apply filters", ActionTarget::Submit { form: None }).render())
                @if filtered { (Action::quiet("Clear", ActionTarget::Link(INBOX)).render()) }
            }
        }
        }
    }
}

/// One filter. A value the list is filtered by that is none of `options` (a
/// bookmarked address, say) is shown as the selected option all the same:
/// the control never says one thing while the list is filtered by another.
fn filter_select(
    name: &str,
    label: &str,
    all: &str,
    options: &[(&str, String)],
    msg: &Message,
) -> Markup {
    let id = format!("ticket-filter-{name}");
    let selected = msg.query(name);
    html! {
        div .form-group {
            label .form-label for=(id) { (label) }
            select .form-select id=(id) name=(name) {
                option value="" { (all) }
                @for (value, text) in options {
                    option value=(value) selected[*value == selected] { (text) }
                }
                @if !selected.is_empty() && !options.iter().any(|(value, _)| *value == selected) {
                    option value=(selected) selected { (people::unknown(selected)) }
                }
            }
        }
    }
}

/// The people an Assignee picker offers, as `(account id, label)`: everyone
/// assignable, then `current` when it is none of them — a stored or sent
/// value stays selected as what it is, so saving another field does not
/// reassign the ticket.
fn assignee_options(
    assignable: &[UserIdentity],
    people: &People,
    current: Option<&str>,
) -> Vec<(String, String)> {
    let mut options: Vec<(String, String)> = assignable
        .iter()
        .map(|person| (person.id.clone(), people::full_name(person)))
        .collect();
    if let Some(id) = current
        .filter(|id| !id.is_empty())
        .filter(|id| !assignable.iter().any(|person| person.id == *id))
    {
        options.push((id.to_string(), assignee_name(assignable, people, id)));
    }
    options
}

/// The assignee `id` by name. One who cannot be assigned a ticket any more
/// is still named, and said to be so; an id no account has is "Unknown".
fn assignee_name(assignable: &[UserIdentity], people: &People, id: &str) -> String {
    if let Some(person) = assignable.iter().find(|person| person.id == id) {
        return people::full_name(person);
    }
    match people.get(id) {
        Some(person) => format!(
            "{} \u{2013} not an active administrator",
            people::full_name(person)
        ),
        None => people::unknown(id),
    }
}

/// The inbox's empty state: its title, its text, and whether it offers to
/// clear the filters (or else to create a ticket).
fn inbox_empty_state(msg: &Message) -> (&'static str, &'static str, bool) {
    let active: Vec<&str> = FILTER_KEYS
        .into_iter()
        .filter(|key| !msg.query(key).is_empty())
        .collect();
    if active.is_empty() {
        (
            "No tickets yet",
            "Reports sent through the public form and tickets you create appear here.",
            false,
        )
    } else if active == ["assignee_id"] && msg.query("assignee_id") == people::NOT_ADMINISTRATOR {
        (
            "No tickets are assigned to someone who is no longer an administrator",
            "Every assigned ticket is with an active administrator.",
            true,
        )
    } else {
        (
            "No tickets match these filters",
            "Try another status or priority, or clear the filters to see every ticket.",
            true,
        )
    }
}

fn ticket_table(
    tickets: &[db::Record],
    (empty_title, empty_text, clear): (&str, &str, bool),
) -> Markup {
    let rows = tickets
        .iter()
        .map(|ticket| {
            TableRow::new(vec![
                html! {
                    span .data-table__title { (service::str_field(ticket, "subject")) }
                    span .ticket-ref { (service::str_field(ticket, "reference")) }
                    // The type, source and date columns, when the table is
                    // too narrow for them.
                    span .ticket-table__meta {
                        (service::str_field(ticket, "type_title_snapshot")) " · "
                        (source_label(service::str_field(ticket, "source"))) " · "
                        (components::timestamp(service::str_field(ticket, "created_at")))
                    }
                },
                status_badge(service::str_field(ticket, "status")),
                priority_badge(service::str_field(ticket, "priority")),
                html! { (service::str_field(ticket, "type_title_snapshot")) },
                html! { (source_label(service::str_field(ticket, "source"))) },
                components::timestamp(service::str_field(ticket, "created_at")),
            ])
        })
        .collect();
    let table = DataTable::new(&TICKET_COLUMNS).rows(rows).row_href(|i| {
        tickets
            .get(i)
            .map(|ticket| format!("{INBOX}/{}", ticket.id))
    });
    let way_on = if clear {
        html! { a .btn .btn--secondary href=(INBOX) { "Clear filters" } }
    } else {
        new_ticket_button()
    };
    let table = table.empty_state(empty_title, empty_text, Some(way_on));
    html! { div .ticket-table .ticket-table--inbox { (table.render()) } }
}

fn create_ticket_modal(types: &[db::Record]) -> Markup {
    let any_active = types.iter().any(|kind| service::bool_field(kind, "active"));
    components::modal(
        CREATE_TICKET_MODAL,
        "New internal ticket",
        html! {
            @if !any_active {
                (components::callout(
                    CalloutTone::Info,
                    "No active ticket type",
                    html! { p { "Every ticket is filed under a type. Create or activate one first." } },
                    Some(html! { a .btn .btn--secondary href=(TYPES) { "Manage types" } }),
                ))
            } @else {
                (new_ticket_form(types, &NewTicketValues::default(), None))
            }
        },
    )
}

/// What the New ticket form holds: nothing, or a refused submission as it was
/// sent.
#[derive(Default)]
pub(super) struct NewTicketValues {
    pub(super) type_id: String,
    pub(super) subject: String,
    pub(super) description: String,
    pub(super) priority: String,
}

/// The New ticket form holding `values`, with `refusal` at the field it is
/// about. It offers the active types, and the one sent whatever has become of
/// it.
pub(super) fn new_ticket_form(
    types: &[db::Record],
    values: &NewTicketValues,
    refusal: Option<&FieldRefusal>,
) -> Markup {
    let mut kinds: Vec<(String, String)> = types
        .iter()
        .filter(|kind| service::bool_field(kind, "active") || kind.id == values.type_id)
        .map(|kind| {
            (
                kind.id.clone(),
                service::str_field(kind, "title").to_string(),
            )
        })
        .collect();
    let mut priorities = vec![(String::new(), "The type's default".to_string())];
    priorities.extend(
        Priority::ALL
            .iter()
            .map(|priority| (priority.to_string(), humanize(priority.as_str()))),
    );
    for (options, value) in [
        (&mut kinds, &values.type_id),
        (&mut priorities, &values.priority),
    ] {
        if !value.is_empty() && !options.iter().any(|(option, _)| option == value) {
            options.push((value.clone(), people::unknown(value)));
        }
    }
    let kind = FieldNote::of(refusal, TicketField::Type, "new-ticket-type", false);
    let subject = FieldNote::of(refusal, TicketField::Subject, "new-ticket-subject", true);
    let description = FieldNote::of(
        refusal,
        TicketField::Description,
        "new-ticket-description",
        true,
    );
    let priority = FieldNote::of(refusal, TicketField::Priority, "new-ticket-priority", false);
    html! {
        // A created ticket answers with a redirect to its own page, so
        // nothing on this page is swapped; a refusal swaps this form.
        form id=(NEW_TICKET_FORM) hx-post=(INBOX) hx-swap="none"
            hx-disabled-elt=(DISABLE_WHILE_SENDING) {
            div .form-group {
                label .form-label .required for=(kind.id) { "Type" }
                (field_select(&kind, "type_id", &kinds, &values.type_id, true))
                (kind.error())
            }
            div .form-group {
                label .form-label .required for=(subject.id) { "Subject" }
                input .form-input id=(subject.id) name="subject" minlength="5" maxlength="160"
                    required value=(values.subject)
                    aria-invalid=[subject.invalid()]
                    aria-describedby=[subject.described_by()]
                    autofocus[subject.error.is_some()];
                p .form-hint id=(subject.hint_id()) { "One line, 5–160 characters." }
                (subject.error())
            }
            div .form-group {
                label .form-label .required for=(description.id) { "Description" }
                textarea .form-textarea id=(description.id) name="description" rows="5"
                    minlength="20" maxlength="4000" required
                    aria-invalid=[description.invalid()]
                    aria-describedby=[description.described_by()]
                    autofocus[description.error.is_some()] { (values.description) }
                p .form-hint id=(description.hint_id()) {
                    "At least 20 characters. Kept as the original report and cannot be "
                    "edited later."
                }
                (description.error())
            }
            div .form-group {
                label .form-label for=(priority.id) { "Priority" }
                (field_select(&priority, "priority", &priorities, &values.priority, false))
                (priority.error())
            }
            (components::modal_footer(html! {
                (components::modal_cancel())
                (Action::primary("Create ticket", ActionTarget::Submit { form: None }).render())
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Ticket detail
// ---------------------------------------------------------------------------

/// Everything the ticket page draws, read once.
pub(super) struct TicketPage {
    detail: service::TicketDetail,
    /// The ticket type's review track; `None` when the type row is gone.
    escalation: Option<String>,
    /// Everyone the ticket may be assigned to.
    assignable: Vec<UserIdentity>,
    /// The accounts the ticket and its timeline name.
    people: People,
    /// The number of each ticket this one or its timeline names as an
    /// original, by id; one deleted since is absent.
    references: HashMap<String, String>,
}

impl TicketPage {
    /// The ticket `id`, its timeline and analyses, its type's escalation and
    /// the names behind the ids it stores. A ticket whose type row is gone
    /// has no escalation; a read that failed does not say so, and is
    /// returned rather than shown as "none" or "Unknown".
    pub(super) async fn load(ctx: &dyn Context, id: &str) -> Result<Self, WaferError> {
        let detail = service::detail(ctx, id).await?;
        let escalation =
            match repo::get_type(ctx, service::str_field(&detail.ticket, "type_id")).await {
                Ok(row) => Some(service::str_field(&row, "escalation_kind").to_string()),
                Err(error) if error.code == wafer_run::ErrorCode::NotFound => None,
                Err(error) => return Err(error),
            };

        let mut accounts = vec![service::str_field(&detail.ticket, "assignee_id").to_string()];
        let mut originals = vec![service::str_field(&detail.ticket, "duplicate_of").to_string()];
        for event in &detail.events {
            accounts.push(service::str_field(event, "actor_id").to_string());
            let recorded = RecordedChange::of(event);
            for values in [&recorded.set, &recorded.previous] {
                accounts.extend(text_value(values, "assignee_id").map(str::to_string));
                originals.extend(text_value(values, "duplicate_of").map(str::to_string));
            }
        }
        let accounts: Vec<&str> = accounts.iter().map(String::as_str).collect();
        let originals: Vec<&str> = originals.iter().map(String::as_str).collect();
        Ok(Self {
            assignable: people::assignable(ctx).await?,
            people: people::named(ctx, &accounts).await?,
            references: repo::references_by_id(ctx, &originals).await?,
            detail,
            escalation,
        })
    }

    /// The page's title: the ticket's number and its subject.
    fn title(&self) -> String {
        format!(
            "{}: {}",
            service::str_field(&self.detail.ticket, "reference"),
            self.detail.untrusted_report.subject
        )
    }

    /// The ticket `id` as people know it: its number, or the stored id when
    /// the ticket is gone.
    fn reference<'a>(&'a self, id: &'a str) -> &'a str {
        self.references.get(id).map_or(id, String::as_str)
    }

    fn assignee_name(&self, id: &str) -> String {
        assignee_name(&self.assignable, &self.people, id)
    }
}

/// What the Workflow form holds: the ticket's stored values, or a refused
/// submission as it was sent.
pub(super) struct WorkflowValues {
    pub(super) status: String,
    pub(super) priority: String,
    pub(super) assignee_id: String,
    pub(super) duplicate_of: String,
    pub(super) reason: String,
    pub(super) legal_hold: bool,
}

impl WorkflowValues {
    fn stored(view: &TicketPage) -> Self {
        let ticket = &view.detail.ticket;
        let text = |name| service::str_field(ticket, name).to_string();
        Self {
            status: text("status"),
            priority: text("priority"),
            assignee_id: text("assignee_id"),
            duplicate_of: view
                .reference(service::str_field(ticket, "duplicate_of"))
                .to_string(),
            reason: String::new(),
            legal_hold: service::bool_field(ticket, "legal_hold"),
        }
    }
}

/// The form a swap of the ticket page body leaves in the page as it is, with
/// whatever is typed in it (`hx-preserve`).
///
/// The body holds two forms, and saving one redraws the timeline and the rail
/// around both, so each save keeps the other's form. A page load keeps
/// neither: the form in the page then may be another ticket's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Keep {
    Neither,
    Workflow,
    Note,
}

/// The whole ticket page body: what the workflow and note forms swap.
pub(super) fn detail_region(view: &TicketPage, keep: Keep) -> Markup {
    let ticket = &view.detail.ticket;
    let report = &view.detail.untrusted_report;
    let id = ticket.id.as_str();
    let status = service::str_field(ticket, "status");
    let legal_hold = service::bool_field(ticket, "legal_hold");
    let escalated = view
        .escalation
        .as_deref()
        .filter(|kind| *kind != EscalationKind::None.as_str());

    // One card per section beside the meta rail, the escalation notice
    // above them; the workflow's Save changes is the page's one primary.
    let mut sections = Vec::new();
    if let Some(kind) = escalated {
        sections.push(components::callout(
            CalloutTone::Warning,
            &format!("{} review required", humanize(kind)),
            html! {
                p {
                    "A person must review this ticket. Do not contact the reporter or "
                    "change content automatically."
                }
            },
            None,
        ));
    }
    sections.push(
        Card::titled(
            "Original report",
            html! { p .ticket-report .pre-wrap { (&report.description) } },
        )
        .render(),
    );
    sections.push(
        Card::titled(
            "Workflow",
            workflow_form(
                view,
                &WorkflowValues::stored(view),
                None,
                keep == Keep::Workflow,
            ),
        )
        .render(),
    );
    sections.push(activity_section(id, view, keep == Keep::Note));
    sections.push(analyses_section(&view.detail));

    let assignee = service::str_field(ticket, "assignee_id");
    let duplicate_of = service::nullable_str_field(ticket, "duplicate_of").unwrap_or("");
    let expires_at = service::nullable_str_field(ticket, "expires_at").unwrap_or("");
    let mut meta = vec![
        DetailMeta {
            key: "Status",
            value: html! {
                span .ticket-badges {
                    (status_badge(status))
                    @if legal_hold { (components::badge(BadgeVariant::Warning, "Legal hold")) }
                }
            },
        },
        DetailMeta {
            key: "Priority",
            value: priority_badge(service::str_field(ticket, "priority")),
        },
        DetailMeta {
            key: "Type",
            value: html! { (service::str_field(ticket, "type_title_snapshot")) },
        },
        DetailMeta {
            key: "Source",
            value: html! { (source_label(service::str_field(ticket, "source"))) },
        },
        DetailMeta {
            key: "Assignee",
            value: html! {
                @if assignee.is_empty() { span .text-muted { "Unassigned" } }
                @else { (components::breakable_id(&view.assignee_name(assignee))) }
            },
        },
        DetailMeta {
            key: "Created",
            value: components::timestamp(service::str_field(ticket, "created_at")),
        },
        DetailMeta {
            key: "Updated",
            value: components::timestamp(service::str_field(ticket, "updated_at")),
        },
        DetailMeta {
            key: "Deleted after",
            value: html! {
                @if !expires_at.is_empty() { (components::timestamp(expires_at)) }
                @else if legal_hold { "Never (legal hold)" }
                @else { "Kept while open" }
            },
        },
    ];
    if !duplicate_of.is_empty() {
        meta.push(DetailMeta {
            key: "Duplicate of",
            value: html! {
                // Its original may since have been deleted by retention.
                @if let Some(reference) = view.references.get(duplicate_of) {
                    a .ticket-link href={ (INBOX) "/" (duplicate_of) } { code { (components::breakable_id(reference)) } }
                } @else {
                    "A deleted ticket (" code { (components::breakable_id(duplicate_of)) } ")"
                }
            },
        });
    }
    if !report.source_path.is_empty() {
        meta.push(DetailMeta {
            key: "Page",
            value: html! { a .ticket-link href=(&report.source_path) { (components::breakable_id(&report.source_path)) } },
        });
    }
    if !report.subject_type.is_empty() || !report.subject_id.is_empty() {
        meta.push(DetailMeta {
            key: "About",
            value: html! {
                (report.subject_type) " "
                code { (components::breakable_id(&report.subject_id)) }
            },
        });
    }
    if !report.evidence_url.is_empty() {
        meta.push(DetailMeta {
            key: "Evidence",
            value: html! {
                a .ticket-link href=(&report.evidence_url) target="_blank" rel="noopener noreferrer" {
                    "Open evidence link"
                }
            },
        });
    }
    if !report.reporter_email.is_empty() {
        meta.push(DetailMeta {
            key: "Reporter",
            value: html! { (components::breakable_id(&report.reporter_email)) },
        });
        meta.push(DetailMeta {
            key: "Reply allowed",
            value: html! { @if report.reporter_wants_reply { "Yes" } @else { "No" } },
        });
    }
    meta.push(DetailMeta {
        key: "Ticket ID",
        value: html! { code { (components::breakable_id(id)) } },
    });

    html! {
        div .ticket-detail id=(DETAIL_REGION) {
            (templates::detail_page(sections, meta))
        }
    }
}

/// The Workflow form holding `values`, with `refusal` at the field it is
/// about: the sentence under the field as `role="alert"`, the field marked
/// `aria-invalid`, described by the sentence and focused (`autofocus`, which
/// htmx honours on a swap). Every control shows `values` whether or not the
/// ticket would accept them, so a redrawn form is the one that was sent.
/// `keep` leaves the form already in the page in its place ([`Keep`]).
pub(super) fn workflow_form(
    view: &TicketPage,
    values: &WorkflowValues,
    refusal: Option<&FieldRefusal>,
    keep: bool,
) -> Markup {
    let ticket = &view.detail.ticket;
    let current_status = service::str_field(ticket, "status")
        .parse::<TicketStatus>()
        .ok();
    let closed = current_status.is_some_and(|status| !status.is_open());
    let mut statuses: Vec<(String, String)> = TicketStatus::ALL
        .iter()
        .filter(|next| current_status.is_none_or(|from| from.can_transition_to(**next)))
        .map(|status| (status.to_string(), humanize(status.as_str())))
        .collect();
    let mut priorities: Vec<(String, String)> = Priority::ALL
        .iter()
        .map(|priority| (priority.to_string(), humanize(priority.as_str())))
        .collect();
    for (options, value) in [
        (&mut statuses, &values.status),
        (&mut priorities, &values.priority),
    ] {
        if !options.iter().any(|(option, _)| option == value) {
            options.push((value.clone(), humanize(value)));
        }
    }
    let mut assignees = vec![(String::new(), "Unassigned".to_string())];
    assignees.extend(assignee_options(
        &view.assignable,
        &view.people,
        Some(&values.assignee_id),
    ));
    let status = FieldNote::of(refusal, TicketField::Status, "workflow-status", closed);
    let priority = FieldNote::of(refusal, TicketField::Priority, "workflow-priority", false);
    let assignee = FieldNote::of(refusal, TicketField::Assignee, "workflow-assignee", false);
    let duplicate = FieldNote::of(
        refusal,
        TicketField::DuplicateOf,
        "workflow-duplicate",
        true,
    );
    let reason = FieldNote::of(refusal, TicketField::Reason, "workflow-reason", true);
    html! {
        form id=(WORKFLOW_FORM) hx-preserve[keep] hx-patch={ (INBOX) "/" (ticket.id) }
            hx-target={ "#" (DETAIL_REGION) } hx-swap="outerHTML"
            hx-disabled-elt=(DISABLE_WHILE_SENDING) {
            div .ticket-workflow__grid {
                div .form-group {
                    label .form-label for=(status.id) { "Status" }
                    (field_select(&status, "status", &statuses, &values.status, false))
                    @if closed {
                        p .form-hint id=(status.hint_id()) {
                            "A closed ticket can only be reopened as Triaged."
                        }
                    }
                    (status.error())
                }
                div .form-group {
                    label .form-label for=(priority.id) { "Priority" }
                    (field_select(&priority, "priority", &priorities, &values.priority, false))
                    (priority.error())
                }
                div .form-group {
                    label .form-label for=(assignee.id) { "Assignee" }
                    (field_select(&assignee, "assignee_id", &assignees, &values.assignee_id, false))
                    (assignee.error())
                }
                div .form-group {
                    label .form-label for=(duplicate.id) { "Duplicate of" }
                    input .form-input id=(duplicate.id) name="duplicate_of" maxlength="160"
                        value=(values.duplicate_of) autocomplete="off" spellcheck="false"
                        aria-invalid=[duplicate.invalid()]
                        aria-describedby=[duplicate.described_by()]
                        autofocus[duplicate.error.is_some()];
                    p .form-hint id=(duplicate.hint_id()) {
                        "Needed when the status is Duplicate: the number of the original ticket, "
                        "TKT-\u{2026}"
                    }
                    (duplicate.error())
                }
            }
            div .form-group {
                label .form-label for=(reason.id) { "Reason" }
                textarea .form-textarea id=(reason.id) name="reason" rows="3"
                    maxlength=(REASON_MAX_CHARS)
                    aria-invalid=[reason.invalid()]
                    aria-describedby=[reason.described_by()]
                    autofocus[reason.error.is_some()] { (values.reason) }
                p .form-hint id=(reason.hint_id()) {
                    "Needed when closing the ticket (resolved, rejected, spam or duplicate). "
                    "Recorded on the timeline."
                }
                (reason.error())
            }
            label .form-checkbox {
                input type="checkbox" name="legal_hold" value="true" checked[values.legal_hold];
                "Legal hold: keep this ticket past its retention period"
            }
            div .ticket-form-actions {
                (Action::primary("Save changes", ActionTarget::Submit { form: None }).render())
            }
        }
    }
}

/// What a form field's control is described by: its hint, if it has one, and
/// its refusal, if the form was refused for it.
struct FieldNote<'a> {
    /// The control's id, which the hint's and the error's are made from.
    id: &'static str,
    hint: bool,
    error: Option<&'a str>,
}

impl<'a> FieldNote<'a> {
    /// The control `id` for `field`, with `refusal` if that is what it is about.
    fn of(
        refusal: Option<&'a FieldRefusal>,
        field: TicketField,
        id: &'static str,
        hint: bool,
    ) -> Self {
        Self {
            id,
            hint,
            error: refusal
                .filter(|refusal| refusal.field == field)
                .map(|refusal| refusal.message.as_str()),
        }
    }

    fn hint_id(&self) -> String {
        format!("{}-hint", self.id)
    }

    fn error_id(&self) -> String {
        format!("{}-error", self.id)
    }

    fn invalid(&self) -> Option<&'static str> {
        self.error.map(|_| "true")
    }

    fn described_by(&self) -> Option<String> {
        let ids: Vec<String> = [
            self.hint.then(|| self.hint_id()),
            self.error.map(|_| self.error_id()),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!ids.is_empty()).then(|| ids.join(" "))
    }

    fn error(&self) -> Markup {
        html! {
            @if let Some(message) = self.error {
                p .form-error id=(self.error_id()) role="alert" { (message) }
            }
        }
    }
}

fn field_select(
    field: &FieldNote<'_>,
    name: &str,
    options: &[(String, String)],
    selected: &str,
    required: bool,
) -> Markup {
    html! {
        select .form-select id=(field.id) name=(name) required[required]
            aria-invalid=[field.invalid()]
            aria-describedby=[field.described_by()]
            autofocus[field.error.is_some()] {
            @for (value, label) in options {
                option value=(value) selected[value == selected] { (label) }
            }
        }
    }
}

/// The note form of the ticket `id`, holding `note`, with `refusal` at its
/// field. `keep` leaves the form already in the page in its place ([`Keep`]).
pub(super) fn note_form(
    id: &str,
    note: &str,
    refusal: Option<&FieldRefusal>,
    keep: bool,
) -> Markup {
    let field = FieldNote::of(refusal, TicketField::Note, "ticket-note", true);
    html! {
        form id=(NOTE_FORM) hx-preserve[keep] hx-post={ (INBOX) "/" (id) "/notes" }
            hx-target={ "#" (DETAIL_REGION) } hx-swap="outerHTML"
            hx-disabled-elt=(DISABLE_WHILE_SENDING) {
            div .form-group {
                label .form-label for=(field.id) { "Internal note" }
                textarea .form-textarea id=(field.id) name="note" rows="3"
                    maxlength=(NOTE_MAX_CHARS) required
                    aria-invalid=[field.invalid()]
                    aria-describedby=[field.described_by()]
                    autofocus[field.error.is_some()] { (note) }
                p .form-hint id=(field.hint_id()) { "Seen by administrators only." }
                (field.error())
            }
            div .ticket-form-actions {
                (Action::secondary("Add note", ActionTarget::Submit { form: None }).render())
            }
        }
    }
}

fn activity_section(id: &str, view: &TicketPage, keep_note: bool) -> Markup {
    let detail = &view.detail;
    let body = html! {
            (note_form(id, "", None, keep_note))
            @if detail.events_truncated {
                p .ticket-section__intro { "Only the 200 most recent events are shown." }
            }
            ol .ticket-timeline {
                @for event in &detail.events {
                    @let body = service::str_field(event, "body");
                    @let said = event_sentences(view, event);
                    li .ticket-event {
                        div .ticket-event__head {
                            strong { (said.heading) }
                            span .ticket-event__actor { "by " (event_actor(view, event)) }
                            (components::timestamp(service::str_field(event, "created_at")))
                        }
                        @if !said.also.is_empty() {
                            ul .ticket-event__changes {
                                @for change in &said.also { li { (change) } }
                            }
                        }
                        @if !body.is_empty() {
                            p .ticket-event__body .pre-wrap {
                                // A change's reason, which can be one word;
                                // a note is under its own heading.
                                @if service::str_field(event, "event_type") != "note" {
                                    span .ticket-event__label { "Reason:" } " "
                                }
                                (body)
                            }
                        }
                    }
                }
            }
    };
    Card::titled("Activity", body).render()
}

/// The values a workflow event recorded: each one set, and the ones they
/// replaced — empty for an entry recorded without them.
struct RecordedChange {
    set: serde_json::Map<String, serde_json::Value>,
    previous: serde_json::Map<String, serde_json::Value>,
}

impl RecordedChange {
    fn of(event: &db::Record) -> Self {
        let mut set = event.json_object_field("metadata_json");
        let previous = match set.remove(service::PREVIOUS) {
            Some(serde_json::Value::Object(previous)) => previous,
            _ => serde_json::Map::new(),
        };
        Self { set, previous }
    }
}

/// The text recorded for `field`: `Some("")` for a field recorded as empty
/// (`""` or null), `None` for one not recorded.
fn text_value<'a>(
    values: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Option<&'a str> {
    values.get(field).map(|value| value.as_str().unwrap_or(""))
}

/// What a timeline entry says happened.
struct EventSentences {
    heading: String,
    /// The entry's further changes, when one save made several.
    also: Vec<String>,
}

/// A timeline entry in words: how the ticket was created, a note, or each
/// value a workflow change set, with the one it replaced where the entry
/// recorded it.
fn event_sentences(view: &TicketPage, event: &db::Record) -> EventSentences {
    let event_type = service::str_field(event, "event_type");
    let only = |heading: String| EventSentences {
        heading,
        also: Vec::new(),
    };
    let RecordedChange { set, previous } = RecordedChange::of(event);
    match event_type {
        "note" => return only("Internal note".into()),
        "created" => {
            return only(match text_value(&set, "source").map(str::parse) {
                Some(Ok(TicketSource::PublicForm)) => "Created from the public form".into(),
                Some(Ok(TicketSource::Admin)) => "Created in the admin".into(),
                Some(Ok(TicketSource::Api)) => "Created via API".into(),
                Some(Ok(TicketSource::Ai)) => "Created via AI".into(),
                Some(Err(_)) | None => "Created".into(),
            })
        }
        _ => {}
    }

    let mut sentences = Vec::new();
    if let Some(status) = text_value(&set, "status") {
        let to = humanize(status);
        sentences.push(match text_value(&previous, "status") {
            Some(from) => format!("Moved from {} to {to}", humanize(from)),
            None => format!("Moved to {to}"),
        });
    }
    if let Some(priority) = text_value(&set, "priority") {
        let to = humanize(priority);
        sentences.push(match text_value(&previous, "priority") {
            Some(from) => format!("Priority changed from {} to {to}", humanize(from)),
            None => format!("Priority set to {to}"),
        });
    }
    if let Some(assignee) = text_value(&set, "assignee_id") {
        let name = |id: &str| match view.people.get(id) {
            Some(person) => people::full_name(person),
            None => people::unknown(id),
        };
        let from = text_value(&previous, "assignee_id").filter(|id| !id.is_empty());
        sentences.push(match (from, assignee) {
            (Some(from), "") => format!("Unassigned from {}", name(from)),
            (None, "") => "Unassigned".into(),
            (Some(from), to) => format!("Reassigned from {} to {}", name(from), name(to)),
            (None, to) => format!("Assigned to {}", name(to)),
        });
    }
    if let Some(original) = text_value(&set, "duplicate_of") {
        let from = text_value(&previous, "duplicate_of").filter(|id| !id.is_empty());
        sentences.push(match (from, original) {
            (Some(from), "") => format!("No longer a duplicate of {}", view.reference(from)),
            (None, "") => "No longer a duplicate".into(),
            (Some(from), to) => format!(
                "Duplicate of {} instead of {}",
                view.reference(to),
                view.reference(from)
            ),
            (None, to) => format!("Duplicate of {}", view.reference(to)),
        });
    }
    if let Some(held) = set.get("legal_hold").and_then(serde_json::Value::as_bool) {
        sentences.push(if held {
            "Legal hold placed".into()
        } else {
            "Legal hold lifted".into()
        });
    }
    if sentences.is_empty() {
        return only(humanize(event_type));
    }
    EventSentences {
        heading: sentences.remove(0),
        also: sentences,
    }
}

/// Who made a timeline entry. A public report records no account.
fn event_actor(view: &TicketPage, event: &db::Record) -> String {
    let id = service::str_field(event, "actor_id");
    match view.people.get(id) {
        Some(person) => people::short_name(person).to_string(),
        None if !id.is_empty() => people::unknown(id),
        None => match service::str_field(event, "actor_type").parse() {
            Ok(ActorType::Public) => "the reporter".into(),
            Ok(ActorType::System) => "the system".into(),
            Ok(ActorType::Admin | ActorType::Api | ActorType::Ai) | Err(_) => {
                "an unrecorded account".into()
            }
        },
    }
}

fn analyses_section(detail: &service::TicketDetail) -> Markup {
    let body = html! {
            @if detail.analyses_truncated {
                p .ticket-section__intro { "Only the 100 most recent analyses are shown." }
            }
            @if detail.analyses.is_empty() {
                (components::empty_note(
                    "No analysis is attached. An analysis is advisory: it never changes the ticket.",
                    None,
                ))
            }
            // Each analysis a divided section of the card, not a framed box
            // inside it.
            @for analysis in &detail.analyses {
                @let field = |name: &str| service::str_field(analysis, name).to_string();
                article .ticket-analysis {
                    h3 .ticket-analysis__title { (field("source")) }
                    dl .ticket-analysis__meta {
                        @if !field("model").is_empty() { dt { "Model" } dd { (field("model")) } }
                        @if !field("prompt_version").is_empty() {
                            dt { "Prompt version" } dd { (field("prompt_version")) }
                        }
                        @if !field("suggested_type_id").is_empty() {
                            dt { "Suggested type" } dd { code { (field("suggested_type_id")) } }
                        }
                        @if !field("suggested_priority").is_empty() {
                            dt { "Suggested priority" } dd { (humanize(&field("suggested_priority"))) }
                        }
                        dt { "Confidence" } dd { (scalar_field(analysis, "confidence")) }
                        dt { "Created" } dd { (components::timestamp(&field("created_at"))) }
                        dt { "Analysis ID" } dd { code { (components::breakable_id(&analysis.id)) } }
                    }
                    h4 .ticket-analysis__heading { "Summary" }
                    p .pre-wrap { (field("summary")) }
                    h4 .ticket-analysis__heading { "Suggested actions" }
                    pre .ticket-analysis__actions {
                        (pretty_json_field(analysis, "suggested_actions_json"))
                    }
                }
            }
    };
    Card::titled("Analyses", body).render()
}

// ---------------------------------------------------------------------------
// Ticket types
// ---------------------------------------------------------------------------

/// The types page's columns. Narrow, the public form, default priority,
/// escalation and order move to a line under the type (table.css
/// `.ticket-table--types`, which hides headers and cells by their label: a
/// column renamed here is renamed there).
const TYPE_COLUMNS: [TableCol<'static>; 7] = [
    TableCol::new("Type").primary(),
    TableCol::new("State"),
    TableCol::new("Public form"),
    TableCol::new("Default priority"),
    TableCol::new("Escalation"),
    TableCol::new("Order"),
    TableCol::new("Actions").actions(),
];

/// The empty type list's New type: the header's trigger again, as a
/// secondary.
fn new_type_button() -> Markup {
    let (label, target, icon) = NEW_TYPE;
    Action::secondary(label, target).icon(icon()).render()
}

/// The edit modal of the type `id`.
pub(super) fn edit_type_modal_id(id: &str) -> String {
    format!("edit-type-{id}")
}

/// The type list and each type's edit modal: what the type forms swap.
pub(super) fn types_region(types: &[db::Record]) -> Markup {
    let rows = types
        .iter()
        .map(|kind| {
            let title = service::str_field(kind, "title");
            let escalation = service::str_field(kind, "escalation_kind");
            let public = if service::bool_field(kind, "public_visible") {
                "Offered"
            } else {
                "Internal only"
            };
            let escalation_text = if escalation == EscalationKind::None.as_str() {
                "No review".to_string()
            } else {
                format!("{} review", humanize(escalation))
            };
            TableRow::new(vec![
                html! {
                    span .data-table__title { (title) }
                    code .ticket-setting-key { (service::str_field(kind, "key")) }
                    // The other columns, when the table is too narrow for
                    // them.
                    span .ticket-table__meta {
                        (public) " · " (humanize(service::str_field(kind, "default_priority")))
                        " priority · " (escalation_text) " · Order "
                        (number_field(kind, "sort_order"))
                    }
                },
                if service::bool_field(kind, "active") {
                    components::badge(BadgeVariant::Success, "Active")
                } else {
                    components::badge(BadgeVariant::Secondary, "Inactive")
                },
                html! { (public) },
                priority_badge(service::str_field(kind, "default_priority")),
                html! {
                    @if escalation == EscalationKind::None.as_str() { "None" }
                    @else { (humanize(escalation)) " review" }
                },
                html! { span .ticket-number { (number_field(kind, "sort_order")) } },
                html! {
                    button .btn .btn--quiet .btn--icon type="button"
                        id={ "edit-type-open-" (kind.id) }
                        data-action="modal-open" data-modal-target=(edit_type_modal_id(&kind.id))
                        aria-label={ "Edit " (title) } {
                        (icons::edit())
                    }
                },
            ])
        })
        .collect();
    html! {
        div id=(TYPES_REGION) {
            div .ticket-table .ticket-table--types {
                (DataTable::new(&TYPE_COLUMNS)
                    .rows(rows)
                    .empty_state(
                        "No ticket types yet",
                        "Every ticket is filed under a type. Create one to start taking reports.",
                        Some(new_type_button()),
                    )
                    .render())
            }
            @for kind in types {
                @let modal_id = edit_type_modal_id(&kind.id);
                (Modal::new(&modal_id, service::str_field(kind, "title")).render(html! {
                    form hx-patch={ (TYPES) "/" (kind.id) } hx-target={ "#" (TYPES_REGION) }
                        hx-swap="outerHTML" hx-disabled-elt=(DISABLE_WHILE_SENDING) {
                        (type_fields(&format!("type-{}", kind.id), Some(kind)))
                        (components::modal_footer(html! {
                            (components::modal_cancel())
                            (Action::primary("Save type", ActionTarget::Submit { form: None }).render())
                        }))
                    }
                }))
            }
        }
    }
}

/// The fields of the create form (`kind` is `None`) or of `kind`'s edit form.
/// `prefix` keeps the ids of the forms on one page apart.
fn type_fields(prefix: &str, kind: Option<&db::Record>) -> Markup {
    let value = |name| kind.map_or("", |kind| service::str_field(kind, name));
    let flag = |name, default| kind.map_or(default, |kind| service::bool_field(kind, name));
    let default_priority = kind.map_or(Priority::Normal.as_str(), |kind| {
        service::str_field(kind, "default_priority")
    });
    let escalation = kind.map_or(EscalationKind::None.as_str(), |kind| {
        service::str_field(kind, "escalation_kind")
    });
    let id = |field: &str| format!("{prefix}-{field}");
    html! {
        @match kind {
            None => div .form-group {
                label .form-label .required for=(id("key")) { "Key" }
                input .form-input id=(id("key")) name="key" required autocomplete="off"
                    pattern="[a-z0-9][a-z0-9_\\-]{0,46}[a-z0-9]" maxlength="48"
                    aria-describedby=(id("key-hint"));
                p .form-hint id=(id("key-hint")) {
                    "Lowercase letters, digits, - and _, 2–48 characters. Cannot be changed later."
                }
            },
            Some(kind) => p .ticket-type-key {
                "Key " code { (service::str_field(kind, "key")) } " · cannot be changed"
            },
        }
        div .form-group {
            label .form-label .required for=(id("title")) { "Title" }
            input .form-input id=(id("title")) name="title" minlength="2" maxlength="80" required
                value=(value("title"));
        }
        div .form-group {
            label .form-label for=(id("description")) { "Description" }
            textarea .form-textarea id=(id("description")) name="description" rows="2"
                maxlength="500" aria-describedby=(id("description-hint")) { (value("description")) }
            p .form-hint id=(id("description-hint")) { "What belongs under this type." }
        }
        div .form-group {
            label .form-label for=(id("guidance")) { "Guidance for reporters" }
            textarea .form-textarea id=(id("guidance")) name="guidance" rows="3" maxlength="1000"
                aria-describedby=(id("guidance-hint")) { (value("guidance")) }
            p .form-hint id=(id("guidance-hint")) { "Shown on the public form when this type is chosen." }
        }
        div .ticket-type-grid {
            div .form-group {
                label .form-label for=(id("default_priority")) { "Default priority" }
                select .form-select id=(id("default_priority")) name="default_priority" {
                    @for option in Priority::ALL {
                        option value=(option.as_str()) selected[option.as_str() == default_priority] {
                            (humanize(option.as_str()))
                        }
                    }
                }
            }
            div .form-group {
                label .form-label for=(id("escalation_kind")) { "Escalation" }
                select .form-select id=(id("escalation_kind")) name="escalation_kind"
                    aria-describedby=(id("escalation-hint")) {
                    @for option in EscalationKind::ALL {
                        option value=(option.as_str()) selected[option.as_str() == escalation] {
                            (humanize(option.as_str()))
                        }
                    }
                }
                p .form-hint id=(id("escalation-hint")) {
                    "Escalated tickets are marked for review by a person."
                }
            }
            div .form-group {
                label .form-label for=(id("sort_order")) { "Order" }
                input .form-input id=(id("sort_order")) type="number" name="sort_order"
                    min="-1000000" max="1000000" step="1"
                    value=(kind.map_or(0, |kind| number_field(kind, "sort_order")))
                    aria-describedby=(id("sort_order-hint"));
                p .form-hint id=(id("sort_order-hint")) { "Lower numbers are listed first." }
            }
        }
        fieldset .fieldset-reset .ticket-type-options {
            legend .form-label { "Options" }
            label .form-checkbox {
                input type="checkbox" name="active" value="true" checked[flag("active", true)];
                "Active: accepts new tickets"
            }
            label .form-checkbox {
                input type="checkbox" name="public_visible" value="true"
                    checked[flag("public_visible", false)];
                "Offered on the public report form"
            }
            label .form-checkbox {
                input type="checkbox" name="requires_contact" value="true"
                    checked[flag("requires_contact", false)];
                "Reporter must give an email address"
            }
            label .form-checkbox {
                input type="checkbox" name="requests_evidence" value="true"
                    checked[flag("requests_evidence", false)];
                "Ask the reporter for an evidence link"
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

const SETTING_COLUMNS: [TableCol<'static>; 3] = [
    TableCol::new("Setting").primary(),
    TableCol::new("Current value"),
    TableCol::new("What it does"),
];

/// A setting's current value as the settings table shows it: a sensitive
/// one (as the admin block judged it) says only whether it is set, an unset
/// one says what applies instead.
fn setting_value(var: &ConfigVar, value: Option<&MaskedValue>) -> Markup {
    match value {
        Some(value) if value.sensitive && value.set => {
            components::badge(BadgeVariant::Success, "Set")
        }
        Some(value) if value.sensitive => components::badge(BadgeVariant::Secondary, "Not set"),
        Some(MaskedValue {
            value: Some(stored),
            ..
        }) => html! { code { (components::breakable_id(stored)) } },
        _ if var.default.is_empty() => html! { span .text-muted { "Not set" } },
        _ => html! {
            span .text-muted { "Default: " } code { (components::breakable_id(&var.default)) }
        },
    }
}

// ---------------------------------------------------------------------------
// Shared
// ---------------------------------------------------------------------------

/// A ticket status as a badge: new work stands out, open work is neutral,
/// resolved is green, and every other closed state is quiet.
fn status_badge(status: &str) -> Markup {
    let variant = match status.parse::<TicketStatus>() {
        Ok(TicketStatus::New) => BadgeVariant::Warning,
        Ok(TicketStatus::Triaged | TicketStatus::Investigating) => BadgeVariant::Info,
        Ok(TicketStatus::Resolved) => BadgeVariant::Success,
        Ok(TicketStatus::Rejected | TicketStatus::Spam | TicketStatus::Duplicate) | Err(_) => {
            BadgeVariant::Secondary
        }
    };
    components::badge(variant, &humanize(status))
}

/// A priority as a badge: only urgent and high carry a colour.
fn priority_badge(priority: &str) -> Markup {
    let variant = match priority.parse::<Priority>() {
        Ok(Priority::Urgent) => BadgeVariant::Danger,
        Ok(Priority::High) => BadgeVariant::Warning,
        Ok(Priority::Normal | Priority::Low) | Err(_) => BadgeVariant::Secondary,
    };
    components::badge(variant, &humanize(priority))
}

/// Where a ticket came from, as a reader names it. A value outside the set
/// is shown as stored.
fn source_label(source: &str) -> &str {
    match source.parse::<TicketSource>() {
        Ok(TicketSource::PublicForm) => "Public form",
        Ok(TicketSource::Admin) => "Admin",
        Ok(TicketSource::Api) => "API",
        Ok(TicketSource::Ai) => "AI",
        Err(_) => source,
    }
}

/// The block's admin sections — one link each above every tickets admin
/// page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Inbox,
    Types,
    Settings,
    Endpoints,
}

fn sections(active: Section) -> Markup {
    let tab = |section: Section, href: &'static str, label: &'static str| components::Tab {
        active: section == active,
        href,
        label,
    };
    components::subnav(
        "Tickets sections",
        vec![
            tab(Section::Inbox, INBOX, "Inbox"),
            tab(Section::Types, TYPES, "Types"),
            tab(Section::Settings, "/b/tickets/admin/settings", "Settings"),
            tab(
                Section::Endpoints,
                "/b/tickets/admin/endpoints",
                "Endpoints",
            ),
        ],
    )
}

/// The trail of a tickets sub-page: `Tickets › {title}`, the inbox linked
/// and the sub-page its title (the rule Storage's sub-pages follow too).
fn tickets_trail(title: &str) -> Vec<Crumb<'_>> {
    vec![
        Crumb {
            label: "Tickets",
            href: Some(INBOX),
        },
        Crumb {
            label: title,
            href: None,
        },
    ]
}

/// A tickets page whose read failed: drawn in the shell under its section's
/// links, with a link back to the inbox.
async fn error_page(
    ctx: &dyn Context,
    msg: &Message,
    section: Section,
    error: WaferError,
    context: &str,
) -> OutputStream {
    ui::shell_error_page(
        ctx,
        msg,
        ui::Shell::admin("Tickets", "Tickets"),
        Some(sections(section)),
        ui::BackLink {
            label: "Back to the inbox",
            href: INBOX,
        },
        error,
        context,
    )
    .await
}

async fn shell(
    ctx: &dyn Context,
    msg: &Message,
    chrome: ui::Shell<'_>,
    section: Section,
    content: Markup,
) -> OutputStream {
    ui::shell_page(
        ctx,
        msg,
        chrome,
        ui::PageBody::from(content).with_subnav(sections(section)),
    )
    .await
}

fn option(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

fn inbox_pagination_base(msg: &Message) -> String {
    let query = FILTER_KEYS
        .into_iter()
        .chain(["page_size"])
        .filter_map(|key| {
            let value = msg.query(key);
            (!value.is_empty()).then(|| format!("{key}={}", crate::util::urlencode(value)))
        })
        .collect::<Vec<_>>()
        .join("&");
    if query.is_empty() {
        INBOX.into()
    } else {
        format!("{INBOX}?{query}")
    }
}

fn number_field(record: &db::Record, name: &str) -> i64 {
    record
        .data
        .get(name)
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            record
                .data
                .get(name)
                .and_then(serde_json::Value::as_str)
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(0)
}

fn scalar_field(record: &db::Record, name: &str) -> String {
    record.data.get(name).map_or_else(String::new, |value| {
        value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string())
    })
}

fn pretty_json_field(record: &db::Record, name: &str) -> String {
    let Some(value) = record.data.get(name) else {
        return String::new();
    };
    let parsed = match value {
        serde_json::Value::String(value) => {
            serde_json::from_str(value).unwrap_or_else(|_| serde_json::json!(value))
        }
        value => value.clone(),
    };
    serde_json::to_string_pretty(&parsed).unwrap_or_default()
}
#[cfg(test)]
mod denial_tests {
    use super::*;
    use crate::{
        endpoint_match,
        test_support::{admin_msg, output_http_status, TestContext},
    };

    /// The SSR detail page reads through the same service as the JSON
    /// handler, and mapped everything but `NotFound` onto `err_internal`.
    #[tokio::test]
    async fn a_denied_ticket_detail_page_is_403_not_500() {
        let ctx = TestContext::with_tickets()
            .await
            .running_as("test/ungranted");
        let mut msg = admin_msg("retrieve", "/b/tickets/admin/tickets/any-id");
        endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES);
        assert_eq!(output_http_status(detail(&ctx, &msg).await).await, 403);
    }

    /// The inbox and the ticket-types page each render from one list read. A
    /// refused read is the styled 403 page, with none of the denial's own
    /// text, through the block's own dispatch.
    #[tokio::test]
    async fn refused_list_pages_are_the_403_page() {
        use wafer_block::ServiceOp;
        use wafer_run::{Block, ErrorCode, InputStream, WaferError};

        use crate::{blocks::tickets::TicketsBlock, test_support::FailingDbOpContext};

        let ctx = TestContext::with_tickets().await;
        let mut misses = Vec::new();
        for (table, path) in [
            (repo::TICKETS, "/b/tickets/admin/tickets"),
            (repo::TYPES, "/b/tickets/admin/types"),
        ] {
            let failing = FailingDbOpContext::failing_with(
                ctx.clone(),
                ServiceOp::DATABASE_OPS
                    .iter()
                    .map(|op| (*op, table))
                    .collect(),
                WaferError::new(
                    ErrorCode::PermissionDenied,
                    "WRAP: impresspress/tickets holds no grant on this table",
                ),
            );
            let mut msg = admin_msg("retrieve", path);
            msg.set_meta("http.header.accept", "text/html");
            let out = TicketsBlock::new()
                .handle(&failing, msg, InputStream::empty())
                .await;
            let parts = wafer_block::http_codec::collect_http_response(out).await;
            let html = String::from_utf8_lossy(&parts.body);
            if parts.status != 403
                || !html.contains("status-page--in-shell")
                || html.contains("holds no grant")
            {
                misses.push(format!("{path}: {} {html}", parts.status));
            }
        }
        assert!(
            misses.is_empty(),
            "expected the 403 page at every site:\n{}",
            misses.join("\n")
        );
    }
}

#[cfg(test)]
mod pagination_base_tests {
    use super::*;
    use crate::test_support::admin_msg;

    /// Filter values are query-encoded into the pagination base: an `&` in a
    /// value is `%26`, so it cannot split into a parameter of its own, and
    /// the parameters themselves join with a bare `&`.
    #[test]
    fn filter_values_are_encoded_into_the_pagination_base() {
        let mut msg = admin_msg("retrieve", "/b/tickets/admin/tickets");
        msg.set_meta("req.query.status", "new");
        msg.set_meta("req.query.assignee_id", "admin&one");
        msg.set_meta("req.query.page_size", "1");
        assert_eq!(
            inbox_pagination_base(&msg),
            "/b/tickets/admin/tickets?status=new&assignee_id=admin%26one&page_size=1"
        );
    }

    #[test]
    fn no_filters_is_the_bare_inbox_path() {
        let msg = admin_msg("retrieve", "/b/tickets/admin/tickets");
        assert_eq!(inbox_pagination_base(&msg), "/b/tickets/admin/tickets");
    }
}

/// What the admin pages render, through the block's own dispatch.
#[cfg(test)]
pub(super) mod render_tests {
    use wafer_run::{Block, InputStream};

    use super::*;
    use crate::{
        blocks::tickets::{
            models::{ActorType, CreateTicketInput, TicketTypeInput},
            TicketsBlock,
        },
        test_support::{admin_msg, output_html, TestContext},
    };

    /// A deployment with one active, public ticket type and one ticket of
    /// it: `(ctx, type id, ticket id)`.
    pub(in crate::blocks::tickets) async fn seeded() -> (TestContext, String, String) {
        let ctx = TestContext::with_tickets().await;
        let kind = service::create_type(
            &ctx,
            TicketTypeInput {
                key: "incorrect-info".into(),
                title: "Incorrect information".into(),
                description: "Report information that is inaccurate.".into(),
                guidance: String::new(),
                default_priority: "normal".into(),
                escalation_kind: "privacy".into(),
                public_visible: true,
                requires_contact: false,
                requests_evidence: true,
                active: true,
                sort_order: 10,
            },
        )
        .await
        .expect("create ticket type");
        let ticket = service::create_ticket(
            &ctx,
            CreateTicketInput {
                type_id: kind.id.clone(),
                subject: "Opening hours are incorrect".into(),
                description: "The listing says Monday opening is 8am, but it is 9am.".into(),
                source_path: "/activities/example".into(),
                subject_type: String::new(),
                subject_id: String::new(),
                evidence_url: "https://example.test/hours".into(),
                reporter_email: String::new(),
                reporter_wants_reply: false,
                priority: Some("urgent".into()),
            },
            TicketSource::Admin,
            ActorType::Admin,
            "admin_1",
            None,
        )
        .await
        .expect("create ticket");
        (ctx, kind.id, ticket.id)
    }

    pub(in crate::blocks::tickets) async fn page(
        ctx: &TestContext,
        path_and_query: &str,
    ) -> String {
        let (path, query) = path_and_query
            .split_once('?')
            .unwrap_or((path_and_query, ""));
        let mut msg = admin_msg("retrieve", path);
        msg.set_meta("http.header.accept", "text/html");
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            msg.set_meta(format!("req.query.{key}"), value.into_owned());
        }
        output_html(
            TicketsBlock::new()
                .handle(ctx, msg, InputStream::empty())
                .await,
        )
        .await
    }

    /// Every `<select>` and text field of the inbox filters has a `<label
    /// for>` naming it, and the status options are the statuses the list
    /// endpoint accepts.
    #[tokio::test]
    async fn every_inbox_filter_is_labelled_and_offers_real_values() {
        let (ctx, _, _) = seeded().await;
        let html = page(&ctx, INBOX).await;
        for (id, label) in [
            ("ticket-filter-status", "Status"),
            ("ticket-filter-priority", "Priority"),
            ("ticket-filter-type_id", "Type"),
            ("ticket-filter-source", "Source"),
            ("ticket-filter-assignee_id", "Assignee"),
        ] {
            assert!(
                html.contains(&format!(
                    r#"<label class="form-label" for="{id}">{label}</label>"#
                )),
                "no label for {id}: {html}"
            );
            assert!(html.contains(&format!(r#"id="{id}""#)), "no control {id}");
        }
        for status in TicketStatus::ALL {
            assert!(
                html.contains(&format!(r#"<option value="{}">"#, status.as_str())),
                "status {status} missing from the filter"
            );
        }
        assert!(!html.contains(r#"value="open""#), "`open` is not a status");
    }

    /// The inbox is a linked DataTable with coloured badges, the New ticket
    /// form is a modal opened from the topbar, and the page carries no inline
    /// stylesheet, no `<details>` form and no script of its own.
    #[tokio::test]
    async fn the_inbox_is_a_linked_table_with_a_new_ticket_modal() {
        let (ctx, _, ticket) = seeded().await;
        let html = page(&ctx, INBOX).await;
        assert!(html.contains("data-table__row--linked"), "{html}");
        assert!(
            html.contains(&format!(r#"href="{INBOX}/{ticket}""#)),
            "{html}"
        );
        assert!(
            html.contains(r#"<span class="badge badge-warning">New</span>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<span class="badge badge-danger">Urgent</span>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"data-modal-target="create-ticket""#),
            "New ticket opens the modal: {html}"
        );
        assert!(
            html.contains(r#"<dialog class="modal" id="create-ticket""#),
            "{html}"
        );
        assert!(html.contains(&format!(r#"hx-post="{INBOX}""#)), "{html}");
        for absent in [
            "<style",
            "Create internal ticket</summary>",
            "data-json-form",
            "alert(",
            "location.reload",
        ] {
            assert!(!html.contains(absent), "{absent} on the inbox: {html}");
        }
    }

    /// A filter nothing matches renders the shared empty state with a way
    /// back, not a table row of text.
    #[tokio::test]
    async fn a_filter_nothing_matches_offers_to_clear_it() {
        let (ctx, _, _) = seeded().await;
        let html = page(&ctx, &format!("{INBOX}?status=spam")).await;
        assert!(html.contains("No tickets match these filters"), "{html}");
        assert!(html.contains(r#"class="empty""#), "{html}");
        assert!(html.contains(">Clear filters</a>"), "{html}");
        assert!(!html.contains("<table"), "no table over nothing: {html}");
    }

    /// The Assignee filter and the workflow's Assignee offer the same people,
    /// by name and address, and both can say "no one"; a filter on someone
    /// not offered still shows whom it is on.
    #[tokio::test]
    async fn the_assignee_is_picked_from_the_administrators() {
        use crate::{blocks::auth::repo::users::InitialRole, test_support::seed_user};

        let (ctx, _, ticket) = seeded().await;
        let ana = seed_user("ana@example.com")
            .display_name("Ana Lopez")
            .role(InitialRole::Admin)
            .insert(&ctx.fixture())
            .await
            .id;
        seed_user("user@example.com").insert(&ctx.fixture()).await;
        let offered = |html: &str, id: &str| {
            let start = html.find(&format!(r#"id="{id}""#)).expect("the picker");
            let select = &html[start..start + html[start..].find("</select>").expect("closed")];
            select[select.find("<option").expect("options")..].to_string()
        };
        let person = format!(r#"<option value="{ana}">Ana Lopez (ana@example.com)</option>"#);

        let html = page(&ctx, &format!("{INBOX}/{ticket}")).await;
        assert_eq!(
            offered(&html, "workflow-assignee"),
            format!(r#"<option value="" selected>Unassigned</option>{person}"#)
        );
        let html = page(&ctx, INBOX).await;
        assert_eq!(
            offered(&html, "ticket-filter-assignee_id"),
            format!(
                r#"<option value="">Anyone or no one</option><option value="unassigned">Unassigned</option>{person}<option value="not-administrator">Not an active administrator</option>"#
            )
        );

        let row = format!(r#"href="{INBOX}/{ticket}""#);
        let html = page(&ctx, &format!("{INBOX}?assignee_id=unassigned")).await;
        assert!(html.contains(&row), "{html}");
        assert!(
            html.contains(r#"<option value="unassigned" selected>Unassigned</option>"#),
            "{html}"
        );
        let html = page(&ctx, &format!("{INBOX}?assignee_id={ana}")).await;
        assert!(html.contains("No tickets match these filters"), "{html}");
        let html = page(&ctx, &format!("{INBOX}?assignee_id=nobody")).await;
        assert!(
            html.contains(r#"<option value="nobody" selected>Unknown (nobody)</option>"#),
            "{html}"
        );
    }

    /// Tickets left with someone who cannot work them — an administrator who
    /// was disabled, an id from before assignees were accounts — are listed
    /// together by one option, and one by one under the names the ticket
    /// page gives them. The JSON list takes the same value.
    #[tokio::test]
    async fn the_inbox_lists_tickets_that_need_reassigning() {
        use crate::{
            blocks::auth::repo::users::{self, InitialRole},
            test_support::seed_user,
        };

        let (ctx, _, unassigned) = seeded().await;
        let admin = |email: &'static str, name: &'static str| {
            let fixture = ctx.fixture();
            async move {
                seed_user(email)
                    .display_name(name)
                    .role(InitialRole::Admin)
                    .insert(&fixture)
                    .await
                    .id
            }
        };
        let ana = admin("ana@example.com", "Ana Lopez").await;
        let lee = admin("lee@example.com", "Lee Left").await;
        let base = repo::get_ticket(&ctx, &unassigned)
            .await
            .expect("ticket")
            .data
            .into_iter()
            .collect::<HashMap<_, _>>();
        let held_by = |assignee: &str| {
            let (ctx, mut data) = (&ctx, base.clone());
            let id = uuid::Uuid::now_v7().to_string();
            data.insert("reference".into(), serde_json::json!(format!("TKT-{id}")));
            data.insert("id".into(), serde_json::json!(id));
            data.insert("assignee_id".into(), serde_json::json!(assignee));
            async move { repo::create_ticket(ctx, data).await.expect("create").id }
        };
        let anas = held_by(&ana).await;

        let listed = |html: &str| {
            [&unassigned, &anas]
                .iter()
                .filter(|id| html.contains(&format!(r#"href="{INBOX}/{id}""#)))
                .count()
        };
        let path = format!("{INBOX}?assignee_id=not-administrator");
        let html = page(&ctx, &path).await;
        assert!(
            html.contains("No tickets are assigned to someone who is no longer an administrator"),
            "{html}"
        );
        assert_eq!(listed(&html), 0, "{html}");
        let html = page(&ctx, &format!("{path}&status=spam")).await;
        assert!(html.contains("No tickets match these filters"), "{html}");

        let lees = held_by(&lee).await;
        let legacy = held_by("admin-1").await;
        users::set_disabled(&ctx.fixture(), &lee, true)
            .await
            .expect("disable");
        let html = page(&ctx, &path).await;
        assert_eq!(listed(&html), 0, "{html}");
        for id in [&lees, &legacy] {
            assert!(html.contains(&format!(r#"href="{INBOX}/{id}""#)), "{html}");
        }
        let one_by_one = [
            (
                lee.as_str(),
                "Lee Left (lee@example.com) \u{2013} not an active administrator",
                &lees,
            ),
            ("admin-1", "Unknown (admin-1)", &legacy),
        ];
        let options = one_by_one
            .map(|(id, name, _)| format!(r#"<option value="{id}">{name}</option>"#))
            .concat();
        assert!(
            html.contains(&format!(
                r#"<option value="not-administrator" selected>Not an active administrator</option>{options}</select>"#
            )),
            "{html}"
        );
        for (id, name, ticket) in one_by_one {
            let html = page(&ctx, &format!("{INBOX}?assignee_id={id}")).await;
            assert!(
                html.contains(&format!(r#"<option value="{id}" selected>{name}</option>"#)),
                "{html}"
            );
            assert_eq!(html.matches("data-table__row--linked").count(), 1, "{html}");
            assert!(html.contains(&format!(r#"href="{INBOX}/{ticket}""#)));
            let html = page(&ctx, &format!("{INBOX}/{ticket}")).await;
            assert!(
                html.contains(&format!(r#"<option value="{id}" selected>{name}</option>"#)),
                "the ticket page names them otherwise: {html}"
            );
        }

        let html = page(&ctx, &format!("{path}&page_size=1")).await;
        assert!(
            html.contains("assignee_id=not-administrator&amp;page_size=1&amp;page=2"),
            "{html}"
        );

        let mut msg = admin_msg("retrieve", "/b/tickets/api/admin/tickets");
        msg.set_meta("req.query.assignee_id", "not-administrator");
        assert!(endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES).is_some());
        let body = crate::test_support::output_json(
            crate::blocks::tickets::TicketsBlock::new()
                .handle(&ctx, msg, wafer_run::InputStream::empty())
                .await,
        )
        .await;
        assert_eq!(body["total_count"], 2, "{body}");
    }

    /// The Type filter offers the first hundred types; a list filtered by a
    /// later one says which it is.
    #[tokio::test]
    async fn a_type_past_the_offered_ones_is_shown_by_its_title() {
        let (ctx, kind, _) = seeded().await;
        let first = repo::get_type(&ctx, &kind).await.expect("type").data;
        let mut last = String::new();
        for n in 0..=100 {
            let mut data: HashMap<_, _> = first.clone().into_iter().collect();
            last = uuid::Uuid::now_v7().to_string();
            data.insert("id".into(), serde_json::json!(last));
            data.insert("key".into(), serde_json::json!(format!("kind-{n}")));
            data.insert("title".into(), serde_json::json!(format!("Kind {n}")));
            data.insert("sort_order".into(), serde_json::json!(1_000 + n));
            db::create(&ctx, repo::TYPES, data).await.expect("create");
        }
        let html = page(&ctx, INBOX).await;
        assert!(!html.contains("Kind 100"), "{html}");
        let html = page(&ctx, &format!("{INBOX}?type_id={last}")).await;
        assert!(
            html.contains(&format!(
                r#"<option value="{last}" selected>Kind 100</option>"#
            )),
            "{html}"
        );
    }

    /// Each filter still shows the value the list is filtered by when it is
    /// none it offers, and keeps it when the form is applied again.
    #[tokio::test]
    async fn a_filter_shows_a_value_it_does_not_offer() {
        let (ctx, _, _) = seeded().await;
        for key in FILTER_KEYS {
            for value in ["elsewhere", " new"] {
                let query = crate::util::urlencode(value);
                let html = page(&ctx, &format!("{INBOX}?{key}={query}")).await;
                let start = html
                    .find(&format!(r#"id="ticket-filter-{key}""#))
                    .expect("the filter");
                let select = &html[start..start + html[start..].find("</select>").expect("closed")];
                assert_eq!(select.matches(" selected>").count(), 1, "{key}: {select}");
                assert!(
                    select.contains(&format!(
                        r#"<option value="{value}" selected>Unknown ({value})</option>"#
                    )),
                    "{key}: {select}"
                );
                assert!(html.contains("No tickets match these filters"), "{key}");
            }
        }
    }

    /// The ticket page: its number and subject as the title under Tickets,
    /// its state in the rail, the workflow and note forms with every field
    /// labelled, and the escalation callout.
    #[tokio::test]
    async fn the_ticket_page_is_a_detail_page_with_labelled_forms() {
        let (ctx, _, ticket) = seeded().await;
        let stored = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
        let reference = service::str_field(&stored, "reference");
        let html = page(&ctx, &format!("{INBOX}/{ticket}")).await;
        assert!(
            html.contains(&format!(r#"href="{INBOX}">Tickets</a>"#)),
            "crumb: {html}"
        );
        assert!(
            html.contains(&format!(
                r#"<h1 class="topbar__title">{reference}: Opening hours are incorrect</h1>"#
            )),
            "{html}"
        );
        assert_eq!(
            html.matches("Opening hours are incorrect").count(),
            2,
            "the window title and the heading say it, nothing repeats it: {html}"
        );
        assert!(
            html.contains(concat!(
                r#"<dt>Status</dt><dd><span class="ticket-badges">"#,
                r#"<span class="badge badge-warning">New</span></span></dd>"#,
                r#"<dt>Priority</dt><dd><span class="badge badge-danger">Urgent</span></dd>"#
            )),
            "{html}"
        );
        assert!(html.contains(r#"id="ticket-detail""#), "{html}");
        assert!(html.contains("detail-meta"), "{html}");
        assert!(html.contains("Privacy review required"), "{html}");
        for id in [
            "workflow-status",
            "workflow-priority",
            "workflow-assignee",
            "workflow-duplicate",
            "workflow-reason",
            "ticket-note",
        ] {
            assert!(
                html.contains(&format!(r#"for="{id}""#)),
                "no label for {id}: {html}"
            );
        }
        assert!(
            html.contains(&format!(r#"hx-patch="{INBOX}/{ticket}""#)),
            "{html}"
        );
        assert!(
            html.contains(&format!(r#"hx-post="{INBOX}/{ticket}/notes""#)),
            "{html}"
        );
        for absent in [
            "<style",
            "data-json-form",
            "data-ticket-workflow",
            "location.reload",
        ] {
            assert!(
                !html.contains(absent),
                "{absent} on the ticket page: {html}"
            );
        }
    }

    /// A closed ticket offers only the statuses it can move to: itself and
    /// Triaged.
    #[tokio::test]
    async fn a_closed_ticket_offers_only_reachable_statuses() {
        let (ctx, _, ticket) = seeded().await;
        service::update_workflow(
            &ctx,
            &ticket,
            crate::blocks::tickets::models::WorkflowUpdate {
                status: Some("resolved".into()),
                priority: None,
                assignee_id: None,
                duplicate_of: None,
                legal_hold: None,
                reason: "Fixed".into(),
            },
            ActorType::Admin,
            "admin_1",
        )
        .await
        .expect("resolve");
        let html = page(&ctx, &format!("{INBOX}/{ticket}")).await;
        let start = html.find(r#"id="workflow-status""#).expect("status select");
        let select = &html[start..start + html[start..].find("</select>").unwrap()];
        let offered: Vec<&str> = TicketStatus::ALL
            .iter()
            .map(|s| s.as_str())
            .filter(|s| select.contains(&format!(r#"value="{s}""#)))
            .collect();
        assert_eq!(offered, ["triaged", "resolved"], "{select}");
        assert!(select.contains(r#"value="resolved" selected"#), "{select}");
    }

    /// The types page is a table with one edit modal per type, opened by a
    /// labelled icon button; with no types it is the empty state.
    #[tokio::test]
    async fn the_types_page_is_a_table_with_edit_modals() {
        let (ctx, kind, _) = seeded().await;
        let html = page(&ctx, TYPES).await;
        assert!(html.contains("data-table"), "{html}");
        assert!(
            html.contains(r#"aria-label="Edit Incorrect information""#),
            "{html}"
        );
        assert!(
            html.contains(&format!(r#"<dialog class="modal" id="edit-type-{kind}""#)),
            "{html}"
        );
        assert!(
            html.contains(&format!(r#"hx-patch="{TYPES}/{kind}""#)),
            "{html}"
        );
        assert!(
            html.contains(r#"<dialog class="modal" id="create-type""#),
            "{html}"
        );
        assert!(!html.contains("<details"), "{html}");

        let empty = page(&TestContext::with_tickets().await, TYPES).await;
        assert!(empty.contains("No ticket types yet"), "{empty}");
    }

    /// Values come masked from the admin block: a secret, a `…_KEY`, and a
    /// plain-named setting an administrator flagged sensitive each say only
    /// whether they are set; a plain value is shown; an unset value says
    /// which default applies; every key can wrap.
    #[tokio::test]
    async fn settings_show_only_what_the_admin_block_unmasks() {
        use super::super::config;

        let ctx = TestContext::with_tickets().await;
        ctx.store_variable(config::TURNSTILE_SECRET_KEY, "do-not-show-me", false)
            .await;
        ctx.store_variable(config::TURNSTILE_SITE_KEY, "site-key-value", false)
            .await;
        ctx.store_variable(config::SUPPORT_EMAIL, "flagged@example.test", true)
            .await;
        ctx.store_variable(config::BACK_URL, "/help", false).await;
        let html = page(&ctx, "/b/tickets/admin/settings").await;
        for hidden in ["do-not-show-me", "site-key-value", "flagged@example.test"] {
            assert!(!html.contains(hidden), "{hidden} shown: {html}");
        }
        assert_eq!(
            html.matches(r#"<span class="badge badge-success">Set</span>"#)
                .count(),
            3,
            "{html}"
        );
        assert!(
            html.contains(r#"<span class="badge badge-secondary">Not set</span>"#),
            "the identity secret is unset: {html}"
        );
        assert!(html.contains("<code>/help</code>"), "{html}");
        assert!(html.contains("Default: </span><code>3600</code>"), "{html}");
        assert!(html.contains("IMPRESSPRESS__<wbr>TICKETS__<wbr>"), "{html}");
        assert!(html.contains("Public reporting is off"), "{html}");
    }

    /// With filters applied, the phone's Filters disclosure says how many.
    #[tokio::test]
    async fn the_filter_disclosure_counts_the_active_filters() {
        let (ctx, _, _) = seeded().await;
        let html = page(&ctx, &format!("{INBOX}?status=new&priority=urgent")).await;
        assert!(html.contains("Filters (2)</summary>"), "{html}");
        let html = page(&ctx, INBOX).await;
        assert!(html.contains(">Filters</summary>"), "{html}");
    }

    /// Types, Settings and Endpoints are titled by their own names under the
    /// trail `Tickets ›`, which links back to the inbox; the inbox is the
    /// trail's root. The window titles keep the block's name.
    #[tokio::test]
    async fn the_sub_pages_are_titled_under_the_tickets_trail() {
        let (ctx, _, _) = seeded().await;
        for (path, title, h1) in [
            (TYPES, "Ticket types", "Types"),
            ("/b/tickets/admin/settings", "Ticket settings", "Settings"),
            (
                "/b/tickets/admin/endpoints",
                "Ticket endpoints",
                "Endpoints",
            ),
        ] {
            let html = page(&ctx, path).await;
            assert!(
                html.contains(&format!("<title>{title}")),
                "{path}: the window title stays {title:?}: {html}"
            );
            assert!(
                html.contains(&format!(
                    concat!(
                        r#"<nav class="topbar__crumbs" aria-label="Breadcrumb"><ol>"#,
                        r#"<li><a href="{inbox}">Tickets</a></li></ol></nav>"#,
                        r#"<h1 class="topbar__title">{h1}</h1>"#
                    ),
                    inbox = INBOX,
                    h1 = h1
                )),
                "{path}: expected the trail Tickets › {h1}: {html}"
            );
        }
        // The inbox is the trail's root, titled "Tickets" with no trail.
        let inbox = page(&ctx, INBOX).await;
        assert!(inbox.contains(r#"<h1 class="topbar__title">Tickets</h1>"#));
        assert!(!inbox.contains("topbar__crumbs"), "{inbox}");
    }

    /// Card titles in document order.
    fn card_titles(html: &str) -> Vec<String> {
        html.split(r#"<h2 class="card__title">"#)
            .skip(1)
            .map(|rest| rest[..rest.find("</h2>").expect("closed")].to_string())
            .collect()
    }

    /// Every heading level follows from the one above it.
    fn assert_no_heading_jump(path: &str, html: &str) {
        let outline = crate::test_support::dom::heading_outline(html);
        assert!(
            outline.windows(2).all(|pair| pair[1].0 <= pair[0].0 + 1),
            "{path}: a heading skips a level: {outline:?}"
        );
    }

    /// The ticket page: each section a card beside the meta rail, the
    /// escalation notice above them, an analysis-free ticket saying so in a
    /// line, and the workflow's Save changes the one primary (Add note is a
    /// secondary).
    #[tokio::test]
    async fn the_ticket_page_is_cards_beside_the_rail_under_one_primary() {
        use crate::test_support::dom;

        let (ctx, _, ticket) = seeded().await;
        let path = format!("{INBOX}/{ticket}");
        let html = page(&ctx, &path).await;
        assert_eq!(
            card_titles(&html),
            ["Original report", "Workflow", "Activity", "Analyses"],
            "{html}"
        );
        assert_eq!(
            dom::visible_primaries(&html).0,
            [r#"button.btn.btn--primary "Save changes""#],
            "{html}"
        );
        assert!(
            html.contains(r#"<button class="btn btn--secondary" type="submit">Add note</button>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<p class="empty-note">No analysis is attached."#),
            "{html}"
        );
        assert_eq!(
            dom::card_level_inside_card(&html),
            Vec::<String>::new(),
            "{html}"
        );
        assert!(!html.contains("ticket-section\""), "{html}");
        assert_no_heading_jump(&path, &html);
    }

    /// The list pages hold the header's one primary, whose empty-state copy
    /// is a secondary; Settings and Endpoints hold none, their tables in
    /// flush cards. No page draws a card-level surface inside a card.
    #[tokio::test]
    async fn the_list_pages_have_one_primary_and_one_level_of_cards() {
        use crate::test_support::dom;

        let empty = TestContext::with_tickets().await;
        for (path, primary, copy) in [
            (INBOX, "New ticket", CREATE_TICKET_MODAL),
            (TYPES, "New type", CREATE_TYPE_MODAL),
        ] {
            let html = page(&empty, path).await;
            assert_eq!(
                dom::visible_primaries(&html).0,
                [format!(r#"button.btn.btn--primary "{primary}""#)],
                "{path}: {html}"
            );
            assert!(
                html.contains(&format!(
                    r#"<button class="btn btn--secondary" type="button" data-action="modal-open" data-modal-target="{copy}">"#
                )),
                "{path}: the empty state offers the header's trigger as a secondary: {html}"
            );
            assert_no_heading_jump(path, &html);
        }
        let (ctx, _, _) = seeded().await;
        for (path, cards) in [
            ("/b/tickets/admin/settings", vec!["Configuration"]),
            (
                "/b/tickets/admin/endpoints",
                vec!["JSON API", "Pages and form actions"],
            ),
        ] {
            let html = page(&ctx, path).await;
            assert_eq!(
                dom::visible_primaries(&html).0,
                Vec::<String>::new(),
                "{path}"
            );
            assert_eq!(card_titles(&html), cards, "{path}: {html}");
            assert_eq!(
                html.matches(r#"<section class="card card--flush">"#)
                    .count(),
                cards.len(),
                "{path}: {html}"
            );
            assert_eq!(
                dom::card_level_inside_card(&html),
                Vec::<String>::new(),
                "{path}"
            );
            assert_no_heading_jump(path, &html);
        }
    }

    /// The endpoint reference is generated from the route table: every row
    /// appears once, in one of the two tables.
    #[tokio::test]
    async fn the_endpoints_page_lists_every_declared_route() {
        let ctx = TestContext::with_tickets().await;
        let html = page(&ctx, "/b/tickets/admin/endpoints").await;
        let rows = html.matches("data-table__row").count();
        assert_eq!(rows, super::super::ROUTES.len(), "{html}");
        for route in super::super::ROUTES {
            let wrapped = components::breakable_id(route.template).into_string();
            assert!(html.contains(&wrapped), "{} missing", route.template);
        }
    }
}
