//! Row-level access over `impresspress__files__cloud_shares` and its child
//! audit table `impresspress__files__cloud_access_logs`.
//!
//! A share row is one generated public link (token, source object,
//! optional expiry / access cap, running `access_count`). Every recorded
//! access appends an access-log row ([`log_access`]). Both tables are
//! owned here because the log rows are meaningless without their share.
//!
//! A share names its file by `object_id`, the id of the object's row
//! (`repo::objects`): the file's identity. A replacement keeps the row, so the
//! link serves the new version; a delete removes it, and a file uploaded under
//! the same name later has another id, so no link reaches a file it was not
//! made for. That holds whether or not the share of a deleted file was cleaned
//! up ([`delete_for_objects`]); one that was not is
//! [`ShareState::FileDeleted`].
//!
//! `bucket` and `key` are the name the file had when it was shared, for the
//! tables that list shares. No statement renames an object or moves it to
//! another bucket, so the copy is exact for as long as the object's row lives,
//! and it is all that is left to show once the row is gone.

use std::collections::HashSet;

use wafer_block::{
    db::{Filter, FilterOp, ListOptions, SortField},
    wire::database::BatchWrite,
};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{context::Context, WaferError};

use super::{objects, Page};
use crate::util::RecordExt;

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
    // Empty for a stored `NULL`, which no row's id is: see migration 006.
    /// Id of the object row this share opens.
    pub object_id: String,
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
            object_id: rec.str_field("object_id").to_string(),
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
/// it: the public link's handler refuses on [`ShareRow::own_state`] and then
/// on the object's row, and the owner's and administration's share tables
/// badge the same two answers ([`listing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareState {
    /// The link opens.
    Active,
    /// Opened as often as its access cap allows.
    UsedUp,
    /// Past its `expires_at`.
    Expired,
    /// Its file was deleted: no object row has its `object_id`.
    FileDeleted,
    /// The row cannot be shown to be live — it records no end, or an end that
    /// does not parse — so the link is refused as a fault.
    Unavailable,
}

impl ShareRow {
    /// The state the share's own row gives it at `now`, in the order the
    /// public link checks it. [`ShareState::FileDeleted`] is not one of them:
    /// that is for the object's row to say.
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
        ShareState::Active
    }
}

/// How many shares a page of either share table lists.
pub const SHARES_PER_PAGE: u32 = 100;

/// One page of a share table: what [`listing`] read.
#[derive(Debug, Clone)]
pub struct Listing {
    /// The shares on this page, newest first, each with its state.
    pub shares: Vec<(ShareRow, ShareState)>,
    /// 1-based index of this page.
    pub page: u32,
    /// Share links on all pages.
    pub total: i64,
}

/// Page `page` of `created_by`'s shares, or of everyone's, as the share
/// tables show it. A page past the end — its last share was just revoked — is
/// answered with the last one.
///
/// Two statements whatever the page holds: the shares, and which of their
/// files exist.
pub async fn listing(
    ctx: &dyn Context,
    created_by: Option<&str>,
    page: u32,
) -> Result<Listing, WaferError> {
    let read = |page: u32| async move {
        let offset = i64::from(page - 1) * i64::from(SHARES_PER_PAGE);
        match created_by {
            Some(user_id) => list_for_user(ctx, user_id, SHARES_PER_PAGE, offset).await,
            None => list_recent(ctx, SHARES_PER_PAGE, offset).await,
        }
    };
    let mut page = page.max(1);
    let mut listed = read(page).await?;
    if listed.rows.is_empty() && page > 1 {
        let pages = u64::try_from(listed.total)
            .unwrap_or(0)
            .div_ceil(u64::from(SHARES_PER_PAGE));
        page = u32::try_from(pages).unwrap_or(u32::MAX).max(1);
        listed = read(page).await?;
    }

    let now = chrono::Utc::now();
    let ids: HashSet<&str> = listed.rows.iter().map(|s| s.object_id.as_str()).collect();
    let stored = objects::existing_ids(ctx, &ids).await?;
    let shares = listed
        .rows
        .into_iter()
        .map(|share| {
            let state = match share.own_state(now) {
                ShareState::Active if !stored.contains(&share.object_id) => ShareState::FileDeleted,
                state => state,
            };
            (share, state)
        })
        .collect();
    Ok(Listing {
        shares,
        page,
        total: listed.total,
    })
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
    /// Id of the object row the link opens.
    pub object_id: &'a str,
    /// The name of that object, as the share tables show it.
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
        "object_id": new.object_id,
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

/// Up to `limit` of `user_id`'s shares from `offset`, newest first.
pub async fn list_for_user(
    ctx: &dyn Context,
    user_id: &str,
    limit: u32,
    offset: i64,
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
        offset,
        ..Default::default()
    };
    Ok(Page::decode(
        db::list(ctx, TABLE, &opts).await?,
        ShareRow::from_record,
    ))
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

/// How many share links there are, working or not (admin stats): what the
/// admin listing ([`list_recent`]) pages through.
pub async fn count_all(ctx: &dyn Context) -> Result<i64, WaferError> {
    db::count(ctx, TABLE, &[]).await
}

/// The ids of the objects that have a share naming `bucket`.
pub(super) async fn object_ids_in_bucket(
    ctx: &dyn Context,
    bucket: &str,
) -> Result<HashSet<String>, WaferError> {
    let in_bucket = vec![Filter {
        field: "bucket".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::Value::String(bucket.to_string()),
    }];
    Ok(crate::db_read::list_every(ctx, TABLE, in_bucket)
        .await?
        .iter()
        .map(|record| ShareRow::from_record(record).object_id)
        .collect())
}

/// Object ids named by one statement of [`delete_for_objects`], well under
/// what each database takes. D1 gets them as one value of at most 2,000,000
/// bytes, and these are 390,000 bytes there: 36 characters, two quotes and a
/// comma an id. PostgreSQL gets each id as a value of its own, and takes
/// 65,535 in a statement.
const IDS_PER_STATEMENT: usize = 10_000;

/// Delete the shares of `object_ids`, whose rows are gone. One database call
/// however many ids there are, and none for none.
pub(super) async fn delete_for_objects(
    ctx: &dyn Context,
    object_ids: &[&str],
) -> Result<(), WaferError> {
    let deletes: Vec<BatchWrite> = object_ids
        .chunks(IDS_PER_STATEMENT)
        .map(|ids| BatchWrite::DeleteWhere {
            collection: TABLE.to_string(),
            filters: crate::util::to_wire_filters(&[Filter {
                field: "object_id".to_string(),
                operator: FilterOp::In,
                value: serde_json::json!(ids),
            }]),
        })
        .collect();
    if deletes.is_empty() {
        return Ok(());
    }
    db::batch(ctx, deletes).await.map(drop)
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
    use crate::test_support::{CountingDbContext, TestContext};

    /// The share links of 60,002 deleted files go in one call: those of the
    /// first and the last file on the list are gone, and that of a file which is
    /// not on it stays. As one value the ids are 2,340,000 bytes, and D1, whose
    /// limits a `TestContext` has, takes 2,000,000. No file makes no call.
    #[tokio::test]
    async fn the_links_of_60_000_deleted_files_go_in_one_call() {
        let ctx = CountingDbContext::new(TestContext::with_files().await);
        for object_id in ["first", "last", "kept"] {
            let share = json!({
                "token": object_id, "object_id": object_id, "bucket": "photos",
                "key": object_id, "created_by": "alice",
            });
            seed(&ctx, crate::util::json_map(share))
                .await
                .expect("seed a share");
        }
        let never_shared: Vec<String> = (0..60_000).map(|n| format!("{n:036}")).collect();
        let deleted: Vec<&str> = std::iter::once("first")
            .chain(never_shared.iter().map(String::as_str))
            .chain(["last"])
            .collect();

        let before = ctx.calls();
        delete_for_objects(&ctx, &deleted)
            .await
            .expect("delete the links");
        assert_eq!(ctx.calls() - before, 1);

        let left = list_recent(&ctx, 10, 0).await.expect("list the links");
        let left: Vec<&str> = left.rows.iter().map(|row| row.object_id.as_str()).collect();
        assert_eq!(left, ["kept"]);

        let before = ctx.calls();
        delete_for_objects(&ctx, &[]).await.expect("nothing to do");
        assert_eq!(ctx.calls(), before);
    }

    /// Every state the row alone decides, and the order they are checked in:
    /// a link both expired and used up says it expired, as its page does.
    #[test]
    fn own_state_is_what_the_public_link_answers() {
        let now = chrono::Utc::now();
        let ahead = (now + chrono::Duration::hours(1)).to_rfc3339();
        let past = (now - chrono::Duration::hours(1)).to_rfc3339();
        let state = |expires: serde_json::Value, count: i64, max: serde_json::Value| {
            ShareRow::from_record(&record(&[
                ("expires_at", expires),
                ("access_count", json!(count)),
                ("max_access_count", max),
            ]))
            .own_state(now)
        };
        assert_eq!(state(json!(ahead), 0, json!(1)), ShareState::Active);
        assert_eq!(state(json!(ahead), 9, json!(null)), ShareState::Active);
        assert_eq!(state(json!(ahead), 1, json!(1)), ShareState::UsedUp);
        assert_eq!(state(json!(past), 0, json!(null)), ShareState::Expired);
        assert_eq!(state(json!(past), 1, json!(1)), ShareState::Expired);
        for expires in [json!(null), json!("soon")] {
            assert_eq!(state(expires, 0, json!(null)), ShareState::Unavailable);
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
            ("object_id", json!("o1")),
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
                object_id: "o1".to_string(),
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
