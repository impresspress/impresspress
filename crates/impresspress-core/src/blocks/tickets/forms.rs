//! The htmx form handlers behind the tickets admin pages.
//!
//! Each one reads the form body a browser posts, makes the same service call
//! as its JSON twin in `rest`, and answers with what the page swaps in: the
//! re-rendered region and a toast, or a redirect. A New ticket,
//! workflow or note form refused for one of its fields is the form again, as
//! it was sent, with the refusal at that field. Any other refusal is the JSON
//! error envelope `rest` answers, which htmx does not swap and the shared
//! chrome turns into an error toast.

use std::collections::HashMap;

use maud::Markup;
use wafer_run::{context::Context, InputStream, Message, OutputStream};

use super::{
    models::{
        ActorType, CreateTicketInput, FieldRefusal, TicketSource, TicketTypeInput,
        TicketTypeUpdate, WorkflowUpdate,
    },
    pages::{self, Keep, NewTicketValues, TicketPage, WorkflowValues},
    repo, rest, service,
};
use crate::{
    blocks::crud,
    http::{err_bad_request, ResponseBuilder},
    ui,
    util::parse_form_body,
};

/// `POST /b/tickets/admin/tickets`: the inbox's New ticket form. A created
/// ticket is opened: the answer redirects to its page.
pub async fn create_ticket(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let form = match read_form(input).await {
        Ok(form) => form,
        Err(response) => return response,
    };
    let ticket = CreateTicketInput {
        type_id: text(&form, "type_id"),
        subject: text(&form, "subject"),
        description: text(&form, "description"),
        source_path: String::new(),
        subject_type: String::new(),
        subject_id: String::new(),
        evidence_url: String::new(),
        reporter_email: String::new(),
        reporter_wants_reply: false,
        priority: chosen(&form, "priority"),
    };
    match service::create_ticket(
        ctx,
        ticket,
        TicketSource::Admin,
        ActorType::Admin,
        msg.user_id(),
        None,
    )
    .await
    {
        Ok(record) => ResponseBuilder::new()
            .set_header("HX-Redirect", &format!("{}/{}", pages::INBOX, record.id))
            .body(Vec::new(), "text/html; charset=utf-8"),
        Err(service::ServiceError::Refused(refusal)) if ui::is_htmx(msg) => {
            let types = match repo::list_types(ctx, false, 100, 0).await {
                Ok(rows) => rows.records,
                Err(error) => return rest::service_error(service::ServiceError::Db(error)),
            };
            let sent = NewTicketValues {
                type_id: text(&form, "type_id"),
                subject: text(&form, "subject"),
                description: text(&form, "description"),
                priority: text(&form, "priority"),
            };
            refused_form(
                pages::NEW_TICKET_FORM,
                pages::new_ticket_form(&types, &sent, Some(&refusal)),
            )
        }
        Err(error) => rest::service_error(error),
    }
}

/// A refused submission's answer: `form`, drawn as it was sent with the
/// refusal at its field, in place of the form `id` alone. htmx swaps only a
/// 2xx, so it is a 200.
fn refused_form(id: &str, form: Markup) -> OutputStream {
    ResponseBuilder::new()
        .set_header("HX-Retarget", &format!("#{id}"))
        .set_header("HX-Reswap", "outerHTML")
        .body(form.into_string().into_bytes(), "text/html; charset=utf-8")
}

/// `PATCH /b/tickets/admin/tickets/{id}`: the ticket page's Workflow form.
///
/// The form always carries the status and priority it was rendered with, so
/// an unchanged select is the current value, which the service treats as no
/// change. An assignee or an original it did not send at all is left alone; one
/// sent empty is empty, which unassigns the ticket, and which a duplicate
/// ticket's original may not be.
pub async fn update_ticket(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let form = match read_form(input).await {
        Ok(form) => form,
        Err(response) => return response,
    };
    let id = msg.var("id");
    let update = WorkflowUpdate {
        status: chosen(&form, "status"),
        priority: chosen(&form, "priority"),
        assignee_id: form.get("assignee_id").cloned(),
        duplicate_of: form.get("duplicate_of").cloned(),
        legal_hold: Some(checked(&form, "legal_hold")),
        reason: text(&form, "reason"),
    };
    match service::update_workflow(ctx, id, update, ActorType::Admin, msg.user_id()).await {
        Ok(service::WorkflowOutcome::Updated(_)) => {
            ticket_swap(ctx, id, Keep::Note, "Ticket updated", "success").await
        }
        Ok(service::WorkflowOutcome::Unchanged(_)) => {
            ticket_swap(ctx, id, Keep::Note, "No changes to save", "info").await
        }
        Err(service::ServiceError::Refused(refusal)) if ui::is_htmx(msg) => {
            workflow_refused(ctx, id, &form, &refusal).await
        }
        Err(error) => rest::service_error(error),
    }
}

/// The Workflow form as it was sent, with `refusal` at its field.
async fn workflow_refused(
    ctx: &dyn Context,
    id: &str,
    form: &HashMap<String, String>,
    refusal: &FieldRefusal,
) -> OutputStream {
    let view = match TicketPage::load(ctx, id).await {
        Ok(view) => view,
        Err(error) => return rest::service_error(service::ServiceError::Db(error)),
    };
    let sent = WorkflowValues {
        status: text(form, "status"),
        priority: text(form, "priority"),
        assignee_id: text(form, "assignee_id"),
        duplicate_of: text(form, "duplicate_of"),
        reason: text(form, "reason"),
        legal_hold: checked(form, "legal_hold"),
    };
    refused_form(
        pages::WORKFLOW_FORM,
        pages::workflow_form(&view, &sent, Some(refusal), false),
    )
}

/// `POST /b/tickets/admin/tickets/{id}/notes`: the ticket page's note form.
pub async fn add_note(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let form = match read_form(input).await {
        Ok(form) => form,
        Err(response) => return response,
    };
    let id = msg.var("id");
    match service::add_note(
        ctx,
        id,
        &text(&form, "note"),
        ActorType::Admin,
        msg.user_id(),
    )
    .await
    {
        Ok(_) => ticket_swap(ctx, id, Keep::Workflow, "Note added", "success").await,
        Err(service::ServiceError::Refused(refusal)) if ui::is_htmx(msg) => refused_form(
            pages::NOTE_FORM,
            pages::note_form(id, &text(&form, "note"), Some(&refusal), false),
        ),
        Err(error) => rest::service_error(error),
    }
}

/// `POST /b/tickets/admin/types`: the types page's New type form.
pub async fn create_type(ctx: &dyn Context, input: InputStream) -> OutputStream {
    let form = match read_form(input).await {
        Ok(form) => form,
        Err(response) => return response,
    };
    let sort_order = match sort_order(&form) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let kind = TicketTypeInput {
        key: text(&form, "key").trim().to_string(),
        title: text(&form, "title"),
        description: text(&form, "description"),
        guidance: text(&form, "guidance"),
        default_priority: text(&form, "default_priority"),
        escalation_kind: text(&form, "escalation_kind"),
        public_visible: checked(&form, "public_visible"),
        requires_contact: checked(&form, "requires_contact"),
        requests_evidence: checked(&form, "requests_evidence"),
        active: checked(&form, "active"),
        sort_order,
    };
    let key = kind.key.clone();
    match service::create_type(ctx, kind).await {
        Ok(_) => types_swap(ctx, pages::CREATE_TYPE_MODAL, "Ticket type created").await,
        Err(error) => rest::create_type_failure(error, &key),
    }
}

/// `PATCH /b/tickets/admin/types/{id}`: a type's Edit form. Every field is
/// on the form, so every field is sent; an unticked option is `false`.
pub async fn update_type(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    let form = match read_form(input).await {
        Ok(form) => form,
        Err(response) => return response,
    };
    let sort_order = match sort_order(&form) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let id = msg.var("id");
    let update = TicketTypeUpdate {
        key: None,
        title: Some(text(&form, "title")),
        description: Some(text(&form, "description")),
        guidance: Some(text(&form, "guidance")),
        default_priority: Some(text(&form, "default_priority")),
        escalation_kind: Some(text(&form, "escalation_kind")),
        public_visible: Some(checked(&form, "public_visible")),
        requires_contact: Some(checked(&form, "requires_contact")),
        requests_evidence: Some(checked(&form, "requests_evidence")),
        active: Some(checked(&form, "active")),
        sort_order: Some(sort_order),
    };
    match service::update_type(ctx, id, update).await {
        Ok(_) => types_swap(ctx, &pages::edit_type_modal_id(id), "Ticket type saved").await,
        Err(error) => rest::service_error(error),
    }
}

/// The ticket page re-rendered after a write, with `applied` as a toast of
/// `kind`; `keep` is the form that was not the one saved, which stays as it
/// is in the page.
///
/// Called only once the write has landed, so a failed re-read must not look
/// like a failed write: the region becomes a notice saying the change was
/// made and the page needs a reload.
async fn ticket_swap(
    ctx: &dyn Context,
    id: &str,
    keep: Keep,
    applied: &str,
    kind: &str,
) -> OutputStream {
    match TicketPage::load(ctx, id).await {
        Ok(view) => ui::html_response_with_toast(pages::detail_region(&view, keep), applied, kind),
        Err(error) => {
            let reason = crud::db_error_notice(error, "tickets admin: ticket re-read failed");
            ui::swap_error_response(
                pages::DETAIL_REGION,
                &format!(
                    "{applied}, but the ticket could not be loaded again: {reason}. Reload the \
                     page to see it."
                ),
            )
        }
    }
}

/// The type list re-rendered after a write from the modal `modal_id`, which
/// closes, with `applied` as the toast. A failed re-read is a notice in the
/// list's place, as in [`ticket_swap`].
async fn types_swap(ctx: &dyn Context, modal_id: &str, applied: &str) -> OutputStream {
    match repo::list_types(ctx, false, 100, 0).await {
        Ok(rows) => ui::html_response_closing_modal(
            pages::types_region(&rows.records),
            modal_id,
            applied,
            "success",
        ),
        Err(error) => {
            let reason = crud::db_error_notice(error, "tickets admin: type list re-read failed");
            ui::swap_error_response(
                pages::TYPES_REGION,
                &format!(
                    "{applied}, but the type list could not be loaded again: {reason}. Reload \
                     the page to see it."
                ),
            )
        }
    }
}

/// The posted form, refused with 413 past the admin body limit.
async fn read_form(input: InputStream) -> Result<HashMap<String, String>, OutputStream> {
    let raw = input
        .collect_to_bytes()
        .await
        .map_err(OutputStream::error)?;
    if raw.len() > rest::MAX_ADMIN_BODY {
        return Err(rest::too_large());
    }
    Ok(parse_form_body(&raw))
}

/// The field `name` as posted, or empty when the form did not send it.
fn text(form: &HashMap<String, String>, name: &str) -> String {
    form.get(name).cloned().unwrap_or_default()
}

/// The field `name` when it holds a value: an empty select option ("the
/// type's default") or an empty input means "not given".
fn chosen(form: &HashMap<String, String>, name: &str) -> Option<String> {
    form.get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Whether the checkbox `name` was ticked: a browser sends a ticked box and
/// leaves an unticked one out.
fn checked(form: &HashMap<String, String>, name: &str) -> bool {
    form.contains_key(name)
}

/// The Order field as a number; an empty field is 0.
fn sort_order(form: &HashMap<String, String>) -> Result<i64, OutputStream> {
    match chosen(form, "sort_order") {
        None => Ok(0),
        Some(value) => value
            .parse()
            .map_err(|_| err_bad_request("Order must be a whole number.")),
    }
}

#[cfg(test)]
mod tests {
    use wafer_run::{Block, InputStream};

    use super::*;
    use crate::{
        blocks::{
            auth::repo::users::{self, InitialRole},
            tickets::{
                pages::render_tests::{page, seeded},
                TicketsBlock,
            },
        },
        endpoint_match,
        test_support::{admin_msg, seed_user, TestContext},
    };

    /// An active administrator called `name`, by id.
    async fn administrator(ctx: &TestContext, email: &str, name: &str) -> String {
        seed_user(email)
            .display_name(name)
            .role(InitialRole::Admin)
            .insert(&ctx.fixture())
            .await
            .id
    }

    /// `PATCH` the ticket through the JSON API with `body`.
    async fn api_update(
        ctx: &TestContext,
        ticket: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let mut msg = admin_msg("update", &format!("/b/tickets/api/admin/tickets/{ticket}"));
        assert!(endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES).is_some());
        let parts = wafer_block::http_codec::collect_http_response(
            TicketsBlock::new()
                .handle(
                    ctx,
                    msg,
                    InputStream::from_bytes(body.to_string().into_bytes()),
                )
                .await,
        )
        .await;
        (
            parts.status,
            serde_json::from_slice(&parts.body).unwrap_or_default(),
        )
    }

    /// A second ticket of the type `kind`: `(id, number)`.
    async fn another_ticket(ctx: &TestContext, kind: &str) -> (String, String) {
        let record = service::create_ticket(
            ctx,
            CreateTicketInput {
                type_id: kind.into(),
                subject: "The original report".into(),
                description: "The listing says Monday opening is 8am, but it is 9am.".into(),
                source_path: String::new(),
                subject_type: String::new(),
                subject_id: String::new(),
                evidence_url: String::new(),
                reporter_email: String::new(),
                reporter_wants_reply: false,
                priority: None,
            },
            TicketSource::Api,
            ActorType::Api,
            "admin_1",
            None,
        )
        .await
        .expect("create ticket");
        let reference = service::str_field(&record, "reference").to_string();
        (record.id, reference)
    }

    /// The text of the timeline's newest entry, tags dropped.
    fn newest_entry(html: &str) -> String {
        let entry = html
            .split(r#"<li class="ticket-event">"#)
            .nth(1)
            .expect("a timeline entry");
        let entry = entry.split("</ol>").next().unwrap_or(entry);
        let mut text = String::new();
        let mut in_tag = false;
        for c in entry.chars() {
            match c {
                '<' => {
                    in_tag = true;
                    text.push(' ');
                }
                '>' => in_tag = false,
                c if !in_tag => text.push(c),
                _ => {}
            }
        }
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Every refusal of the Workflow form is the form as it was sent, in
    /// place of the form, with one sentence at the one field it is about —
    /// and the JSON API answers the same sentence as a 400. Nothing is
    /// written either way.
    #[tokio::test]
    async fn a_refused_workflow_change_is_said_at_its_field() {
        let (ctx, _, ticket) = seeded().await;
        let own = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
        let own_reference = service::str_field(&own, "reference").to_string();
        let user = seed_user("user@example.com")
            .insert(&ctx.fixture())
            .await
            .id;
        let disabled = administrator(&ctx, "off@example.com", "Off").await;
        users::set_disabled(&ctx.fixture(), &disabled, true)
            .await
            .expect("disable");
        let not_assignable =
            "A ticket can only be assigned to an administrator with an active account.";
        let no_original = "Enter the number of the original ticket.";

        // (status, assignee, duplicate of, reason) → (field, sentence).
        let cases: [([&str; 4], &str, &str); 9] = [
            (
                ["resolved", "", "", ""],
                "workflow-reason",
                "Enter a reason for closing this ticket as Resolved.",
            ),
            (
                ["resolved", "", "", "  "],
                "workflow-reason",
                "Enter a reason for closing this ticket as Resolved.",
            ),
            (
                ["triaged", "nobody", "", "Why"],
                "workflow-assignee",
                not_assignable,
            ),
            (
                ["triaged", &user, "", "Why"],
                "workflow-assignee",
                not_assignable,
            ),
            (
                ["triaged", &disabled, "", "Why"],
                "workflow-assignee",
                not_assignable,
            ),
            (
                ["duplicate", "", "", "Same report"],
                "workflow-duplicate",
                no_original,
            ),
            (
                ["duplicate", "", "TKT-0000000000000000", "Same report"],
                "workflow-duplicate",
                "There is no ticket \u{201c}TKT-0000000000000000\u{201d}.",
            ),
            (
                ["duplicate", "", &own_reference, "Same report"],
                "workflow-duplicate",
                "A ticket cannot be a duplicate of itself.",
            ),
            (
                ["triaged", "", "TKT-0000000000000000", "Why"],
                "workflow-duplicate",
                "Only a ticket with the status Duplicate has an original.",
            ),
        ];
        for ([status, assignee, duplicate, reason], field, sentence) in cases {
            let case = format!("{status}/{assignee}/{duplicate}/{reason}");
            let parts = submit(
                &ctx,
                "update",
                &format!("{}/{ticket}", pages::INBOX),
                &[
                    ("status", status),
                    ("priority", "urgent"),
                    ("assignee_id", assignee),
                    ("duplicate_of", duplicate),
                    ("reason", reason),
                    ("legal_hold", "true"),
                ],
            )
            .await;
            let html = String::from_utf8_lossy(&parts.body);
            assert_eq!(parts.status, 200, "{case}: {html}");
            assert_eq!(header(&parts, "HX-Retarget"), "#ticket-workflow", "{case}");
            assert_eq!(header(&parts, "HX-Reswap"), "outerHTML", "{case}");
            assert!(header(&parts, "HX-Trigger").is_empty(), "{case}: no toast");
            assert!(
                html.starts_with(r#"<form id="ticket-workflow""#),
                "{case}: {html}"
            );
            assert_eq!(html.matches(r#"role="alert""#).count(), 1, "{case}: {html}");
            assert_eq!(html.matches("aria-invalid").count(), 1, "{case}: {html}");
            assert_eq!(html.matches(" autofocus").count(), 1, "{case}: {html}");
            assert!(
                html.contains(&format!(
                    r#"<p class="form-error" id="{field}-error" role="alert">{sentence}"#
                )),
                "{case}: {html}"
            );
            let control = &html[html.find(&format!(r#"id="{field}""#)).expect("control")..];
            let control = &control[..control.find('>').expect("closed")];
            assert!(
                control.contains(r#"aria-invalid="true""#)
                    && control.contains(&format!("{field}-error"))
                    && control.contains("autofocus"),
                "{case}: the marked control is not {field}: {control}"
            );
            // As sent.
            for kept in [
                format!(r#"<option value="{status}" selected>"#),
                r#"<option value="urgent" selected>"#.to_string(),
                format!(r#"<option value="{assignee}" selected>"#),
                format!(r#"name="duplicate_of" maxlength="160" value="{duplicate}""#),
                format!(">{reason}</textarea>"),
                r#"name="legal_hold" value="true" checked"#.to_string(),
            ] {
                assert!(html.contains(&kept), "{case}: lost {kept}: {html}");
            }

            let (code, body) = api_update(
                &ctx,
                &ticket,
                serde_json::json!({
                    "status": status,
                    "assignee_id": assignee,
                    "duplicate_of": duplicate,
                    "reason": reason,
                }),
            )
            .await;
            assert_eq!(code, 400, "{case}: {body}");
            assert!(
                body["message"]
                    .as_str()
                    .is_some_and(|message| message.starts_with(sentence)),
                "{case}: {body}"
            );
            let stored = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
            assert_eq!(service::str_field(&stored, "status"), "new", "{case}");
            assert_eq!(service::str_field(&stored, "assignee_id"), "", "{case}");
        }
    }

    /// The ticket was closed while the form was open: the status that was sent
    /// is refused at the status, and stays selected though the ticket cannot
    /// move to it.
    #[tokio::test]
    async fn a_status_the_ticket_can_no_longer_take_is_refused_at_the_status() {
        let (ctx, _, ticket) = seeded().await;
        let (code, _) = api_update(
            &ctx,
            &ticket,
            serde_json::json!({"status": "resolved", "reason": "Fixed"}),
        )
        .await;
        assert_eq!(code, 200);
        let parts = submit(
            &ctx,
            "update",
            &format!("{}/{ticket}", pages::INBOX),
            &[
                ("status", "investigating"),
                ("priority", "urgent"),
                ("assignee_id", ""),
                ("duplicate_of", ""),
                ("reason", "Looking"),
            ],
        )
        .await;
        let html = String::from_utf8_lossy(&parts.body);
        assert!(
            html.contains(
                r#"id="workflow-status-error" role="alert">This ticket is closed as Resolved."#
            ),
            "{html}"
        );
        assert!(
            html.contains(r#"<option value="investigating" selected>Investigating</option>"#),
            "{html}"
        );
        assert!(html.contains(">Looking</textarea>"), "{html}");
    }

    /// Both ways in take a ticket's number, in any letter case, and its id;
    /// the id is what is stored, and the page shows the number. The form
    /// re-sends the number it shows, which is no change; emptying the field
    /// of a duplicate is refused; reopening drops the original.
    #[tokio::test]
    async fn an_original_is_named_by_its_number_or_id() {
        let (ctx, kind, ticket) = seeded().await;
        let (original, number) = another_ticket(&ctx, &kind).await;
        let path = format!("{}/{ticket}", pages::INBOX);
        let save = |status: &'static str, original: String, reason: &'static str| {
            let (ctx, path) = (&ctx, &path);
            async move {
                let parts = submit(
                    ctx,
                    "update",
                    path,
                    &[
                        ("status", status),
                        ("priority", "urgent"),
                        ("assignee_id", ""),
                        ("duplicate_of", &original),
                        ("reason", reason),
                    ],
                )
                .await;
                (
                    header(&parts, "HX-Trigger").to_string(),
                    String::from_utf8_lossy(&parts.body).into_owned(),
                )
            }
        };
        let stored = || async {
            let row = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
            service::str_field(&row, "duplicate_of").to_string()
        };

        let sent = format!(" {} ", number.to_lowercase());
        let (trigger, html) = save("duplicate", sent, "Same report").await;
        assert!(trigger.contains("Ticket updated"), "{html}");
        assert_eq!(stored().await, original);
        assert!(
            html.contains(&format!(
                r#"name="duplicate_of" maxlength="160" value="{number}""#
            )),
            "{html}"
        );
        assert_eq!(
            html.matches(&format!(r#"href="{}/{original}""#, pages::INBOX))
                .count(),
            1,
            "{html}"
        );
        let entry = newest_entry(&html);
        assert!(
            entry.starts_with("Moved from New to Duplicate by Unknown (admin_1)")
                && entry.contains(&format!("Duplicate of {number}"))
                && entry.ends_with("Reason: Same report"),
            "{entry}"
        );

        let (trigger, html) = save("duplicate", number.clone(), "").await;
        assert!(trigger.contains("No changes to save"), "{html}");
        let (_, html) = save("duplicate", String::new(), "").await;
        assert!(html.contains(r#"id="workflow-duplicate-error""#), "{html}");
        assert_eq!(stored().await, original);

        let (trigger, html) = save("triaged", number.clone(), "").await;
        assert!(trigger.contains("Ticket updated"), "{html}");
        assert_eq!(stored().await, "");
        assert!(
            newest_entry(&html).contains(&format!("No longer a duplicate of {number}")),
            "{html}"
        );

        for named in [number.clone(), original.clone()] {
            let (code, body) = api_update(
                &ctx,
                &ticket,
                serde_json::json!({
                    "status": "duplicate", "duplicate_of": named, "reason": "Same report",
                }),
            )
            .await;
            assert_eq!(code, 200, "{body}");
            assert_eq!(body["duplicate_of"], serde_json::json!(original));
            let (code, _) =
                api_update(&ctx, &ticket, serde_json::json!({"status": "triaged"})).await;
            assert_eq!(code, 200);
        }
    }

    /// A duplicate whose original was deleted by retention can still be
    /// worked, and its page says the original is gone.
    #[tokio::test]
    async fn a_duplicate_outlives_its_original() {
        let (ctx, kind, ticket) = seeded().await;
        let (original, number) = another_ticket(&ctx, &kind).await;
        let (code, _) = api_update(
            &ctx,
            &ticket,
            serde_json::json!({
                "status": "duplicate", "duplicate_of": number, "reason": "Same report",
            }),
        )
        .await;
        assert_eq!(code, 200);
        wafer_core::clients::database::delete(&ctx, repo::TICKETS, &original)
            .await
            .expect("delete the original");

        let path = format!("{}/{ticket}", pages::INBOX);
        let html = page(&ctx, &path).await;
        assert!(html.contains("A deleted ticket ("), "{html}");
        assert!(html.contains(&format!(r#"value="{original}""#)), "{html}");
        let parts = submit(
            &ctx,
            "update",
            &path,
            &[
                ("status", "duplicate"),
                ("priority", "low"),
                ("assignee_id", ""),
                ("duplicate_of", &original),
                ("reason", ""),
            ],
        )
        .await;
        assert!(
            header(&parts, "HX-Trigger").contains("Ticket updated"),
            "{}",
            String::from_utf8_lossy(&parts.body)
        );
    }

    /// An assignee stored before the rule, or who has since lost the role,
    /// stays selected as what they are, and does not stop another field from
    /// being saved.
    #[tokio::test]
    async fn a_stored_assignee_who_cannot_be_chosen_is_shown_and_kept() {
        let (ctx, _, ticket) = seeded().await;
        let path = format!("{}/{ticket}", pages::INBOX);
        let left = administrator(&ctx, "left@example.com", "Lee Left").await;
        users::set_disabled(&ctx.fixture(), &left, true)
            .await
            .expect("disable");
        let left_name = "Lee Left (left@example.com) \u{2013} not an active administrator";
        for (stored, name, priority) in [
            ("nobody", "Unknown (nobody)", "low"),
            (left.as_str(), left_name, "high"),
        ] {
            repo::update_ticket(
                &ctx,
                &ticket,
                HashMap::from([("assignee_id".to_string(), serde_json::json!(stored))]),
            )
            .await
            .expect("store the assignee");
            let html = page(&ctx, &path).await;
            assert!(
                html.contains(&format!(
                    r#"<option value="{stored}" selected>{name}</option>"#
                )),
                "{html}"
            );
            let parts = submit(
                &ctx,
                "update",
                &path,
                &[
                    ("status", "new"),
                    ("priority", priority),
                    ("assignee_id", stored),
                    ("duplicate_of", ""),
                    ("reason", ""),
                ],
            )
            .await;
            assert!(header(&parts, "HX-Trigger").contains("Ticket updated"));
            let row = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
            assert_eq!(service::str_field(&row, "priority"), priority);
            assert_eq!(service::str_field(&row, "assignee_id"), stored);
        }
    }

    /// Each entry says what changed, from what to what, and who did it; one
    /// save that changes several things says each. An entry recorded without
    /// the replaced values says only what it set.
    #[tokio::test]
    async fn the_timeline_says_what_changed_and_who_did_it() {
        let (ctx, _, ticket) = seeded().await;
        let ana = administrator(&ctx, "ana@example.com", "Ana Lopez").await;
        let bo = administrator(&ctx, "bo@example.com", "Bo Chen").await;
        let change = |body: serde_json::Value| {
            let (ctx, ticket, ana) = (&ctx, &ticket, &ana);
            async move {
                let update = serde_json::from_value(body).expect("a workflow update");
                service::update_workflow(ctx, ticket, update, ActorType::Admin, ana)
                    .await
                    .expect("update");
                newest_entry(&page(ctx, &format!("{}/{ticket}", pages::INBOX)).await)
            }
        };
        let by = "by Ana Lopez";
        for (body, said) in [
            (
                serde_json::json!({"assignee_id": ana}),
                format!("Assigned to Ana Lopez (ana@example.com) {by}"),
            ),
            (
                serde_json::json!({"assignee_id": bo}),
                format!(
                    "Reassigned from Ana Lopez (ana@example.com) to Bo Chen (bo@example.com) {by}"
                ),
            ),
            (
                serde_json::json!({"assignee_id": ""}),
                format!("Unassigned from Bo Chen (bo@example.com) {by}"),
            ),
            (
                serde_json::json!({"priority": "low"}),
                format!("Priority changed from Urgent to Low {by}"),
            ),
        ] {
            let entry = change(body).await;
            assert!(entry.starts_with(&said), "{said}: {entry}");
        }
        let resolved = change(
            serde_json::json!({"status": "resolved", "legal_hold": true, "reason": "Fixed"}),
        )
        .await;
        assert!(
            resolved.starts_with(&format!("Moved from New to Resolved {by}"))
                && resolved.contains("Legal hold placed Reason: Fixed"),
            "{resolved}"
        );

        repo::append_event(
            &ctx,
            &ticket,
            "resolved",
            ActorType::Admin,
            "gone",
            "",
            &serde_json::json!({"status": "resolved", "assignee_id": "nobody"}),
            None,
        )
        .await
        .expect("an entry without the replaced values");
        let entry = newest_entry(&page(&ctx, &format!("{}/{ticket}", pages::INBOX)).await);
        assert!(
            entry.starts_with("Moved to Resolved by Unknown (gone)")
                && entry.contains("Assigned to Unknown (nobody)"),
            "{entry}"
        );
    }

    /// The first entry names the way the ticket came in, for each of them.
    #[tokio::test]
    async fn a_created_entry_names_its_origin() {
        let (ctx, kind, _) = seeded().await;
        for (source, actor, id, said) in [
            (
                TicketSource::PublicForm,
                ActorType::Public,
                "",
                "Created from the public form by the reporter",
            ),
            (
                TicketSource::Admin,
                ActorType::Admin,
                "gone",
                "Created in the admin by Unknown (gone)",
            ),
            (
                TicketSource::Api,
                ActorType::Api,
                "gone",
                "Created via API by Unknown (gone)",
            ),
            (
                TicketSource::Ai,
                ActorType::Ai,
                "gone",
                "Created via AI by Unknown (gone)",
            ),
        ] {
            let ticket = service::create_ticket(
                &ctx,
                CreateTicketInput {
                    type_id: kind.clone(),
                    subject: "Footer link is broken".into(),
                    description: "The privacy link in the footer answers 404.".into(),
                    source_path: String::new(),
                    subject_type: String::new(),
                    subject_id: String::new(),
                    evidence_url: String::new(),
                    reporter_email: String::new(),
                    reporter_wants_reply: false,
                    priority: None,
                },
                source,
                actor,
                id,
                None,
            )
            .await
            .expect("create ticket");
            let html = page(&ctx, &format!("{}/{}", pages::INBOX, ticket.id)).await;
            let entry = newest_entry(&html);
            assert!(entry.starts_with(said), "{said}: {entry}");
        }
    }

    /// Post `fields` to `path` the way htmx submits a form, through the
    /// block's own dispatch.
    async fn submit(
        ctx: &TestContext,
        action: &str,
        path: &str,
        fields: &[(&str, &str)],
    ) -> wafer_block::http_codec::HttpResponseParts {
        let mut msg = admin_msg(action, path);
        msg.set_meta("http.header.hx-request", "true");
        msg.set_meta(
            "http.header.content-type",
            "application/x-www-form-urlencoded",
        );
        assert!(
            endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES).is_some(),
            "no route for {action} {path}"
        );
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in fields {
            body.append_pair(name, value);
        }
        let out = TicketsBlock::new()
            .handle(
                ctx,
                msg,
                InputStream::from_bytes(body.finish().into_bytes()),
            )
            .await;
        wafer_block::http_codec::collect_http_response(out).await
    }

    fn header<'a>(parts: &'a wafer_block::http_codec::HttpResponseParts, name: &str) -> &'a str {
        parts
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map_or("", |(_, value)| value.as_str())
    }

    #[tokio::test]
    async fn a_new_ticket_opens_its_own_page() {
        let (ctx, kind, _) = seeded().await;
        let parts = submit(
            &ctx,
            "create",
            pages::INBOX,
            &[
                ("type_id", &kind),
                ("subject", "Footer link is broken"),
                ("description", "The privacy link in the footer answers 404."),
                ("priority", ""),
            ],
        )
        .await;
        assert_eq!(
            parts.status,
            200,
            "{}",
            String::from_utf8_lossy(&parts.body)
        );
        let target = header(&parts, "HX-Redirect");
        let id = target
            .strip_prefix(&format!("{}/", pages::INBOX))
            .expect("redirects to the ticket page");
        let created = repo::get_ticket(&ctx, id).await.expect("ticket exists");
        assert_eq!(service::str_field(&created, "source"), "admin");
        assert_eq!(
            service::str_field(&created, "priority"),
            "normal",
            "an empty priority is the type's default"
        );
    }

    /// Asserts that `html` marks `control` alone, with `sentence` under it.
    fn refused_at(html: &str, control: &str, sentence: &str) {
        assert_eq!(html.matches(r#"role="alert""#).count(), 1, "{html}");
        assert_eq!(html.matches("aria-invalid").count(), 1, "{html}");
        assert!(
            html.contains(&format!(
                r#"<p class="form-error" id="{control}-error" role="alert">{sentence}"#
            )),
            "{sentence:?} is not at {control}: {html}"
        );
        let tag = &html[html.find(&format!(r#"id="{control}""#)).expect("control")..];
        let tag = &tag[..tag.find('>').expect("closed")];
        assert!(
            tag.contains(r#"aria-invalid="true""#)
                && tag.contains(&format!("{control}-error"))
                && tag.contains("autofocus"),
            "{control} is not the marked control: {tag}"
        );
    }

    /// A refused New ticket form is the form as it was sent, in place of the
    /// form in the open modal, with one sentence at the field it is about;
    /// the JSON API answers the same sentence as a 400. No ticket is made.
    #[tokio::test]
    async fn a_refused_new_ticket_is_said_at_its_field() {
        let (ctx, kind, _) = seeded().await;
        let own = repo::get_type(&ctx, &kind).await.expect("type");
        let kind_with = |key: &'static str, active: bool, requires_contact: bool| {
            let ctx = &ctx;
            async move {
                service::create_type(
                    ctx,
                    TicketTypeInput {
                        key: key.into(),
                        title: format!("The {key} type"),
                        description: String::new(),
                        guidance: String::new(),
                        default_priority: "normal".into(),
                        escalation_kind: "none".into(),
                        public_visible: false,
                        requires_contact,
                        requests_evidence: false,
                        active,
                        sort_order: 0,
                    },
                )
                .await
                .expect("create type")
                .id
            }
        };
        let retired = kind_with("retired", false, false).await;
        let contact = kind_with("contact", true, true).await;
        let good = "The privacy link in the footer answers 404.";
        let long = "x".repeat(161);
        let own_title = service::str_field(&own, "title").to_string();
        // (type, subject, description, priority) → (field, sentence, the
        // type shown).
        let cases: [([&str; 4], &str, &str, &str); 9] = [
            (
                [&kind, "   ", good, "high"],
                "new-ticket-subject",
                "Enter a subject.",
                &own_title,
            ),
            (
                [&kind, "Hi", good, "high"],
                "new-ticket-subject",
                "The subject must be plain text of 5 to 160 characters.",
                &own_title,
            ),
            (
                [&kind, &long, good, ""],
                "new-ticket-subject",
                "The subject must be plain text of 5 to 160 characters.",
                &own_title,
            ),
            (
                [&kind, "Footer link", "", "high"],
                "new-ticket-description",
                "Enter a description.",
                &own_title,
            ),
            (
                [&kind, "Footer link", "Too short", "high"],
                "new-ticket-description",
                "The description must be plain text of 20 to 4000 characters.",
                &own_title,
            ),
            (
                [&kind, "Footer link", good, "soon"],
                "new-ticket-priority",
                "Choose one of the priorities.",
                &own_title,
            ),
            (
                ["gone", "Footer link", good, "high"],
                "new-ticket-type",
                "This ticket type no longer exists. Choose another.",
                "Unknown (gone)",
            ),
            (
                [&retired, "Footer link", good, "high"],
                "new-ticket-type",
                "This ticket type is not in use any more. Choose another.",
                "The retired type",
            ),
            (
                [&contact, "Footer link", good, "high"],
                "new-ticket-type",
                "Tickets of this type need the reporter's email address",
                "The contact type",
            ),
        ];
        for ([type_id, subject, description, priority], control, sentence, title) in cases {
            let parts = submit(
                &ctx,
                "create",
                pages::INBOX,
                &[
                    ("type_id", type_id),
                    ("subject", subject),
                    ("description", description),
                    ("priority", priority),
                ],
            )
            .await;
            let html = String::from_utf8_lossy(&parts.body);
            assert_eq!(parts.status, 200, "{html}");
            assert_eq!(header(&parts, "HX-Retarget"), "#new-ticket-form");
            assert_eq!(header(&parts, "HX-Reswap"), "outerHTML");
            assert!(header(&parts, "HX-Redirect").is_empty());
            assert!(html.starts_with(r#"<form id="new-ticket-form""#), "{html}");
            refused_at(&html, control, sentence);
            for kept in [
                format!(r#"<option value="{type_id}" selected>{title}</option>"#),
                format!(r#"value="{subject}""#),
                format!(">{description}</textarea>"),
                format!(r#"<option value="{priority}" selected>"#),
            ] {
                assert!(html.contains(&kept), "{sentence}: lost {kept}: {html}");
            }

            let mut msg = admin_msg("create", "/b/tickets/api/admin/tickets");
            assert!(endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES).is_some());
            let mut body = serde_json::json!({
                "source": "api",
                "type_id": type_id,
                "subject": subject,
                "description": description,
            });
            if !priority.is_empty() {
                body["priority"] = priority.into();
            }
            let parts = wafer_block::http_codec::collect_http_response(
                TicketsBlock::new()
                    .handle(
                        &ctx,
                        msg,
                        InputStream::from_bytes(body.to_string().into_bytes()),
                    )
                    .await,
            )
            .await;
            let answer = String::from_utf8_lossy(&parts.body);
            assert_eq!(parts.status, 400, "{answer}");
            assert!(answer.contains(sentence), "{answer}");
        }
        assert_eq!(
            repo::count_tickets(&ctx, Vec::new()).await.expect("count"),
            1,
            "a refused form made a ticket"
        );
    }

    /// A refused note is the note form as it was sent, with the sentence at
    /// the note, in place of that form alone.
    #[tokio::test]
    async fn a_refused_note_is_said_at_the_note() {
        let (ctx, _, ticket) = seeded().await;
        let long = "x".repeat(4_001);
        for (note, sentence) in [
            ("  ", "Enter a note."),
            (
                long.as_str(),
                "The note must be plain text of at most 4000 characters.",
            ),
        ] {
            let parts = submit(
                &ctx,
                "create",
                &format!("{}/{ticket}/notes", pages::INBOX),
                &[("note", note)],
            )
            .await;
            let html = String::from_utf8_lossy(&parts.body);
            assert_eq!(parts.status, 200, "{html}");
            assert_eq!(header(&parts, "HX-Retarget"), "#ticket-note-form");
            assert!(header(&parts, "HX-Trigger").is_empty());
            assert!(html.starts_with(r#"<form id="ticket-note-form""#), "{html}");
            refused_at(&html, "ticket-note", sentence);
            assert!(html.contains(&format!(">{note}</textarea>")), "{html}");
        }
        let html = page(&ctx, &format!("{}/{ticket}", pages::INBOX)).await;
        assert!(!html.contains("Internal note</strong>"), "{html}");
    }

    /// Saving one of the ticket page's two forms leaves the other as it is in
    /// the page, unsent text and all; a page load keeps neither, because the
    /// form it would keep may be another ticket's.
    #[tokio::test]
    async fn saving_one_form_keeps_the_other() {
        let (ctx, _, ticket) = seeded().await;
        let path = format!("{}/{ticket}", pages::INBOX);
        let kept = |html: &str| {
            ["ticket-workflow", "ticket-note-form"]
                .into_iter()
                .filter(|id| html.contains(&format!(r#"<form id="{id}" hx-preserve"#)))
                .collect::<Vec<_>>()
        };
        for priority in ["low", "low"] {
            let parts = submit(
                &ctx,
                "update",
                &path,
                &[("status", "new"), ("priority", priority)],
            )
            .await;
            let html = String::from_utf8_lossy(&parts.body);
            assert_eq!(kept(&html), ["ticket-note-form"], "{html}");
        }
        let parts = submit(
            &ctx,
            "create",
            &format!("{path}/notes"),
            &[("note", "Called the venue.")],
        )
        .await;
        let html = String::from_utf8_lossy(&parts.body);
        assert_eq!(kept(&html), ["ticket-workflow"], "{html}");
        let html = page(&ctx, &path).await;
        assert!(!html.contains("hx-preserve"), "{html}");
    }

    /// The Workflow form changes the status and answers with the ticket
    /// region (the new badge in it) and a toast.
    #[tokio::test]
    async fn the_workflow_form_moves_the_ticket_and_re_renders_it() {
        let (ctx, _, ticket) = seeded().await;
        let ana = administrator(&ctx, "ana@example.com", "Ana Lopez").await;
        let parts = submit(
            &ctx,
            "update",
            &format!("{}/{ticket}", pages::INBOX),
            &[
                ("status", "investigating"),
                ("priority", "high"),
                ("assignee_id", &ana),
                ("duplicate_of", ""),
                ("reason", "Picked up"),
                ("legal_hold", "true"),
            ],
        )
        .await;
        let html = String::from_utf8_lossy(&parts.body);
        assert_eq!(parts.status, 200, "{html}");
        assert!(
            html.starts_with(r#"<div class="ticket-detail" id="ticket-detail">"#),
            "{html}"
        );
        assert!(html.contains(">Investigating</span>"), "{html}");
        assert!(html.contains(">Legal hold</span>"), "{html}");
        assert!(header(&parts, "HX-Trigger").contains("Ticket updated"));
        let stored = repo::get_ticket(&ctx, &ticket).await.expect("ticket");
        assert_eq!(service::str_field(&stored, "status"), "investigating");
        assert_eq!(service::str_field(&stored, "assignee_id"), ana);
        assert!(service::bool_field(&stored, "legal_hold"));
    }

    /// The form re-sends every field it shows. Saving it unchanged writes
    /// nothing and adds no timeline entry; changing one field records only
    /// that field.
    #[tokio::test]
    async fn only_changed_workflow_fields_are_written_and_recorded() {
        let (ctx, _, ticket) = seeded().await;
        let unchanged = [
            ("status", "new"),
            ("priority", "urgent"),
            ("assignee_id", ""),
            ("duplicate_of", ""),
            ("reason", ""),
        ];
        let path = format!("{}/{ticket}", pages::INBOX);
        let before = repo::list_events(&ctx, &ticket, 50)
            .await
            .expect("events")
            .len();
        let parts = submit(&ctx, "update", &path, &unchanged).await;
        assert_eq!(parts.status, 200);
        assert!(
            header(&parts, "HX-Trigger").contains("No changes to save"),
            "{}",
            header(&parts, "HX-Trigger")
        );
        let after = repo::list_events(&ctx, &ticket, 50).await.expect("events");
        assert_eq!(after.len(), before, "an unchanged save is not an event");

        // A reason with no change is refused, not dropped: the form comes
        // back holding it and says where a comment goes.
        let mut reason_only = unchanged;
        reason_only[4] = ("reason", "Just a comment");
        let refused = submit(&ctx, "update", &path, &reason_only).await;
        let html = String::from_utf8_lossy(&refused.body);
        assert!(
            html.contains(&format!(
                r#"id="workflow-reason-error" role="alert">{}"#,
                service::REASON_WITHOUT_CHANGE
            )) && html.contains(">Just a comment</textarea>"),
            "{html}"
        );
        let after = repo::list_events(&ctx, &ticket, 50).await.expect("events");
        assert_eq!(after.len(), before, "a refused save is not an event");

        let mut changed = unchanged;
        changed[1] = ("priority", "low");
        assert_eq!(submit(&ctx, "update", &path, &changed).await.status, 200);
        let events = repo::list_events(&ctx, &ticket, 50).await.expect("events");
        assert_eq!(events.len(), before + 1);
        let metadata = events[0]
            .data
            .get("metadata_json")
            .or_else(|| events[0].data.get("metadata"))
            .cloned()
            .unwrap_or_default();
        let metadata: serde_json::Value = match metadata {
            serde_json::Value::String(text) => serde_json::from_str(&text).unwrap_or_default(),
            value => value,
        };
        assert_eq!(
            metadata,
            serde_json::json!({ "priority": "low", "previous": { "priority": "urgent" } }),
            "{:?}",
            events[0]
        );
    }

    /// The JSON API answers the same: a reason with no change is a 400 with
    /// the same sentence, and an empty patch changes and records nothing.
    #[tokio::test]
    async fn the_api_refuses_a_reason_without_a_change() {
        let (ctx, _, ticket) = seeded().await;
        let path = format!("/b/tickets/api/admin/tickets/{ticket}");
        let patch = |body: &'static str| {
            let mut msg = admin_msg("update", &path);
            assert!(endpoint_match::dispatch(&mut msg, crate::blocks::tickets::ROUTES).is_some());
            (msg, InputStream::from_bytes(body.as_bytes().to_vec()))
        };
        let before = repo::list_events(&ctx, &ticket, 50)
            .await
            .expect("events")
            .len();

        let (msg, body) = patch(r#"{"reason":"Just a comment"}"#);
        let parts = wafer_block::http_codec::collect_http_response(
            TicketsBlock::new().handle(&ctx, msg, body).await,
        )
        .await;
        assert_eq!(parts.status, 400);
        assert!(String::from_utf8_lossy(&parts.body).contains(service::REASON_WITHOUT_CHANGE));

        let (msg, body) = patch("{}");
        let parts = wafer_block::http_codec::collect_http_response(
            TicketsBlock::new().handle(&ctx, msg, body).await,
        )
        .await;
        assert_eq!(
            parts.status,
            200,
            "{}",
            String::from_utf8_lossy(&parts.body)
        );
        let after = repo::list_events(&ctx, &ticket, 50)
            .await
            .expect("events")
            .len();
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn a_note_lands_on_the_timeline() {
        let (ctx, _, ticket) = seeded().await;
        let parts = submit(
            &ctx,
            "create",
            &format!("{}/{ticket}/notes", pages::INBOX),
            &[("note", "Called the venue.")],
        )
        .await;
        let html = String::from_utf8_lossy(&parts.body);
        assert_eq!(parts.status, 200, "{html}");
        assert!(html.contains("Internal note</strong>"), "{html}");
        assert!(
            newest_entry(&html).ends_with("UTC Called the venue."),
            "a note is not a reason: {html}"
        );
        assert!(header(&parts, "HX-Trigger").contains("Note added"));
    }

    /// A created type closes its modal and comes back in the list; an
    /// unticked option is `false`.
    #[tokio::test]
    async fn a_new_type_closes_the_modal_and_joins_the_list() {
        let ctx = TestContext::with_tickets().await;
        let parts = submit(
            &ctx,
            "create",
            pages::TYPES,
            &[
                ("key", "billing"),
                ("title", "Billing"),
                ("description", ""),
                ("guidance", ""),
                ("default_priority", "high"),
                ("escalation_kind", "none"),
                ("sort_order", "5"),
                ("active", "true"),
            ],
        )
        .await;
        let html = String::from_utf8_lossy(&parts.body);
        assert_eq!(parts.status, 200, "{html}");
        assert!(html.starts_with(r#"<div id="ticket-types">"#), "{html}");
        assert!(html.contains(">Billing</span>"), "{html}");
        let trigger = header(&parts, "HX-Trigger");
        assert!(
            trigger.contains(r#""closeModal":{"id":"create-type"}"#),
            "{trigger}"
        );
        let rows = repo::list_types(&ctx, false, 10, 0)
            .await
            .expect("types")
            .records;
        assert!(service::bool_field(&rows[0], "active"));
        assert!(!service::bool_field(&rows[0], "public_visible"));
    }

    #[tokio::test]
    async fn a_taken_key_and_a_bad_order_are_refused() {
        let (ctx, _, _) = seeded().await;
        let taken = submit(
            &ctx,
            "create",
            pages::TYPES,
            &[
                ("key", "incorrect-info"),
                ("title", "Again"),
                ("default_priority", "normal"),
                ("escalation_kind", "none"),
            ],
        )
        .await;
        assert_eq!(taken.status, 409);
        let order = submit(
            &ctx,
            "create",
            pages::TYPES,
            &[
                ("key", "other"),
                ("title", "Other"),
                ("default_priority", "normal"),
                ("escalation_kind", "none"),
                ("sort_order", "first"),
            ],
        )
        .await;
        assert_eq!(order.status, 400);
        assert!(String::from_utf8_lossy(&order.body).contains("Order must be a whole number"));
    }

    /// The Edit form sends every field, so unticking an option turns it off.
    #[tokio::test]
    async fn editing_a_type_saves_every_field() {
        let (ctx, kind, _) = seeded().await;
        let parts = submit(
            &ctx,
            "update",
            &format!("{}/{kind}", pages::TYPES),
            &[
                ("title", "Wrong information"),
                ("description", ""),
                ("guidance", "Say what is wrong."),
                ("default_priority", "low"),
                ("escalation_kind", "none"),
                ("sort_order", "1"),
                ("active", "true"),
            ],
        )
        .await;
        assert_eq!(
            parts.status,
            200,
            "{}",
            String::from_utf8_lossy(&parts.body)
        );
        assert!(header(&parts, "HX-Trigger").contains(&format!("edit-type-{kind}")));
        let stored = repo::get_type(&ctx, &kind).await.expect("type");
        assert_eq!(service::str_field(&stored, "title"), "Wrong information");
        assert!(!service::bool_field(&stored, "requests_evidence"));
    }
}
