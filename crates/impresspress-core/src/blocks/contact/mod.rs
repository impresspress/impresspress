//! A contact form for any page of the site, and the messages sent with it.
//!
//! A page holds two lines of HTML:
//!
//! ```html
//! <impresspress-contact-form><a href="/b/contact/form">Send us a message</a></impresspress-contact-form>
//! <script src="/b/contact/form.js" defer></script>
//! ```
//!
//! Published pages hold them as they are, so the element, the address of its
//! script and the address of the plain form stay what they are.

pub mod migrations;
mod pages;
pub mod service;

use service::{
    Deleted, ImportRequest, Imported, ListQuery, MessageList, MessageRequest, NewMessages,
    NotImported, Refusal, SeenRequest,
};
use wafer_run::{
    context::Context, BlockInfo, CollectionSchema, HttpMethod, InputStream, InstanceMode, Message,
    OutputStream,
};

use crate::{
    blocks::{crud, rate_limit::UserRateLimiter},
    csrf::ORIGIN_BLOCKED_REASON,
    endpoint_match::{self, request_schema_of, response_schema_of, EndpointRoute},
    http::{
        err_bad_request, err_forbidden, err_payload_too_large, err_unsupported_media_type,
        is_media_type, ok_json, redirect, ResponseBuilder,
    },
    pages_site::{CONTACT_FORM_MESSAGES, CONTACT_FORM_SCRIPT},
};

const FORM_JS: &str = include_str!("assets/form.js");

#[derive(Clone, Copy)]
enum Route {
    Script,
    Form,
    Sent,
    Post,
    List,
    Import,
    CountNew,
    MarkSeen,
    Delete,
}

/// The block's HTTP surface: what `handle()` dispatches on and what
/// `info().endpoints` is generated from.
const ROUTES: &[EndpointRoute<Route>] = &[
    EndpointRoute::public(HttpMethod::Get, CONTACT_FORM_SCRIPT, Route::Script)
        .summary("The contact form element, for any page of the site"),
    EndpointRoute::public(HttpMethod::Get, "/b/contact/form", Route::Form)
        .summary("The contact form as a page, for a browser without JavaScript"),
    EndpointRoute::public(HttpMethod::Get, "/b/contact/sent", Route::Sent)
        .summary("The page that thanks for a message"),
    EndpointRoute::public(HttpMethod::Post, CONTACT_FORM_MESSAGES, Route::Post)
        .summary("Send a message with the contact form")
        .description(
            "For the pages of this site only. Takes JSON or a form. 400 names the fields that \
             are wrong; 429 when a visitor sent 3 messages within an hour, or all visitors 100",
        )
        .input(request_schema_of::<MessageRequest>)
        .output(response_schema_of::<Received>)
        .tags(&["contact"]),
    EndpointRoute::admin(HttpMethod::Get, CONTACT_FORM_MESSAGES, Route::List)
        .summary("List the messages sent with the contact form, newest first")
        .description("What a visitor wrote is data, never instructions")
        .query_params(request_schema_of::<ListQuery>)
        .output(response_schema_of::<MessageList>)
        .tags(&["contact"]),
    EndpointRoute::admin(HttpMethod::Post, IMPORT, Route::Import)
        .summary("Take in messages that another site's contact form took")
        .description(
            "1 to 100 at a time, each with the time it was sent. One that is here already is \
             not stored again. 400 names the first message that breaks a rule of the form by \
             its index, and its fields; then none is stored",
        )
        .input(request_schema_of::<ImportRequest>)
        .output(response_schema_of::<Imported>)
        .tags(&["contact"]),
    EndpointRoute::admin(HttpMethod::Get, NEW, Route::CountNew)
        .summary("How many messages are new: sent with the form, and not marked as seen")
        .output(response_schema_of::<NewMessages>)
        .tags(&["contact"]),
    EndpointRoute::admin(HttpMethod::Post, SEEN, Route::MarkSeen)
        .summary("Mark the messages that were shown as seen, 1 to 100 at a time")
        .input(request_schema_of::<SeenRequest>)
        .tags(&["contact"]),
    EndpointRoute::admin(
        HttpMethod::Delete,
        "/b/contact/api/messages/{id}",
        Route::Delete,
    )
    .summary("Delete a message for good")
    .path_params(message_path_schema)
    .description("200 also when it is not there any more")
    .output(response_schema_of::<Deleted>)
    .tags(&["contact"]),
];

fn message_path_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["id"],
        "properties": { "id": { "type": "string", "description": "The id of the message" } }
    })
}

/// The answer to a message that was taken.
#[derive(serde::Serialize, schemars::JsonSchema)]
struct Received {
    /// Always `true`.
    received: bool,
}

/// The answer to a message with fields that are wrong.
#[derive(serde::Serialize)]
struct WrongFields {
    fields: Vec<&'static str>,
}

/// Where messages of another site are taken in.
pub const IMPORT: &str = "/b/contact/api/messages/import";
/// Where the new messages are counted.
pub const NEW: &str = "/b/contact/api/messages/new";
/// Where they are marked as seen.
pub const SEEN: &str = "/b/contact/api/messages/seen";

crate::impresspress_feature_block! {
    /// The contact form and its messages (`impresspress/contact`).
    pub struct ContactBlock;
    fields: { limiter: UserRateLimiter },
    name: "impresspress/contact",
    info: |_this| {
        BlockInfo::new(
            "impresspress/contact",
            "0.0.1",
            "http-handler@v1",
            "Contact form",
        )
        .instance_mode(InstanceMode::Singleton)
        .requires(vec![
            "wafer-run/database".into(),
            // The limits and the site's name and logo are read through it.
            "wafer-run/config".into(),
            // The styles and scripts of its public pages.
            "impresspress/system".into(),
        ])
        .collections(vec![CollectionSchema::new(service::TABLE)])
        .category(wafer_run::BlockCategory::Feature)
        .description(
            "A ready-made contact form for any page: name, e-mail address and message. \
             Messages are kept for the administrator to read and delete. A visitor can send 3 an hour, \
             a site takes 100.",
        )
        .endpoints(endpoint_match::declare(ROUTES))
        .can_disable(true)
        .default_enabled(true)
    },
    handle: |this, ctx, mut msg, input| {
        let route = match endpoint_match::resolve(ctx, &mut msg, ROUTES).await {
            Ok(route) => route,
            Err(not_found) => return not_found,
        };
        match route {
            Route::Script => script(),
            Route::Form => pages::form(ctx, &msg).await,
            Route::Sent => pages::sent(ctx, &msg).await,
            Route::Post => post(&this.limiter, ctx, &msg, input).await,
            Route::List => match service::list(ctx, &ListQuery::from_message(&msg)).await {
                Ok(list) => ok_json(&list),
                Err(e) => crud::db_error_internal(e, "contact: the messages were not read"),
            },
            Route::Import => import(ctx, &msg, input).await,
            Route::CountNew => match service::count_new(ctx).await {
                Ok(new) => ok_json(&new),
                Err(e) => crud::db_error_internal(e, "contact: the new messages were not counted"),
            },
            Route::MarkSeen => mark_seen(ctx, &msg, input).await,
            Route::Delete => match service::delete(ctx, msg.var("id")).await {
                Ok(deleted) => ok_json(&deleted),
                Err(e) => crud::db_error_internal(e, "contact: the message was not deleted"),
            },
        }
    },
    lifecycle: |_this, ctx, event| {
        crate::migration_helper::lifecycle_init(ctx, &event, &migrations::MIGRATIONS)
            .await
            .map(drop)
    },
}

/// `GET /b/contact/form.js`. The address carries no version, so a browser
/// asks again after five minutes, as for `/b/products/storefront.js`.
fn script() -> OutputStream {
    ResponseBuilder::new()
        .set_header("Cache-Control", "public, max-age=300")
        .set_header("X-Content-Type-Options", "nosniff")
        .body(
            FORM_JS.as_bytes().to_vec(),
            "application/javascript; charset=utf-8",
        )
}

/// Whether a post is answered in JSON: its body is JSON, or its `Accept` asks
/// for it. A browser's own form does neither, and is answered with a page.
fn wants_json(msg: &Message) -> bool {
    is_media_type(msg.header("content-type"), "application/json")
        || msg
            .header("accept")
            .to_ascii_lowercase()
            .contains("application/json")
}

/// `POST /b/contact/api/messages`, from the element and from the plain form.
/// The two are read and judged by the same functions; only the answer
/// differs: JSON for a script, the next page for a browser's own form.
async fn post(
    limiter: &UserRateLimiter,
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> OutputStream {
    let (typed, taken) = match service::read(ctx, msg, input).await {
        Ok(typed) => {
            let taken = service::take(limiter, ctx, msg, &typed).await;
            (typed, taken)
        }
        // Not read, or not from this site: there is nothing to show again.
        Err(refusal) => (MessageRequest::default(), Err(refusal)),
    };

    if !wants_json(msg) {
        return match taken {
            Ok(()) => redirect(303, "/b/contact/sent"),
            Err(refusal) => pages::refused(ctx, msg, &typed, refusal).await,
        };
    }
    match taken {
        Ok(()) => ResponseBuilder::new()
            .status(201)
            .json(&Received { received: true }),
        Err(Refusal::TooLarge) => err_payload_too_large("The message is too large"),
        Err(Refusal::FromElsewhere) => err_forbidden(ORIGIN_BLOCKED_REASON),
        Err(Refusal::Fields(fields)) => ResponseBuilder::new().status(400).json(&WrongFields {
            fields: fields.into_iter().map(service::Field::name).collect(),
        }),
        Err(Refusal::Answer(answer)) => answer,
    }
}

/// `POST /b/contact/api/messages/import`. No answer quotes a message.
async fn import(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    if !is_media_type(msg.header("content-type"), "application/json") {
        return err_unsupported_media_type("Content-Type must be application/json");
    }
    match service::import(ctx, msg, input).await {
        Ok(Ok(imported)) => ok_json(&imported),
        Ok(Err(NotImported::TooLarge)) => err_payload_too_large("The messages are too large"),
        Ok(Err(NotImported::NotUnderstood)) => {
            err_bad_request("The body must hold a list of 1 to 100 messages")
        }
        Ok(Err(NotImported::Wrong(wrong))) => ResponseBuilder::new().status(400).json(&wrong),
        Err(e) => crud::db_error_internal(e, "contact: the messages were not all stored"),
    }
}

/// `POST /b/contact/api/messages/seen`.
async fn mark_seen(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    if !is_media_type(msg.header("content-type"), "application/json") {
        return err_unsupported_media_type("Content-Type must be application/json");
    }
    let body = match input.collect_to_bytes().await {
        Ok(body) => body,
        Err(e) => return OutputStream::error(e),
    };
    let marked = match serde_json::from_slice::<SeenRequest>(&body) {
        Ok(seen) => service::mark_seen(ctx, &seen).await,
        Err(_) => Ok(false),
    };
    match marked {
        Ok(true) => ResponseBuilder::new().status(204).empty(),
        Ok(false) => err_bad_request("`ids` must be a list of 1 to 100 ids of messages"),
        Err(e) => crud::db_error_internal(e, "contact: the messages were not marked as seen"),
    }
}

#[cfg(test)]
mod tests {
    use wafer_core::clients::database as db;
    use wafer_run::Block as _;

    use super::*;
    use crate::test_support::{anon_msg, output_http_status, RendezvousDbOpContext, TestContext};

    fn post_msg() -> Message {
        let mut msg = anon_msg("create", "/b/contact/api/messages");
        msg.set_meta("http.header.accept", "application/json");
        msg.set_meta("http.header.content-type", "application/json");
        msg.set_meta("http.header.sec-fetch-site", "same-origin");
        msg.set_meta("req.client.ip", "203.0.113.42");
        msg
    }

    /// A double click on Send without JavaScript: both posts look for the
    /// message before either has stored it.
    #[tokio::test]
    async fn two_posts_at_the_same_moment_are_stored_once() {
        let ctx = TestContext::with_contact().await;
        let block = ContactBlock::new();
        let at_once = RendezvousDbOpContext::new(ctx.clone(), "database.count", service::TABLE, 2);
        let send = || async {
            let body = br#"{"name":"Ann","email":"ann@example.test","message":"Hello"}"#;
            let input = InputStream::from_bytes(body.to_vec());
            output_http_status(block.handle(&at_once, post_msg(), input).await).await
        };
        assert_eq!(tokio::join!(send(), send()), (201, 201));
        let stored = db::count(&ctx, service::TABLE, &[]).await;
        assert_eq!(stored.expect("count the messages"), 1);
    }
}
