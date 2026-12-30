//! The messages of the contact form, for the site's owner.
//!
//! They are the contact block's, and nobody else touches its table: this asks
//! that block for two things, its list and to take messages in. Whoever gets
//! here has a session ([`super::guard`]).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::json;
use wafer_block::http_codec::collect_http_response;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::owner::refused;
use crate::{
    blocks::contact::{
        service::{WrongMessages, MAX_LIMIT},
        ContactBlock, IMPORT,
    },
    http::ResponseBuilder,
    pages_site::CONTACT_FORM_MESSAGES,
    util::block_request,
};

/// `GET /b/site/api/messages`: as the contact block lists them, with the same
/// `limit` and `offset`.
pub(super) async fn list(ctx: &dyn Context, msg: &Message) -> OutputStream {
    ask_for(ctx, msg, msg.query("limit"), msg.query("offset")).await
}

async fn ask_for(ctx: &dyn Context, msg: &Message, limit: &str, offset: &str) -> OutputStream {
    let mut ask = block_request("retrieve", "GET", CONTACT_FORM_MESSAGES, msg);
    ask.set_meta("req.query.limit", limit);
    ask.set_meta("req.query.offset", offset);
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
    total: usize,
}

/// Every message, newest first. `msg` is the owner's request.
pub(super) async fn all(ctx: &dyn Context, msg: &Message) -> Result<Vec<Kept>, WaferError> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    let mut offset = 0;
    loop {
        let limit = MAX_LIMIT.to_string();
        let answer = ask_for(ctx, msg, &limit, &offset.to_string()).await;
        let answer = collect_http_response(answer).await;
        let page = match answer.status {
            200 => serde_json::from_slice::<Page>(&answer.body).ok(),
            _ => None,
        };
        // Neither the parser's error nor the body: both can hold a message.
        let page = page.ok_or_else(|| {
            let why = format!("the contact block listed no messages: {}", answer.status);
            WaferError::new(ErrorCode::Internal, why)
        })?;
        offset += page.messages.len();
        let is_last = page.messages.is_empty() || offset >= page.total;
        // One that comes in meanwhile moves the others a place down, and the
        // next page begins with some that were on this one.
        let new = page.messages.into_iter();
        all.extend(new.filter(|it| seen.insert(it.id.clone())));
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
        status => {
            return Err(WaferError::new(
                ErrorCode::Internal,
                format!("the contact block answered {status}"),
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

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
    struct Busy(ContactBlock);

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
            let offset: usize = msg.query("offset").parse().expect("a number");
            let page = collect_http_response(self.0.handle(ctx, msg, input).await).await;
            let next = 500 + offset;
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
            Arc::new(Busy(ContactBlock::new())),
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
