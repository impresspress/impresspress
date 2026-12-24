//! What a message is, which posts are taken, and the messages that are kept.
//!
//! What a visitor writes is personal. Nothing here logs it, and the types
//! that hold it have no `Debug`, so that nothing else logs it by accident.

use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use wafer_block::db::{Filter, FilterOp, ListOptions, SortField};
use wafer_core::clients::database::{self as db, CapGuard, Record};
use wafer_run::{context::Context, InputStream, Message, OutputStream, WaferError};

use crate::{
    blocks::{
        crud,
        rate_limit::{check_rate_limit, ip_identity, RateLimit, RateLimitOutcome, UserRateLimiter},
    },
    csrf::{request_origin, Origin},
    http::is_media_type,
    util::{json_map, parse_form_body, sha256_hex, validate_email, RecordExt},
};

/// One row per message.
pub const TABLE: &str = "impresspress__contact__messages";

pub const MAX_NAME_CHARS: usize = 100;
pub const MAX_MESSAGE_CHARS: usize = 4_000;

/// The largest body of a post. The longest message fits however it is sent:
/// 4,000 characters of four bytes, each twelve bytes in a plain form
/// (`%F0%9F%98%80`) or as JSON escapes, are 48,000 bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// The field of the plain form that nobody sees, so only a program that fills
/// in everything fills it in. It is not called `website`, which password
/// managers fill in and a form of somebody's own may ask for: a person would
/// be thanked for a message that is not stored.
pub const HIDDEN_FIELD: &str = "leave_empty";

/// What one visitor may send, by network address (category `contact`).
pub const PER_VISITOR: RateLimit = RateLimit {
    max_requests: 3,
    window: Duration::from_secs(3_600),
};

/// What all visitors together may send (category `contact_site`).
pub const PER_SITE: RateLimit = RateLimit {
    max_requests: 100,
    window: Duration::from_secs(3_600),
};

/// How long a stored message stands for the same one sent again.
pub const DOUBLE_WINDOW_SECS: u64 = 86_400;

/// Messages on a page of the list when the request does not say.
const DEFAULT_LIMIT: u32 = 50;
/// The most messages on a page of the list.
const MAX_LIMIT: u32 = 100;

// ---------------------------------------------------------------------------
// A post
// ---------------------------------------------------------------------------

/// A message as a visitor posts it, as JSON or as a form.
#[derive(Default, schemars::JsonSchema)]
pub struct MessageRequest {
    /// The visitor's name, on one line.
    #[schemars(length(min = 1, max = MAX_NAME_CHARS))]
    pub name: String,
    /// The address to answer to.
    #[schemars(email)]
    pub email: String,
    /// What the visitor wrote.
    #[schemars(length(min = 1, max = MAX_MESSAGE_CHARS))]
    pub message: String,
    // Whether the plain form's hidden field was filled in. Not in the schema:
    // the field only catches a program that does not know what it is for.
    #[schemars(skip)]
    trapped: bool,
}

/// One of the three fields, by its name in a post.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    Name,
    Email,
    Message,
}

/// Why a post was not taken.
pub enum Refusal {
    /// The body is larger than [`MAX_BODY_BYTES`].
    TooLarge,
    /// The post does not come from a page of this site.
    FromElsewhere,
    /// These fields do not hold what they should.
    Fields(Vec<Field>),
    /// The answer to a limit that is used up, or to a call that failed.
    Answer(OutputStream),
}

/// Read a post: its size and where it comes from first, then the fields.
///
/// A form and JSON are read by the same rules. A field that is missing or
/// holds no text is empty, so a body nothing can be read from is a message
/// with three empty fields. Any other field is ignored, but for the
/// [`HIDDEN_FIELD`] of a form.
pub async fn read(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<MessageRequest, Refusal> {
    let announced = msg.header("content-length").parse::<usize>();
    if announced.is_ok_and(|size| size > MAX_BODY_BYTES) {
        return Err(Refusal::TooLarge);
    }
    let body = input
        .collect_to_bytes()
        .await
        .map_err(|e| Refusal::Answer(OutputStream::error(e)))?;
    if body.len() > MAX_BODY_BYTES {
        return Err(Refusal::TooLarge);
    }
    // A post that says nothing about its page is refused too: every browser a
    // person fills the form in with does.
    let origin = request_origin(ctx, msg).await.map_err(|e| {
        Refusal::Answer(crud::db_error_internal(
            e,
            "contact: the site's address was not read",
        ))
    })?;
    if origin != Origin::SameOrigin {
        return Err(Refusal::FromElsewhere);
    }

    let content_type = msg.header("content-type");
    let mut fields = fields_of(content_type, &body);
    let mut text = |field: &str| match fields.remove(field) {
        Some(Value::String(text)) => text,
        _ => String::new(),
    };
    Ok(MessageRequest {
        // A name is one line: a tab or a line break pasted into it is a space.
        name: text("name").replace(char::is_control, " "),
        email: text("email"),
        // One character for a line break, which a plain form sends as two;
        // and no U+0000, which PostgreSQL does not store.
        message: text("message")
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\0', ""),
        trapped: is_media_type(content_type, FORM) && !text(HIDDEN_FIELD).trim().is_empty(),
    })
}

/// What a browser's own form is posted as.
const FORM: &str = "application/x-www-form-urlencoded";

/// The fields of a body by name, none when it is neither JSON nor a form.
fn fields_of(content_type: &str, body: &[u8]) -> serde_json::Map<String, Value> {
    if is_media_type(content_type, "application/json") {
        return serde_json::from_slice(body).unwrap_or_default();
    }
    if is_media_type(content_type, FORM) {
        return parse_form_body(body)
            .into_iter()
            .map(|(name, text)| (name, Value::String(text)))
            .collect();
    }
    serde_json::Map::new()
}

impl MessageRequest {
    /// The fields that do not hold what they should.
    fn wrong_fields(&self) -> Vec<Field> {
        let name = self.name.trim();
        let message = self.message.trim();
        let mut wrong = Vec::new();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            wrong.push(Field::Name);
        }
        if validate_email(&self.email).is_err() {
            wrong.push(Field::Email);
        }
        if message.is_empty() || message.chars().count() > MAX_MESSAGE_CHARS {
            wrong.push(Field::Message);
        }
        wrong
    }

    /// The hash two posts of the same message share: whatever the case of
    /// the address, and however the white space in name and message runs.
    fn content_hash(&self) -> String {
        let collapsed = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let same = [
            self.email.trim().to_lowercase(),
            collapsed(&self.name),
            collapsed(&self.message),
        ];
        sha256_hex(same.join("\n").as_bytes())
    }
}

/// Take a message that was read. `Ok` is thanks to the visitor: the message
/// is stored now, was stored within the last day already, or came from a
/// program that filled in the hidden field, which is not told that it did.
///
/// A message that is wrong, trapped or a double is answered before the
/// limits are asked, so it uses up nobody's.
pub async fn take(
    limiter: &UserRateLimiter,
    ctx: &dyn Context,
    msg: &Message,
    typed: &MessageRequest,
) -> Result<(), Refusal> {
    let wrong = typed.wrong_fields();
    if !wrong.is_empty() {
        return Err(Refusal::Fields(wrong));
    }
    if typed.trapped {
        return Ok(());
    }

    let now = chrono::Utc::now();
    let content_hash = typed.content_hash();
    let since = now - chrono::TimeDelta::seconds(DOUBLE_WINDOW_SECS as i64);
    let doubles = vec![
        Filter {
            field: "content_hash".to_string(),
            operator: FilterOp::Equal,
            value: json!(content_hash),
        },
        Filter {
            field: "created_at".to_string(),
            operator: FilterOp::GreaterThan,
            value: json!(since.to_rfc3339()),
        },
    ];
    let failed = |e: WaferError| {
        Refusal::Answer(crud::db_error_internal(
            e,
            "contact: the message was not stored",
        ))
    };
    if db::count(ctx, TABLE, &doubles).await.map_err(failed)? > 0 {
        return Ok(());
    }

    let visitor = ip_identity(msg);
    for (identity, category, limit) in [
        (visitor.as_str(), "contact", PER_VISITOR),
        ("site", "contact_site", PER_SITE),
    ] {
        if let RateLimitOutcome::Limited(answer) =
            check_rate_limit(limiter, ctx, identity, category, limit).await
        {
            return Err(Refusal::Answer(answer));
        }
    }

    let now = now.to_rfc3339();
    let row = json_map(json!({
        "name": typed.name.trim(),
        "email": typed.email.trim(),
        "message": typed.message.trim(),
        "content_hash": content_hash,
        "created_at": now,
        "updated_at": now,
    }));
    // Two clicks on Send can reach the store at the same moment, each before
    // the other's row is there to be found above. The guard stores one of
    // them, and refuses the other without an error.
    let once = [CapGuard::CountBelow {
        filters: doubles,
        cap: 1,
    }];
    db::insert_guarded(ctx, TABLE, row, &once)
        .await
        .map_err(failed)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The messages
// ---------------------------------------------------------------------------

/// Which messages to list.
#[derive(schemars::JsonSchema)]
pub struct ListQuery {
    /// The most messages to return.
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = MAX_LIMIT))]
    pub limit: u32,
    /// How many of the newest messages to leave out.
    #[serde(default)]
    pub offset: u32,
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT
}

impl ListQuery {
    /// The query of `msg`. A number outside the range is brought into it, and
    /// what is no number is left out.
    pub fn from_message(msg: &Message) -> Self {
        Self {
            limit: msg
                .query("limit")
                .parse()
                .unwrap_or(DEFAULT_LIMIT)
                .clamp(1, MAX_LIMIT),
            offset: msg.query("offset").parse().unwrap_or_default(),
        }
    }
}

/// A message as a visitor sent it.
#[derive(Serialize, schemars::JsonSchema)]
pub struct MessageView {
    /// The message's id.
    pub id: String,
    /// The visitor's name.
    pub name: String,
    /// The address to answer to.
    pub email: String,
    /// What the visitor wrote.
    pub message: String,
    /// When the message was sent (RFC 3339).
    pub created_at: String,
}

impl MessageView {
    fn from_record(record: &Record) -> Self {
        Self {
            id: record.id.clone(),
            name: record.str_field("name").to_string(),
            email: record.str_field("email").to_string(),
            message: record.str_field("message").to_string(),
            created_at: record.str_field("created_at").to_string(),
        }
    }
}

/// A page of messages.
#[derive(Serialize, schemars::JsonSchema)]
pub struct MessageList {
    /// The messages, newest first.
    pub messages: Vec<MessageView>,
    /// How many messages there are on all pages.
    pub total: i64,
}

/// The messages `query` asks for, newest first.
pub async fn list(ctx: &dyn Context, query: &ListQuery) -> Result<MessageList, WaferError> {
    let page = db::list(
        ctx,
        TABLE,
        &ListOptions {
            sort: vec![SortField {
                field: "created_at".to_string(),
                desc: true,
            }],
            limit: Some(query.limit),
            offset: i64::from(query.offset),
            ..Default::default()
        },
    )
    .await?;
    Ok(MessageList {
        messages: page.records.iter().map(MessageView::from_record).collect(),
        total: page.total_count,
    })
}
