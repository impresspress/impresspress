//! What a message is, which posts are taken, and the messages that are kept.
//!
//! What a visitor writes is personal. Nothing here logs it, and the types
//! that hold it have no `Debug`, so that nothing else logs it by accident.

use std::time::Duration;

use chrono::{DateTime, Datelike, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wafer_block::{
    db::{Filter, FilterOp, FilterTree, ListOptions, SortField},
    wire::database::InsertGuardedResponse,
};
use wafer_core::clients::database::{self as db, CapGuard, Record};
use wafer_run::{context::Context, InputStream, Message, OutputStream, WaferError};

use crate::{
    blocks::{
        crud,
        form_trap::{self, HIDDEN_FIELD},
        rate_limit::{check_rate_limit, ip_identity, RateLimit, RateLimitOutcome, UserRateLimiter},
    },
    csrf::{request_origin, Origin},
    http::is_media_type,
    util::{at_most, json_map, parse_form_body, sha256_hex, validate_email, RecordExt},
};

/// One row per message.
pub const TABLE: &str = "impresspress__contact__messages";

pub const MAX_NAME_CHARS: usize = 100;
pub const MAX_MESSAGE_CHARS: usize = 4_000;

/// The largest body of a post. The longest message fits however it is sent:
/// 4,000 characters of four bytes, each twelve bytes in a plain form
/// (`%F0%9F%98%80`) or as JSON escapes, are 48,000 bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// The most messages of one import.
pub const MAX_IMPORT: usize = 100;

/// The largest body of an import: as many messages, each as large as a post.
pub const MAX_IMPORT_BYTES: usize = MAX_IMPORT * MAX_BODY_BYTES;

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

/// The `seen_at` of a message that never was new.
const NEVER_NEW: &str = "";

/// How far the clock of a site whose messages are taken in may be ahead.
const FAST_CLOCK: TimeDelta = TimeDelta::minutes(5);

/// Messages on a page of the list when the request does not say.
const DEFAULT_LIMIT: u32 = 50;
/// The most messages on a page of the list.
pub const MAX_LIMIT: u32 = 100;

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

/// One of the three fields.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Email,
    Message,
}

impl Field {
    /// What it is called in a post.
    pub fn name(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Email => "email",
            Self::Message => "message",
        }
    }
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
    let body = body_of(msg, input, MAX_BODY_BYTES)
        .await
        .map_err(|e| Refusal::Answer(OutputStream::error(e)))?
        .ok_or(Refusal::TooLarge)?;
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
    let mut typed = MessageRequest::typed(&text("name"), text("email"), &text("message"));
    typed.trapped =
        is_media_type(content_type, FORM) && form_trap::is_filled_in(&text(HIDDEN_FIELD));
    Ok(typed)
}

/// The body of `msg`, or `None` when it has more than `most` bytes.
async fn body_of(
    msg: &Message,
    input: InputStream,
    most: usize,
) -> Result<Option<Vec<u8>>, WaferError> {
    let announced = msg.header("content-length").parse().unwrap_or(0);
    at_most(most, announced, input).await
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
    /// The three fields, as they are kept.
    fn typed(name: &str, email: String, message: &str) -> Self {
        Self {
            // A name is one line: a tab or a line break pasted into it is a
            // space.
            name: name.replace(char::is_control, " "),
            email,
            // One character for a line break, which a plain form sends as two;
            // and no U+0000, which PostgreSQL does not store.
            message: message
                .replace("\r\n", "\n")
                .replace('\r', "\n")
                .replace('\0', ""),
            trapped: false,
        }
    }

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

    let now = Utc::now();
    let content_hash = typed.content_hash();
    let since = now - TimeDelta::seconds(DOUBLE_WINDOW_SECS as i64);
    let doubles = vec![
        filter("content_hash", FilterOp::Equal, &content_hash),
        filter("created_at", FilterOp::GreaterThan, &since.to_rfc3339()),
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

    // Two clicks on Send can reach the store at the same moment, each before
    // the other's row is there to be found above.
    store(ctx, typed, &content_hash, &now.to_rfc3339(), None, doubles)
        .await
        .map_err(failed)?;
    Ok(())
}

fn filter(field: &str, operator: FilterOp, value: &str) -> Filter {
    Filter {
        field: field.to_string(),
        operator,
        value: json!(value),
    }
}

/// Store a message that was sent at `created_at`, unless there is one that
/// `doubles` finds. Whether it was stored. Without `seen_at` it is new.
async fn store(
    ctx: &dyn Context,
    typed: &MessageRequest,
    content_hash: &str,
    created_at: &str,
    seen_at: Option<&str>,
    doubles: Vec<Filter>,
) -> Result<bool, WaferError> {
    let row = json_map(json!({
        "name": typed.name.trim(),
        "email": typed.email.trim(),
        "message": typed.message.trim(),
        "content_hash": content_hash,
        "seen_at": seen_at,
        "created_at": created_at,
        "updated_at": created_at,
    }));
    let once = [CapGuard::CountBelow {
        filters: doubles,
        cap: 1,
    }];
    let stored = db::insert_guarded(ctx, TABLE, row, &once).await?;
    Ok(matches!(stored, InsertGuardedResponse::Inserted { .. }))
}

// ---------------------------------------------------------------------------
// Messages from another site
// ---------------------------------------------------------------------------

/// Messages that another site took, to keep here too.
#[derive(Deserialize, schemars::JsonSchema)]
pub struct ImportRequest {
    /// The messages, in any order.
    #[schemars(length(min = 1, max = MAX_IMPORT))]
    pub messages: Vec<ImportedMessage>,
}

/// A message as the other site lists it. Its id stays there.
#[derive(Deserialize, schemars::JsonSchema)]
pub struct ImportedMessage {
    /// The visitor's name, on one line.
    #[schemars(length(min = 1, max = MAX_NAME_CHARS))]
    pub name: String,
    /// The address to answer to.
    #[schemars(email)]
    pub email: String,
    /// What the visitor wrote.
    #[schemars(length(min = 1, max = MAX_MESSAGE_CHARS))]
    pub message: String,
    /// When the message was sent (RFC 3339), at most five minutes from now.
    pub created_at: String,
}

/// What became of the messages of an import.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Imported {
    /// How many were stored.
    pub stored: usize,
    /// How many were here already, with the same text and time.
    pub known: usize,
}

/// The messages of an import that break a rule.
#[derive(Deserialize, Serialize)]
pub struct WrongMessages {
    pub wrong: Vec<WrongMessage>,
}

/// One of them.
#[derive(Deserialize, Serialize)]
pub struct WrongMessage {
    /// Its place in the list, from 0.
    pub index: usize,
    /// The names of the fields that do not hold what they should.
    pub fields: Vec<String>,
}

/// Why nothing of an import was stored.
pub enum NotImported {
    /// The body is larger than [`MAX_IMPORT_BYTES`].
    TooLarge,
    /// The body is not an [`ImportRequest`] with 1 to [`MAX_IMPORT`] messages.
    NotUnderstood,
    Wrong(WrongMessages),
}

/// Take in the messages of `input`. All of them are judged before the first is
/// stored, by the rules for a post; what limits a visitor does not count here.
///
/// A message that is here already is left alone, so an import that stopped
/// half-way is finished by the same one again.
pub async fn import(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<Result<Imported, NotImported>, WaferError> {
    let Some(body) = body_of(msg, input, MAX_IMPORT_BYTES).await? else {
        return Ok(Err(NotImported::TooLarge));
    };
    let messages = match serde_json::from_slice::<ImportRequest>(&body) {
        Ok(sent) if (1..=MAX_IMPORT).contains(&sent.messages.len()) => sent.messages,
        // The parser's error can quote what a visitor wrote.
        _ => return Ok(Err(NotImported::NotUnderstood)),
    };
    let now = Utc::now();
    let mut judged = Vec::with_capacity(messages.len());
    let mut wrong = Vec::new();
    for (index, sent) in messages.into_iter().enumerate() {
        let created_at = stored_time(&sent.created_at, now);
        let typed = MessageRequest::typed(&sent.name, sent.email, &sent.message);
        let fields = typed.wrong_fields().into_iter().map(Field::name);
        let wrong_time = created_at.is_none().then_some("created_at");
        let fields: Vec<_> = fields.chain(wrong_time).map(String::from).collect();
        if !fields.is_empty() {
            wrong.push(WrongMessage { index, fields });
        }
        judged.extend(created_at.map(|created_at| (typed, created_at)));
    }
    if !wrong.is_empty() {
        return Ok(Err(NotImported::Wrong(WrongMessages { wrong })));
    }

    let mut imported = Imported {
        stored: 0,
        known: 0,
    };
    for (typed, created_at) in &judged {
        let content_hash = typed.content_hash();
        let same = vec![
            filter("content_hash", FilterOp::Equal, &content_hash),
            filter("created_at", FilterOp::Equal, created_at),
        ];
        if store(ctx, typed, &content_hash, created_at, Some(NEVER_NEW), same).await? {
            imported.stored += 1;
        } else {
            imported.known += 1;
        }
    }
    Ok(Ok(imported))
}

/// `time` in the form that every row has, which the list is sorted by. `None`
/// when it is no time, or one that is too far ahead of `now`.
fn stored_time(time: &str, now: DateTime<Utc>) -> Option<String> {
    let time = DateTime::parse_from_rfc3339(time).ok()?.to_utc();
    // A year before 0 is written with a sign, and would be sorted wrongly.
    (time <= now + FAST_CLOCK && time.year() >= 0).then(|| time.to_rfc3339())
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
    /// Only what follows a message in the list: its `created_at`, and its id in
    /// `before_id`. Unlike an offset this leaves nothing out and repeats
    /// nothing when messages come in or are deleted meanwhile.
    #[serde(default)]
    pub before: String,
    /// See `before`.
    #[serde(default)]
    pub before_id: String,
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
            before: msg.query("before").to_string(),
            before_id: msg.query("before_id").to_string(),
        }
    }

    /// The messages that follow the one it names, or all.
    fn place(&self) -> Vec<FilterTree> {
        if self.before.is_empty() {
            return Vec::new();
        }
        let sent = |operator| FilterTree::Leaf(filter("created_at", operator, &self.before));
        let id = filter("id", FilterOp::LessThan, &self.before_id);
        vec![
            // It says nothing more than the next one, but an index can serve it.
            sent(FilterOp::LessEqual),
            FilterTree::Any(vec![sent(FilterOp::LessThan), FilterTree::Leaf(id)]),
        ]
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
    /// When it was marked as seen (RFC 3339), and `null` while it is new. Empty
    /// for one that never was new, such as one of another site.
    pub seen_at: Option<String>,
}

impl MessageView {
    fn from_record(record: &Record) -> Self {
        Self {
            id: record.id.clone(),
            name: record.str_field("name").to_string(),
            email: record.str_field("email").to_string(),
            message: record.str_field("message").to_string(),
            created_at: record.str_field("created_at").to_string(),
            seen_at: record.data["seen_at"].as_str().map(String::from),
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
    /// When this was read (RFC 3339). A message with a later `seen_at` was new
    /// then.
    pub listed_at: String,
}

/// The messages `query` asks for, newest first.
pub async fn list(ctx: &dyn Context, query: &ListQuery) -> Result<MessageList, WaferError> {
    let listed_at = Utc::now().to_rfc3339();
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
            filter_tree: Some(query.place()),
            skip_count: true,
            ..Default::default()
        },
    )
    .await?;
    Ok(MessageList {
        messages: page.records.iter().map(MessageView::from_record).collect(),
        total: db::count(ctx, TABLE, &[]).await?,
        listed_at,
    })
}

/// What became of a deletion.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Deleted {
    /// Whether the message was there until now.
    pub deleted: bool,
    /// How many messages there are after it.
    pub total: i64,
}

/// Delete the message `id`. One that is not there is no error: somebody else
/// deleted it, or the same person, who did not get the answer.
pub async fn delete(ctx: &dyn Context, id: &str) -> Result<Deleted, WaferError> {
    let this = vec![filter("id", FilterOp::Equal, id)];
    Ok(Deleted {
        deleted: db::delete_by_filters_count(ctx, TABLE, this).await? > 0,
        total: db::count(ctx, TABLE, &[]).await?,
    })
}

// ---------------------------------------------------------------------------
// New ones
// ---------------------------------------------------------------------------

/// How many messages are new.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
pub struct NewMessages {
    /// Those that came in with the form and were not marked as seen.
    pub new: i64,
}

fn is_new() -> Filter {
    Filter {
        field: "seen_at".to_string(),
        operator: FilterOp::IsNull,
        value: Value::Null,
    }
}

pub async fn count_new(ctx: &dyn Context) -> Result<NewMessages, WaferError> {
    let new = db::count(ctx, TABLE, &[is_new()]).await?;
    Ok(NewMessages { new })
}

/// Which messages somebody has seen.
#[derive(Deserialize, schemars::JsonSchema)]
pub struct SeenRequest {
    /// Their ids. All others stay as they are.
    #[schemars(length(min = 1, max = MAX_LIMIT))]
    pub ids: Vec<String>,
}

/// Mark the messages of `seen`. One that is marked already keeps its time, and
/// one that is not there any more is left out. `false` when it names none, or
/// more than a page of the list holds.
pub async fn mark_seen(ctx: &dyn Context, seen: &SeenRequest) -> Result<bool, WaferError> {
    if !(1..=MAX_LIMIT as usize).contains(&seen.ids.len()) {
        return Ok(false);
    }
    let these = Filter {
        field: "id".to_string(),
        operator: FilterOp::In,
        value: json!(seen.ids),
    };
    let shown = vec![is_new(), these];
    let mark = json_map(json!({ "seen_at": Utc::now().to_rfc3339() }));
    db::update_by_filters(ctx, TABLE, shown, mark).await?;
    Ok(true)
}
