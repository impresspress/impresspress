//! The form for a visitor without JavaScript, and the page that thanks for a
//! message.
//!
//! `assets/form.js` asks for the same and says the same sentences.

use maud::{html, Markup};
use wafer_block::http_codec::collect_http_response;
use wafer_run::{context::Context, Message, OutputStream};

use super::service::{Field, MessageRequest, Refusal, HIDDEN_FIELD};
use crate::{
    blocks::crud,
    http::ResponseBuilder,
    ui::{
        components::{Action, ActionTarget},
        templates, SiteConfig,
    },
};

const SENT: &str = "Thank you. Your message was sent.";
const NOT_SENT: &str = "Your message was not sent. Please check your connection and try again.";
const ENOUGH: &str = "That is enough messages for now. Please try again in an hour.";
const NO_NAME: &str = "Please fill in your name.";
const NAME_TOO_LONG: &str = "Your name is too long. Please keep it under 100 characters.";
const NO_EMAIL: &str = "Please fill in a valid e-mail address.";
const NO_MESSAGE: &str = "Please write a message.";
const MESSAGE_TOO_LONG: &str = "Your message is too long. Please keep it under 4,000 characters.";

/// The title of the page with the form, and its heading.
const FORM_TITLE: &str = "Send a message";

/// `GET /b/contact/form`: the empty form.
///
/// It carries no `Referrer-Policy` of its own: under `no-referrer` a browser
/// posts the form as from nowhere, which is refused.
pub async fn form(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let form = form_markup(&MessageRequest::default(), &[], &[]);
    page(
        ctx,
        msg,
        ResponseBuilder::new(),
        FORM_TITLE,
        Some("/"),
        form,
    )
    .await
}

/// `GET /b/contact/sent`: where a plain form lands when its message was taken.
pub async fn sent(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let thanks = html! {
        div .public-page__head { h1 { (SENT) } }
        div .public-page__content { p { a href="/" { "Back to the site" } } }
    };
    page(ctx, msg, ResponseBuilder::new(), SENT, None, thanks).await
}

/// The answer to a plain form whose message was not taken: the form again,
/// with what was typed and what is wrong, under the refusal's own status.
pub async fn refused(
    ctx: &dyn Context,
    msg: &Message,
    typed: &MessageRequest,
    refusal: Refusal,
) -> OutputStream {
    // What was typed is personal.
    let mut answer = ResponseBuilder::new().set_header("Cache-Control", "no-store");
    let (status, say, wrong) = match refusal {
        Refusal::TooLarge => (413, vec![MESSAGE_TOO_LONG], vec![Field::Message]),
        Refusal::FromElsewhere => (403, vec![NOT_SENT], vec![]),
        Refusal::Fields(wrong) => {
            let say = wrong.iter().map(|field| complaint(*field, typed));
            (400, say.collect(), wrong)
        }
        Refusal::Answer(refused) => {
            let refused = collect_http_response(refused).await;
            for (name, value) in &refused.headers {
                if name.eq_ignore_ascii_case("Retry-After") {
                    answer = answer.set_header(name, value);
                }
            }
            let say = if refused.status == 429 {
                ENOUGH
            } else {
                NOT_SENT
            };
            (refused.status, vec![say], vec![])
        }
    };
    let form = form_markup(typed, &say, &wrong);
    page(ctx, msg, answer.status(status), FORM_TITLE, Some("/"), form).await
}

/// What to say about a field that does not hold what it should.
fn complaint(field: Field, typed: &MessageRequest) -> &'static str {
    match field {
        Field::Name if typed.name.trim().is_empty() => NO_NAME,
        Field::Name => NAME_TOO_LONG,
        Field::Email => NO_EMAIL,
        Field::Message if typed.message.trim().is_empty() => NO_MESSAGE,
        Field::Message => MESSAGE_TOO_LONG,
    }
}

/// The form with what was typed, what to `say` about it, and the fields that
/// are `wrong`.
///
/// No field has a `maxlength`: a browser cuts a pasted text off there without
/// a word. And the form is `novalidate`, so that what is wrong is said in the
/// one set of sentences.
fn form_markup(typed: &MessageRequest, say: &[&str], wrong: &[Field]) -> Markup {
    let is_wrong = |field: Field| wrong.contains(&field);
    let invalid = |field: Field| is_wrong(field).then_some("true");
    let described_by = |field: Field| is_wrong(field).then_some("contact-status");
    // The first of them has the cursor, with the sentence as its description.
    let first = |field: Field| wrong.first() == Some(&field);
    html! {
        div .public-page__head { h1 { (FORM_TITLE) } }
        div .public-page__content {
            form method="post" action="/b/contact/api/messages" novalidate {
                @if !say.is_empty() {
                    div #contact-status .alert .alert--error role="status" { (say.join(" ")) }
                }
                div .honeypot aria-hidden="true" {
                    label for="contact-leave-empty" { "Leave this field empty" }
                    input #contact-leave-empty type="text" name=(HIDDEN_FIELD) tabindex="-1" autocomplete="off";
                }
                div .form-group {
                    label .form-label for="contact-name" { "Your name" }
                    input #contact-name .form-input .error[is_wrong(Field::Name)]
                        type="text" name="name" value=(typed.name) autocomplete="name"
                        aria-required="true" aria-invalid=[invalid(Field::Name)]
                        aria-describedby=[described_by(Field::Name)] autofocus[first(Field::Name)];
                }
                div .form-group {
                    label .form-label for="contact-email" { "Your e-mail address" }
                    input #contact-email .form-input .error[is_wrong(Field::Email)]
                        type="email" name="email" value=(typed.email) autocomplete="email"
                        aria-required="true" aria-invalid=[invalid(Field::Email)]
                        aria-describedby=[described_by(Field::Email)] autofocus[first(Field::Email)];
                }
                div .form-group {
                    label .form-label for="contact-message" { "Your message" }
                    textarea #contact-message .form-textarea .error[is_wrong(Field::Message)]
                        name="message" rows="8"
                        aria-required="true" aria-invalid=[invalid(Field::Message)]
                        aria-describedby=[described_by(Field::Message)] autofocus[first(Field::Message)] {
                        (typed.message)
                    }
                }
                (Action::primary("Send message", ActionTarget::Submit { form: None }).render())
            }
        }
    }
}

/// `body` as one of the site's public pages, sent with `answer`.
async fn page(
    ctx: &dyn Context,
    msg: &Message,
    answer: ResponseBuilder,
    title: &str,
    back_url: Option<&str>,
    body: Markup,
) -> OutputStream {
    let site = match SiteConfig::load(ctx).await {
        Ok(site) => site,
        Err(e) => return crud::db_error_page(msg, e, "contact page: site settings read failed"),
    };
    let page = templates::public_page(
        templates::PublicPage {
            title,
            config: &site,
            meta_description: None,
            back_url,
            bg_color: None,
            accent_color: None,
            footer: None,
        },
        body,
    );
    answer
        // The page of the site that holds the form is the one to be found.
        .set_header("X-Robots-Tag", "noindex")
        .body(page.into_string().into_bytes(), "text/html; charset=utf-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A visitor is told the same with and without JavaScript.
    #[test]
    fn the_element_says_the_same_sentences() {
        let script = include_str!("assets/form.js");
        for sentence in [
            SENT,
            NOT_SENT,
            ENOUGH,
            NO_NAME,
            NAME_TOO_LONG,
            NO_EMAIL,
            NO_MESSAGE,
            MESSAGE_TOO_LONG,
        ] {
            assert!(
                script.contains(&format!("'{sentence}'")),
                "form.js does not say {sentence:?}"
            );
        }
    }
}
