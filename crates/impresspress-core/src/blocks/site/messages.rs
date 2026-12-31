//! The messages of the contact form, for the site's owner.
//!
//! They are the contact block's, and nobody else touches its table: this asks
//! that block for its list and how many are new, and to take messages in, mark
//! them as seen and delete one. Whoever gets here has a session
//! ([`super::guard`]).

use serde::{Deserialize, Serialize};
use serde_json::json;
use wafer_block::http_codec::collect_http_response;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::owner::refused;
use crate::{
    blocks::contact::{
        service::{NewMessages, WrongMessages, MAX_LIMIT},
        ContactBlock, IMPORT, NEW, SEEN,
    },
    http::ResponseBuilder,
    pages_site::CONTACT_FORM_MESSAGES,
    util::{block_request, url_path_encode},
};

/// `GET /b/site/api/messages`: as the contact block lists them, with the same
/// query.
pub(super) async fn list(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let query = ["limit", "offset", "before", "before_id"].map(|name| (name, msg.query(name)));
    ask_for(ctx, msg, &query).await
}

async fn ask_for(ctx: &dyn Context, msg: &Message, query: &[(&str, &str)]) -> OutputStream {
    let mut ask = block_request("retrieve", "GET", CONTACT_FORM_MESSAGES, msg);
    for (name, value) in query {
        ask.set_meta(format!("req.query.{name}"), *value);
    }
    ctx.call_block(ContactBlock::BLOCK_NAME, ask, InputStream::empty())
        .await
}

/// A message as a download has it, which is as [`take_in`] takes it. It is
/// personal, and so it has no `Debug`.
#[derive(Deserialize, Serialize)]
pub(super) struct Kept {
    #[serde(skip_serializing)]
    id: String,
    name: String,
    email: String,
    message: String,
    created_at: String,
}

#[derive(Deserialize)]
struct Page {
    messages: Vec<Kept>,
}

/// Every message, newest first. `msg` is the owner's request.
pub(super) async fn all(ctx: &dyn Context, msg: &Message) -> Result<Vec<Kept>, WaferError> {
    let limit = MAX_LIMIT.to_string();
    let mut all: Vec<Kept> = Vec::new();
    loop {
        let mut query = vec![("limit", limit.as_str())];
        if let Some(last) = all.last() {
            query.extend([("before", &*last.created_at), ("before_id", &*last.id)]);
        }
        let answer = ask_for(ctx, msg, &query).await;
        let answer = collect_http_response(answer).await;
        let page = match answer.status {
            200 => serde_json::from_slice::<Page>(&answer.body).ok(),
            _ => None,
        };
        // Neither the parser's error nor the body: both can hold a message.
        let page = page.ok_or_else(|| unexpected(answer.status))?;
        let is_last = page.messages.len() < MAX_LIMIT as usize;
        all.extend(page.messages);
        if is_last {
            return Ok(all);
        }
    }
}

/// `POST /b/site/api/messages`: as the contact block takes them in. A refusal
/// is one of the page's words.
pub(super) async fn take_in(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let mut ask = block_request("create", "POST", IMPORT, msg);
    for name in ["content-type", "content-length"] {
        ask.set_meta(format!("http.header.{name}"), msg.header(name));
    }
    let answer = ctx.call_block(ContactBlock::BLOCK_NAME, ask, input).await;
    let answer = collect_http_response(answer).await;
    Ok(match answer.status {
        200 => ResponseBuilder::new().body(answer.body, "application/json"),
        400 => match serde_json::from_slice::<WrongMessages>(&answer.body) {
            Ok(WrongMessages { wrong }) => ResponseBuilder::new()
                .status(400)
                .json(&json!({ "error": "wrong_messages", "wrong": wrong })),
            Err(_) => refused(400, "not_understood"),
        },
        413 => refused(413, "too_large"),
        415 => refused(415, "not_json"),
        status => return Err(unexpected(status)),
    })
}

/// How many messages are new.
pub(super) async fn count_new(ctx: &dyn Context, msg: &Message) -> Result<i64, WaferError> {
    let ask = block_request("retrieve", "GET", NEW, msg);
    let answer = ctx
        .call_block(ContactBlock::BLOCK_NAME, ask, InputStream::empty())
        .await;
    let answer = collect_http_response(answer).await;
    match serde_json::from_slice::<NewMessages>(&answer.body) {
        Ok(counted) if answer.status == 200 => Ok(counted.new),
        _ => Err(unexpected(answer.status)),
    }
}

/// `POST /b/site/api/seen`: the page has shown the messages with these
/// `ids`.
pub(super) async fn mark_seen(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let mut ask = block_request("create", "POST", SEEN, msg);
    ask.set_meta("http.header.content-type", msg.header("content-type"));
    let answer = ctx.call_block(ContactBlock::BLOCK_NAME, ask, input).await;
    match collect_http_response(answer).await.status {
        204 => Ok(ResponseBuilder::new().status(204).empty()),
        400 => Ok(refused(400, "not_understood")),
        415 => Ok(refused(415, "not_json")),
        status => Err(unexpected(status)),
    }
}

/// `DELETE /b/site/api/messages/{id}`: also when it is not there any more.
pub(super) async fn delete(ctx: &dyn Context, msg: &Message) -> Result<OutputStream, WaferError> {
    let id = url_path_encode(msg.var("id"));
    let address = format!("{CONTACT_FORM_MESSAGES}/{id}");
    let ask = block_request("delete", "DELETE", &address, msg);
    let answer = ctx
        .call_block(ContactBlock::BLOCK_NAME, ask, InputStream::empty())
        .await;
    let answer = collect_http_response(answer).await;
    match answer.status {
        200 => Ok(ResponseBuilder::new().body(answer.body, "application/json")),
        status => Err(unexpected(status)),
    }
}

/// The contact block answered what it should not. Its answer goes nowhere: it
/// can hold a message.
fn unexpected(status: u16) -> WaferError {
    WaferError::new(
        ErrorCode::Internal,
        format!("the contact block answered {status}"),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use wafer_run::{Block, BlockInfo};

    use super::*;
    use crate::{blocks::contact::service, test_support::TestContext};

    /// Take in messages with these numbers. The higher it is, the newer.
    async fn write(ctx: &dyn Context, numbers: std::ops::Range<usize>) {
        let messages: Vec<_> = numbers
            .map(|n| {
                json!({
                    "name": "Ann",
                    "email": "ann@example.test",
                    "message": format!("Text {n}"),
                    "created_at": format!("2026-05-01T{:02}:{:02}:00Z", n / 60, n % 60),
                })
            })
            .collect();
        let body = json!({ "messages": messages }).to_string().into_bytes();
        let msg = Message::new("http.request");
        let stored = service::import(ctx, &msg, InputStream::from_bytes(body)).await;
        let stored = stored.expect("the database works");
        assert!(stored.is_ok(), "the messages are good");
    }

    /// The contact block of a site where a visitor writes after each page of the
    /// list.
    struct Busy(ContactBlock, AtomicUsize);

    #[wafer_block::wafer_async_trait]
    impl Block for Busy {
        fn info(&self) -> BlockInfo {
            self.0.info()
        }

        async fn handle(
            &self,
            ctx: &dyn Context,
            msg: Message,
            input: InputStream,
        ) -> OutputStream {
            let page = collect_http_response(self.0.handle(ctx, msg, input).await).await;
            let next = self.1.fetch_add(1, Ordering::Relaxed);
            write(ctx, next..next + 1).await;
            ResponseBuilder::new().body(page.body, "application/json")
        }
    }

    #[tokio::test]
    async fn a_message_that_comes_in_meanwhile_doubles_no_other() {
        let mut ctx = TestContext::with_site().await;
        write(&ctx.clone().running_as(ContactBlock::BLOCK_NAME), 0..100).await;
        write(&ctx.clone().running_as(ContactBlock::BLOCK_NAME), 100..150).await;
        ctx.register_block(
            ContactBlock::BLOCK_NAME,
            Arc::new(Busy(ContactBlock::new(), AtomicUsize::new(500))),
        );
        let all = all(&ctx, &Message::new("http.request")).await;
        let all = all.map_err(|e| e.to_string());
        let texts: Vec<_> = all
            .expect("a list")
            .into_iter()
            .map(|it| it.message)
            .collect();
        let expected: Vec<_> = (0..150).rev().map(|n| format!("Text {n}")).collect();
        assert_eq!(texts, expected);
    }
}
