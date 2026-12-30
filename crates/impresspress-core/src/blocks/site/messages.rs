//! The messages of the contact form, for the site's owner.
//!
//! They are the contact block's, and nobody else touches its table: this asks
//! that block for two things, its list and to take messages in. Whoever gets
//! here has a session ([`super::guard`]).

use serde_json::json;
use wafer_block::http_codec::collect_http_response;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::owner::refused;
use crate::{
    blocks::contact::{service::WrongMessage, ContactBlock, IMPORT},
    http::ResponseBuilder,
    pages_site::CONTACT_FORM_MESSAGES,
    util::block_request,
};

/// `GET /b/site/api/messages`: as the contact block lists them, with the same
/// `limit` and `offset`.
pub(super) async fn list(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let mut ask = block_request("retrieve", "GET", CONTACT_FORM_MESSAGES, msg);
    for name in ["limit", "offset"] {
        ask.set_meta(format!("req.query.{name}"), msg.query(name));
    }
    ctx.call_block(ContactBlock::BLOCK_NAME, ask, InputStream::empty())
        .await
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
        400 => match serde_json::from_slice::<WrongMessage>(&answer.body) {
            Ok(WrongMessage { index, fields }) => ResponseBuilder::new()
                .status(400)
                .json(&json!({ "error": "wrong_message", "index": index, "fields": fields })),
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
