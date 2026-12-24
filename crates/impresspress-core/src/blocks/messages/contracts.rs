//! The wire types of the `/b/messages/api/*` JSON surface: its request
//! bodies, and what it answers with ([`RecordView`], [`RecordListView`]).
//!
//! [`CreateContextRequest`] / [`AddEntryRequest`] promote the private,
//! in-function `Body` structs `rest::create_context` / `rest::add_entry`
//! already deserialized into — they were already real deserialize targets,
//! just not named or reachable from `mod.rs`, so the schema next to the
//! endpoint declaration had to be hand-written independently. Same field
//! list, same `#[serde(...)]` attributes, so `.input::<T>()` describes
//! exactly what these handlers already accepted.
//!
//! [`UpdateContextRequest`] is the one genuine "write the struct" fix:
//! `rest::update_context` used to deserialize the body into
//! `HashMap<String, serde_json::Value>` and `service::update_context` then
//! walked a `let allowed = ["status", "title", "metadata"]` array to pick
//! out the only three keys it would ever apply. The struct below replaces
//! both the ad hoc map and the string-keyed whitelist — there is no fourth
//! field left to whitelist against, the type says what used to be an
//! enforced-at-runtime convention. Any other key in the request body is
//! still silently ignored (serde's default behaviour for an unrecognized
//! field, same as the whitelist loop's `.get(*key)` was), so this is
//! behaviour-preserving.
//!
//! The query and path parameters stay hand-written in `mod.rs` — see the
//! comment there for why.

use serde::{de::Error, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use wafer_core::clients::database::{Record, RecordList};

/// What an entry *is*: the `kind` column of `impresspress__messages__entries`.
///
/// The four values the block has always documented (`contracts.rs`'s old
/// `"Entry kind: message, artifact, notification, status."`, the composer's
/// four `<option>`s and the `?kind=` filter's description), now spelled
/// once. The column is `TEXT NOT NULL DEFAULT 'message'`
/// (`migrations/001_messages_schema.sqlite.sql`), which is why
/// [`EntryKind::message`] is the serde default too: an omitted `kind`
/// stored `"message"` before this type existed and stores it still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Message,
    Artifact,
    Notification,
    Status,
}

impl EntryKind {
    /// The `kind` an entry gets when the request body omits one — the same
    /// value the column's own `DEFAULT` clause supplies.
    pub const fn message() -> Self {
        Self::Message
    }
}

/// Who produced an entry: the `role` column of
/// `impresspress__messages__entries`.
///
/// **This type is B20.** The block documented four spellings of three roles
/// — its composer offered `agent`, `blocks::llm` wrote `assistant` — and
/// nothing reconciled them, so `llm::routes::chat::role_from_str` mapped
/// every value it did not recognise (`agent` included) onto
/// `ChatRole::User`. An agent's own turn was replayed to the model as the
/// user's next instruction. There is now one type, `blocks::llm` matches it
/// exhaustively, and a variant added here cannot silently become a user
/// turn: the match stops compiling instead.
///
/// `assistant` is the canonical spelling because it is what `blocks::llm`
/// has been storing and what `wafer_core::clients::llm::ChatRole` already
/// names. `agent` survives as a deserialisation alias, so both the rows
/// already in the table and any client still sending it keep working — they
/// are simply read, and re-published, as `assistant`. No stored row is
/// rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryRole {
    User,
    #[serde(alias = "agent")]
    Assistant,
    System,
}

impl EntryRole {
    /// The `role` an entry gets when the request body omits one.
    ///
    /// The column's `DEFAULT` is `''`, and an empty role is invisible to the
    /// model: `llm::routes::chat::history_to_messages` drops every entry
    /// whose role does not parse. So the block's own default silently
    /// excluded the entry from the conversation it was posted into. An
    /// omitted role now stores `user`, which is what a body carrying only
    /// `content` has always meant.
    pub const fn user() -> Self {
        Self::User
    }
}

/// `POST /b/messages/api/contexts` request body.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CreateContextRequest {
    /// Context type: conversation, task, notification, etc.
    #[serde(rename = "type")]
    pub context_type: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub sender_id: String,
    #[serde(default)]
    pub recipient_id: String,
    /// Parent context ID for sub-tasks/threads.
    pub parent_id: Option<String>,
    /// Any JSON, with at most 64 lists and objects in one another. `null`
    /// counts as not given, and stores `{}`.
    #[serde(default, deserialize_with = "metadata_within_limit")]
    pub metadata: Option<Value>,
}

// See the module doc for why this replaced a `HashMap<String, Value>` plus a
// runtime whitelist.
/// `PATCH /b/messages/api/contexts/{id}` request body. Every field is
/// optional and only the ones present are applied.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UpdateContextRequest {
    pub status: Option<String>,
    pub title: Option<String>,
    /// Any JSON, with at most 64 lists and objects in one another. `null`
    /// counts as not given, and changes nothing.
    #[serde(default, deserialize_with = "metadata_within_limit")]
    pub metadata: Option<Value>,
}

/// `POST /b/messages/api/contexts/{id}/entries` request body.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AddEntryRequest {
    /// What this entry is.
    #[serde(default = "EntryKind::message")]
    pub kind: EntryKind,
    /// Who produced it. `agent` is accepted as an alias of `assistant` and
    /// is stored as `assistant`.
    #[serde(default = "EntryRole::user")]
    pub role: EntryRole,
    #[serde(default)]
    pub sender_id: String,
    #[serde(default)]
    pub content: String,
    /// MIME type of `content`. Defaults to `text/plain` when omitted or
    /// explicitly `null`.
    // The explicit `#[serde(default = ..)]` (rather than relying on
    // `Option<T>`'s automatic missing-key handling, as `metadata` below
    // does) exists purely so schemars can surface a `default` in the schema
    // — matching `service::add_entry`'s real `content_type.unwrap_or(..)`
    // fallback, which runs identically whether this field ends up `None`
    // (key missing) or `Some("text/plain")` (key missing, default applied).
    #[serde(default = "default_content_type")]
    pub content_type: Option<String>,
    /// Any JSON, with at most 64 lists and objects in one another. `null`
    /// counts as not given, and stores `{}`.
    #[serde(default, deserialize_with = "metadata_within_limit")]
    pub metadata: Option<Value>,
}

fn default_content_type() -> Option<String> {
    Some("text/plain".to_string())
}

/// A context or an entry: its `id`, and its fields under `data`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecordView {
    pub id: String,
    pub data: RecordFields,
}

/// The fields of a context or of an entry.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecordFields {
    /// The JSON that was sent, or `{}`. What an earlier version stored is the
    /// JSON that its text stands for, or that text.
    pub metadata: Value,
    // Every other column, as the row has it.
    #[serde(flatten)]
    pub others: Map<String, Value>,
}

impl RecordView {
    pub fn from_record(record: Record) -> Self {
        let mut others: Map<String, Value> = record.data.into_iter().collect();
        let metadata = metadata_from_text(others.remove("metadata").unwrap_or_default());
        Self {
            id: record.id,
            data: RecordFields { metadata, others },
        }
    }
}

/// One page of contexts or of entries: its `records`, its `page` and
/// `page_size`, and `total_count` across all pages.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RecordListView {
    pub records: Vec<RecordView>,
    pub total_count: i64,
    pub page: i64,
    pub page_size: i64,
}

impl RecordListView {
    pub fn from_record_list(list: RecordList) -> Self {
        Self {
            records: list
                .records
                .into_iter()
                .map(RecordView::from_record)
                .collect(),
            total_count: list.total_count,
            page: list.page,
            page_size: list.page_size,
        }
    }
}

/// How many lists and objects a `metadata` may have in one another; the
/// descriptions of the three requests that take one say the number. An answer
/// holds it a few levels below its own top, and serde_json, with which the LLM
/// block reads the answers, takes no more than 127 levels in all.
const MAX_METADATA_DEPTH: usize = 64;

/// How many lists and objects `value` has in one another.
fn depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
        Value::Object(fields) => 1 + fields.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// Reads the `metadata` of a request, and refuses one that is deeper than
/// [`MAX_METADATA_DEPTH`].
fn metadata_within_limit<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    let metadata = Option::<Value>::deserialize(deserializer)?;
    if metadata
        .as_ref()
        .is_some_and(|value| depth(value) > MAX_METADATA_DEPTH)
    {
        return Err(D::Error::custom(format!(
            "`metadata` can have at most {MAX_METADATA_DEPTH} lists and objects in one another"
        )));
    }
    Ok(metadata)
}

/// What the `metadata` column stores for `metadata`: its JSON text, which
/// [`metadata_from_text`] reads. The column is `TEXT`, so a value bound as it
/// is would come back as another one: a string without its quotes, and on D1
/// `7.0` for the number 7.
pub(super) fn metadata_to_text(metadata: &Value) -> Value {
    Value::String(metadata.to_string())
}

/// The value that `stored` in the `metadata` column stands for.
fn metadata_from_text(stored: Value) -> Value {
    match stored {
        // A string from before December 2026 has no quotes in its row, so one
        // that is no JSON stands for itself. Nothing tells the others, nor a
        // `true` stored as 1, from the JSON they look like. A row from then can
        // be deeper than the limit, too, and is answered as its text.
        Value::String(text) => match serde_json::from_str(&text) {
            Ok(metadata) if depth(&metadata) <= MAX_METADATA_DEPTH => metadata,
            _ => Value::String(text),
        },
        other => other,
    }
}
