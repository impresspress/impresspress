//! Row-level access over `impresspress__files__cloud_shares` and its child
//! audit table `impresspress__files__cloud_access_logs`.
//!
//! A share row is one generated public link (token, source object,
//! optional expiry / access cap, running `access_count`). Every recorded
//! access appends an access-log row ([`log_access`]). Both tables are
//! owned here because the log rows are meaningless without their share.

use wafer_block::db::{Filter, FilterOp, ListOptions, SortField};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{context::Context, WaferError};

use super::{objects, Page};
use crate::{
    db_read::{self, CappedList},
    util::RecordExt,
};

/// Public share-link table — one row per generated token.
pub const TABLE: &str = "impresspress__files__cloud_shares";

/// Access log table — one row per recorded share access (audit trail).
pub const ACCESS_LOGS_TABLE: &str = "impresspress__files__cloud_access_logs";

/// One share row, decoded. Not a response body: callers see
/// [`ShareView`](crate::blocks::files::contracts::ShareView).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRow {
    pub id: String,
    // Unique across the table.
    /// The opaque token embedded in the public `/b/storage/direct/{token}`
    /// URL: random bytes, hex-encoded, asserting nothing about the share.
    /// This share is what it addresses, and what decides whether the link
    /// still works. No two shares have the same token.
    pub token: String,
    pub bucket: String,
    pub key: String,
    // The ownership key `handle_delete_share` checks.
    /// User id of the share's creator — besides an admin, the only user who
    /// can delete it.
    pub created_by: String,
    /// RFC 3339 creation instant.
    pub created_at: String,
    // `None` is a SQL `NULL` or a stored empty string — one meaning, since
    // the column is nullable and every caller treated `""` as unset. Creating
    // a share cannot produce one — `NewShare` takes a non-optional expiry —
    // and migration 003 gave every historical row an end, so a `None` here is
    // a row that reached the table some other way.
    /// When this share link stops working, as an RFC 3339 stamp.
    ///
    /// `null` is NOT "never expires": every share link has an end, and a
    /// share that records none cannot be shown to be live, so its public
    /// link is refused.
    pub expires_at: Option<String>,
    pub access_count: i64,
    // A non-positive stored value is `None` too, which is the meaning
    // [`NewShare::max_access_count`] documents and the meaning
    // [`increment_access_count_capped`] enforces.
    /// How many times the public link may be opened, or `null` for no limit.
    pub max_access_count: Option<i64>,
    pub updated_at: String,
}

impl ShareRow {
    /// The one decode of a share row.
    pub fn from_record(rec: &Record) -> Self {
        Self {
            id: rec.id.clone(),
            token: rec.str_field("token").to_string(),
            bucket: rec.str_field("bucket").to_string(),
            key: rec.str_field("key").to_string(),
            created_by: rec.str_field("created_by").to_string(),
            created_at: rec.str_field("created_at").to_string(),
            expires_at: rec.opt_str_field("expires_at").filter(|s| !s.is_empty()),
            access_count: rec.i64_field("access_count"),
            max_access_count: rec.opt_i64_field("max_access_count").filter(|n| *n > 0),
            updated_at: rec.str_field("updated_at").to_string(),
        }
    }
}

/// Whether a share link still opens, and what stops it when it does not.
///
/// The one classification of a share, read by everything that has to agree on
/// it: the public link's handler refuses on it, the owner's and
/// administration's share tables badge it, and the storage overview counts
/// the [`ShareState::Active`] ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareState {
    /// The link opens.
    Active,
    /// Opened as often as its access cap allows.
    UsedUp,
    /// Past its `expires_at`.
    Expired,
    /// The file it names is no longer stored.
    FileDeleted,
    /// The row cannot be shown to be live — it records no end, an end that
    /// does not parse, or no file — so the link is refused as a fault.
    Unavailable,
}

impl ShareRow {
    /// The state this row alone decides at `now`, in the order the public
    /// link checks it. Never [`ShareState::FileDeleted`]: whether the file is
    /// still stored is the objects table's to say ([`with_states`]).
    pub fn own_state(&self, now: chrono::DateTime<chrono::Utc>) -> ShareState {
        let Some(Ok(expires)) = self
            .expires_at
            .as_deref()
            .map(chrono::DateTime::parse_from_rfc3339)
        else {
            return ShareState::Unavailable;
        };
        if expires < now {
            return ShareState::Expired;
        }
        if self
            .max_access_count
            .is_some_and(|max| self.access_count >= max)
        {
            return ShareState::UsedUp;
        }
        if self.bucket.is_empty() || self.key.is_empty() {
            return ShareState::Unavailable;
        }
        ShareState::Active
    }
}

/// Pair each share with its [`ShareState`] at this moment, in the order given.
///
/// Only a share its own row leaves active costs a lookup of its file: a link
/// that is finished anyway says so whatever became of the file.
pub async fn with_states(
    ctx: &dyn Context,
    shares: Vec<ShareRow>,
) -> Result<Vec<(ShareRow, ShareState)>, WaferError> {
    let now = chrono::Utc::now();
    let shares: Vec<(ShareRow, ShareState)> = shares
        .into_iter()
        .map(|share| {
            let state = share.own_state(now);
            (share, state)
        })
        .collect();
    let stored = objects::stored_among(
        ctx,
        shares
            .iter()
            .filter(|(_, state)| *state == ShareState::Active)
            .map(|(share, _)| (share.bucket.as_str(), share.key.as_str())),
    )
    .await?;
    Ok(shares
        .into_iter()
        .map(|(share, state)| {
            let gone = state == ShareState::Active
                && !stored.contains(&(share.bucket.clone(), share.key.clone()));
            let state = if gone { ShareState::FileDeleted } else { state };
            (share, state)
        })
        .collect())
}

// The child audit table of a share: a log row is meaningless without the
// share it points at, which is why both tables live behind this one module.
/// One access-log row, decoded. Not a response body: callers see
/// [`AccessLogView`](crate::blocks::files::contracts::AccessLogView).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessLogRow {
    pub id: String,
    pub share_id: String,
    /// RFC 3339 instant of the recorded access.
    pub accessed_at: String,
    pub ip_address: String,
    pub user_agent: String,
    pub created_at: String,
    pub updated_at: String,
}

impl AccessLogRow {
    /// The one decode of an access-log row.
    pub fn from_record(rec: &Record) -> Self {
        Self {
            id: rec.id.clone(),
            share_id: rec.str_field("share_id").to_string(),
            accessed_at: rec.str_field("accessed_at").to_string(),
            ip_address: rec.str_field("ip_address").to_string(),
            user_agent: rec.str_field("user_agent").to_string(),
            created_at: rec.str_field("created_at").to_string(),
            updated_at: rec.str_field("updated_at").to_string(),
        }
    }
}

/// The most accesses a share can be capped at: what the `INTEGER` column
/// holds on Postgres.
pub const MAX_ACCESS_COUNT: i64 = i32::MAX as i64;

/// Insert payload for [`insert`]. Borrowed fields — the caller keeps
/// ownership. `created_at` is caller-supplied (not stamped here) because
/// the share's `expires_at` is derived from the same instant.
#[derive(Debug, Clone, Copy)]
pub struct NewShare<'a> {
    pub token: &'a str,
    pub bucket: &'a str,
    pub key: &'a str,
    pub created_by: &'a str,
    /// RFC 3339 creation instant (also the base of `expires_at`).
    pub created_at: &'a str,
    /// Absolute expiry (RFC 3339). Not optional: every share link has an
    /// end, and the row is the only thing that records it — the token says
    /// nothing. A share with no expiry would be a permanently live public
    /// link, so the type does not let one be inserted.
    pub expires_at: &'a str,
    /// Optional access cap; `None` (or a non-positive stored value) means
    /// unlimited.
    pub max_access_count: Option<i64>,
}

/// Insert a share row (`access_count` starts at 0) and return it.
pub async fn insert(ctx: &dyn Context, new: NewShare<'_>) -> Result<ShareRow, WaferError> {
    let mut data = crate::util::json_map(serde_json::json!({
        "token": new.token,
        "bucket": new.bucket,
        "key": new.key,
        "created_by": new.created_by,
        "created_at": new.created_at,
        "access_count": 0,
    }));
    data.insert(
        "expires_at".to_string(),
        serde_json::Value::String(new.expires_at.to_string()),
    );
    if let Some(max) = new.max_access_count {
        data.insert("max_access_count".to_string(), serde_json::json!(max));
    }
    db::create(ctx, TABLE, data)
        .await
        .map(|r| ShareRow::from_record(&r))
}

/// Look up a share by its raw token (the value embedded in the public
/// `/b/storage/direct/{token}` URL).
pub async fn find_by_token(ctx: &dyn Context, token: &str) -> Result<ShareRow, WaferError> {
    db::get_by_field(
        ctx,
        TABLE,
        "token",
        serde_json::Value::String(token.to_string()),
    )
    .await
    .map(|r| ShareRow::from_record(&r))
}

/// Look up a share by its primary `id`.
pub async fn find_by_id(ctx: &dyn Context, id: &str) -> Result<ShareRow, WaferError> {
    db::get(ctx, TABLE, id)
        .await
        .map(|r| ShareRow::from_record(&r))
}

/// Hard-delete a share row by id.
pub async fn delete(ctx: &dyn Context, id: &str) -> Result<(), WaferError> {
    db::delete(ctx, TABLE, id).await
}

/// Up to `limit` of `user_id`'s shares, newest first (JSON API listing).
pub async fn list_for_user(
    ctx: &dyn Context,
    user_id: &str,
    limit: u32,
) -> Result<Page<ShareRow>, WaferError> {
    let opts = ListOptions {
        filters: vec![Filter {
            field: "created_by".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(user_id.to_string()),
        }],
        sort: vec![SortField {
            field: "created_at".to_string(),
            desc: true,
        }],
        limit: Some(limit),
        ..Default::default()
    };
    Ok(Page::decode(
        db::list(ctx, TABLE, &opts).await?,
        ShareRow::from_record,
    ))
}

/// `user_id`'s shares, newest first, for the SSR shares page — and whether
/// there are more than the page lists.
///
/// A user can share every object they own, so the set grows with their
/// storage; the page has to be able to say it is showing a prefix.
pub async fn list_all_for_user(
    ctx: &dyn Context,
    user_id: &str,
) -> Result<CappedList<ShareRow>, WaferError> {
    let records = db_read::list_capped_sorted(
        ctx,
        TABLE,
        vec![Filter {
            field: "created_by".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(user_id.to_string()),
        }],
        vec![SortField {
            field: "created_at".to_string(),
            desc: true,
        }],
    )
    .await?;
    Ok(records.map(|record| ShareRow::from_record(&record)))
}

/// Newest shares across ALL users (admin listing).
pub async fn list_recent(
    ctx: &dyn Context,
    limit: u32,
    offset: i64,
) -> Result<Page<ShareRow>, WaferError> {
    let opts = ListOptions {
        sort: vec![SortField {
            field: "created_at".to_string(),
            desc: true,
        }],
        limit: Some(limit),
        offset,
        ..Default::default()
    };
    Ok(Page::decode(
        db::list(ctx, TABLE, &opts).await?,
        ShareRow::from_record,
    ))
}

/// How many share links open right now (admin stats): the rows
/// [`with_states`] calls [`ShareState::Active`].
///
/// The state is decided in Rust, so the rows are read rather than counted.
/// Links that expired long ago stay in the table until they are revoked, so
/// the read leaves them out: any end before yesterday's date. A day of slack,
/// because the column is text and compares by its date whatever way the
/// instant after it is written.
pub async fn count_active(ctx: &dyn Context) -> Result<i64, WaferError> {
    let yesterday = (chrono::Utc::now() - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let candidates = db_read::list_every(
        ctx,
        TABLE,
        vec![Filter {
            field: "expires_at".to_string(),
            operator: FilterOp::GreaterEqual,
            value: serde_json::Value::String(yesterday),
        }],
    )
    .await?;
    let shares = candidates.iter().map(ShareRow::from_record).collect();
    let active = with_states(ctx, shares)
        .await?
        .iter()
        .filter(|(_, state)| *state == ShareState::Active)
        .count();
    Ok(active as i64)
}

/// CAS-style increment of `access_count` for a share row. Returns `Ok(true)`
/// if a row was updated (and the cap, if any, still allowed the access),
/// `Ok(false)` if the row was already at its cap, or `Err` on DB failure.
///
/// `max <= 0` means unlimited — we only filter on id. Otherwise we add
/// `access_count < max` to the WHERE so two concurrent accesses can't both
/// pass a 1-access cap:
///   UPDATE shares SET access_count = access_count + 1
///   WHERE id = ? AND access_count < max
/// With the cap inside the WHERE clause, at most one updater wins per row
/// and rowcount 0 ⇒ cap reached.
pub async fn increment_access_count_capped(
    ctx: &dyn Context,
    share_id: &str,
    max: i64,
) -> Result<bool, WaferError> {
    let mut filters: Vec<Filter> = vec![Filter {
        field: "id".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::Value::String(share_id.to_string()),
    }];
    if max > 0 {
        filters.push(Filter {
            field: "access_count".to_string(),
            operator: FilterOp::LessThan,
            value: serde_json::json!(max),
        });
    }
    let rows = db::increment_field_where(ctx, TABLE, "access_count", 1, &filters).await?;
    Ok(rows > 0)
}

/// Append an access-log row for `share_id` (`accessed_at` stamped with
/// [`crate::util::now_rfc3339`]).
pub async fn log_access(
    ctx: &dyn Context,
    share_id: &str,
    ip_address: &str,
    user_agent: &str,
) -> Result<AccessLogRow, WaferError> {
    let data = crate::util::json_map(serde_json::json!({
        "share_id": share_id,
        "accessed_at": crate::util::now_rfc3339(),
        "ip_address": ip_address,
        "user_agent": user_agent,
    }));
    db::create(ctx, ACCESS_LOGS_TABLE, data)
        .await
        .map(|r| AccessLogRow::from_record(&r))
}

/// Access-log rows, newest first, optionally restricted to one share
/// (admin audit listing).
pub async fn list_access_logs(
    ctx: &dyn Context,
    share_id: Option<&str>,
    limit: u32,
    offset: i64,
) -> Result<Page<AccessLogRow>, WaferError> {
    let mut filters = Vec::new();
    if let Some(share_id) = share_id {
        filters.push(Filter {
            field: "share_id".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(share_id.to_string()),
        });
    }
    let opts = ListOptions {
        filters,
        sort: vec![SortField {
            field: "accessed_at".to_string(),
            desc: true,
        }],
        limit: Some(limit),
        offset,
        skip_count: false,
        ..Default::default()
    };
    Ok(Page::decode(
        db::list(ctx, ACCESS_LOGS_TABLE, &opts).await?,
        AccessLogRow::from_record,
    ))
}

/// Test-fixture seeding: insert a raw share row map exactly as given (no
/// stamped columns), so tests control the precise row shape.
#[cfg(test)]
pub async fn seed(
    ctx: &dyn Context,
    data: std::collections::HashMap<String, serde_json::Value>,
) -> Result<ShareRow, WaferError> {
    db::create(ctx, TABLE, data)
        .await
        .map(|r| ShareRow::from_record(&r))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Every state the row alone decides, and the order they are checked in:
    /// a link both expired and used up says it expired, as its page does.
    #[test]
    fn own_state_is_what_the_public_link_answers() {
        let now = chrono::Utc::now();
        let ahead = (now + chrono::Duration::hours(1)).to_rfc3339();
        let past = (now - chrono::Duration::hours(1)).to_rfc3339();
        let state = |expires: serde_json::Value, count: i64, max: serde_json::Value, key: &str| {
            ShareRow::from_record(&record(&[
                ("bucket", json!("photos")),
                ("key", json!(key)),
                ("expires_at", expires),
                ("access_count", json!(count)),
                ("max_access_count", max),
            ]))
            .own_state(now)
        };
        assert_eq!(state(json!(ahead), 0, json!(1), "a"), ShareState::Active);
        assert_eq!(state(json!(ahead), 9, json!(null), "a"), ShareState::Active);
        assert_eq!(state(json!(ahead), 1, json!(1), "a"), ShareState::UsedUp);
        assert_eq!(state(json!(past), 0, json!(null), "a"), ShareState::Expired);
        assert_eq!(state(json!(past), 1, json!(1), "a"), ShareState::Expired);
        for (expires, key) in [(json!(null), "a"), (json!("soon"), "a"), (json!(ahead), "")] {
            assert_eq!(state(expires, 0, json!(null), key), ShareState::Unavailable);
        }
    }

    fn record(data: &[(&str, serde_json::Value)]) -> Record {
        Record {
            id: "s1".to_string(),
            data: data
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    #[test]
    fn from_record_decodes_the_whole_row() {
        let row = ShareRow::from_record(&record(&[
            ("token", json!("tok12345abcdef")),
            ("bucket", json!("photos")),
            ("key", json!("a.png")),
            ("created_by", json!("alice-1234")),
            ("created_at", json!("2026-05-06T10:00:00Z")),
            ("expires_at", json!("2026-06-06T10:00:00Z")),
            ("access_count", json!(4)),
            ("max_access_count", json!(10)),
            ("updated_at", json!("2026-05-06T10:00:01Z")),
        ]));
        assert_eq!(
            row,
            ShareRow {
                id: "s1".to_string(),
                token: "tok12345abcdef".to_string(),
                bucket: "photos".to_string(),
                key: "a.png".to_string(),
                created_by: "alice-1234".to_string(),
                created_at: "2026-05-06T10:00:00Z".to_string(),
                expires_at: Some("2026-06-06T10:00:00Z".to_string()),
                access_count: 4,
                max_access_count: Some(10),
                updated_at: "2026-05-06T10:00:01Z".to_string(),
            }
        );
    }

    /// An absent key, a SQL `NULL` and a stored empty string are one state
    /// — "this row records no end" — so the decode makes all three `None`
    /// and the serving path refuses that state once, in one place.
    #[test]
    fn expires_at_is_none_for_every_shape_of_unset() {
        assert_eq!(ShareRow::from_record(&record(&[])).expires_at, None);
        assert_eq!(
            ShareRow::from_record(&record(&[("expires_at", json!(null))])).expires_at,
            None
        );
        assert_eq!(
            ShareRow::from_record(&record(&[("expires_at", json!(""))])).expires_at,
            None
        );
    }

    /// "Unlimited" is an absent cap or a non-positive one — the meaning
    /// `NewShare::max_access_count` documents and
    /// `increment_access_count_capped` enforces. The number is read with
    /// `opt_i64_field`, so the `INTEGER` column SQLite hands back as a JSON
    /// number is a cap; the admin shares table used to read it with
    /// `str_field(..).parse()`, which is empty for a JSON number, so a
    /// capped share showed no cap at all on SQLite.
    #[test]
    fn max_access_count_is_none_only_when_the_share_is_uncapped() {
        for shape in [json!(10), json!("10")] {
            assert_eq!(
                ShareRow::from_record(&record(&[("max_access_count", shape.clone())]))
                    .max_access_count,
                Some(10),
                "a cap stored as {shape} is a cap"
            );
        }
        for shape in [json!(0), json!(-1), json!(null)] {
            assert_eq!(
                ShareRow::from_record(&record(&[("max_access_count", shape.clone())]))
                    .max_access_count,
                None,
                "{shape} means unlimited"
            );
        }
        assert_eq!(ShareRow::from_record(&record(&[])).max_access_count, None);
    }

    #[test]
    fn access_log_from_record_decodes_the_whole_row() {
        let row = AccessLogRow::from_record(&Record {
            id: "l1".to_string(),
            data: [
                ("share_id".to_string(), json!("s1")),
                ("accessed_at".to_string(), json!("2026-05-06T10:00:00Z")),
                ("ip_address".to_string(), json!("203.0.113.7")),
                ("user_agent".to_string(), json!("curl/8")),
                ("created_at".to_string(), json!("2026-05-06T10:00:00Z")),
                ("updated_at".to_string(), json!("2026-05-06T10:00:01Z")),
            ]
            .into_iter()
            .collect(),
        });
        assert_eq!(
            row,
            AccessLogRow {
                id: "l1".to_string(),
                share_id: "s1".to_string(),
                accessed_at: "2026-05-06T10:00:00Z".to_string(),
                ip_address: "203.0.113.7".to_string(),
                user_agent: "curl/8".to_string(),
                created_at: "2026-05-06T10:00:00Z".to_string(),
                updated_at: "2026-05-06T10:00:01Z".to_string(),
            }
        );
    }
}
