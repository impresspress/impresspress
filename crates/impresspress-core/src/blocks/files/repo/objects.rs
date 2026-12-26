//! Row-level access over `impresspress__files__objects`.
//!
//! Object metadata rows — one row per uploaded file (sibling of the raw
//! storage blob in `wafer-run/storage`). Tracks size, content type,
//! status, uploader and timestamps. A row is claimed `pending` *before* the
//! storage upload ([`reserve_upload`], whose write is refused when it would
//! take the uploader past a quota cap) and flipped to `complete` afterward;
//! quota accounting sums/counts by `uploaded_by` (including in-flight
//! `pending` reservations), while user-facing search and admin stats only see
//! `complete` rows.
//!
//! `(bucket, key)` is UNIQUE, so a re-upload reuses the existing row rather
//! than inserting a second one — see [`reserve_upload`].
//!
//! The row also says WHERE the object's bytes are: `blob_key`, the storage
//! key within the bucket. Each reservation stores its bytes under a key of
//! its own ([`claim_blob_key`]), so two uploads of one object key never write
//! the same blob, and every reader resolves the bytes through the row
//! ([`StoredRow::blob_key`]). A NULL `blob_key` is a row written before migration
//! 005, whose bytes are at the object's own key.
//!
//! A row's `id` is the object's identity, which is what a share link names
//! (`repo::shares`): a replacement keeps the row, a delete removes it, and an
//! upload under a deleted object's key inserts a row with another id. No
//! statement changes a row's `bucket` or `key`. Deleting a row deletes its
//! shares after it, once the delete is known to have removed it
//! ([`delete_shares_of`]).

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use wafer_block::{
    db::{Filter, FilterOp, ListOptions, SortField},
    wire::database::{self as wire, InsertGuardedResponse, UpdateGuardedResponse},
};
use wafer_core::clients::database::{self as db, CapGuard, Record};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{
    super::{contracts::ObjectStatus, models::QuotaConfig},
    shares, Page,
};
use crate::{
    db_read::{self, Bound},
    util::{enum_column_or, RecordExt},
};

/// Object metadata table — one row per uploaded file (sibling of the raw
/// storage blob in `wafer-run/storage`). Tracks size, content type, status,
/// uploader and timestamps.
pub const TABLE: &str = "impresspress__files__objects";

/// One object-metadata row, decoded. Not a response body: callers see
/// [`ObjectView`](crate::blocks::files::contracts::ObjectView) and
/// [`ObjectInfoResponse`](crate::blocks::files::contracts::ObjectInfoResponse).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectRow {
    pub id: String,
    /// Bucket name; `(bucket, key)` is unique.
    pub bucket: String,
    /// Object key within the bucket.
    pub key: String,
    // `i64_field` so a TEXT-stored number still counts toward the quota
    // rather than reading as zero.
    /// Size in bytes.
    pub size: i64,
    pub content_type: String,
    /// `pending` while the upload is in flight, `complete` after. Quota
    /// accounting and the bucket's object listing include both; search and
    /// the admin stats see only `complete`.
    pub status: ObjectStatus,
    pub uploaded_by: String,
    // The timestamp `list_maybe_stale` compares.
    /// When the upload was reserved — the timestamp the object browser
    /// renders as "modified".
    pub uploaded_at: String,
    pub created_at: String,
    pub updated_at: String,
}

impl ObjectRow {
    /// The one decode of an object row.
    ///
    /// Fallible since `status` became a type: a row in neither `Pending` nor
    /// `Complete` is counted by neither the quota sum nor the listings, so
    /// it is reported naming the row rather than carried silently. An
    /// *empty* column reads as `Complete`, which is exactly what the
    /// column's own `DEFAULT 'complete'`
    /// (`migrations/001_initial_schema.sqlite.sql`) gives a row inserted
    /// without it; every production insert names the value.
    pub fn from_record(rec: &Record) -> Result<Self, WaferError> {
        Ok(Self {
            id: rec.id.clone(),
            bucket: rec.str_field("bucket").to_string(),
            key: rec.str_field("key").to_string(),
            size: rec.i64_field("size"),
            content_type: rec.str_field("content_type").to_string(),
            status: enum_column_or(rec, "status", ObjectStatus::Complete)?,
            uploaded_by: rec.str_field("uploaded_by").to_string(),
            uploaded_at: rec.str_field("uploaded_at").to_string(),
            created_at: rec.str_field("created_at").to_string(),
            updated_at: rec.str_field("updated_at").to_string(),
        })
    }
}

/// Filter matching only fully uploaded rows, excluding in-flight
/// [`ObjectStatus::Pending`] reservations.
fn complete_filter() -> [Filter; 1] {
    [status_is(ObjectStatus::Complete)]
}

/// An equality filter on the `status` column.
fn status_is(status: ObjectStatus) -> Filter {
    Filter {
        field: "status".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::json!(status),
    }
}

/// Filter matching all objects uploaded by `user_id` (the rows that count
/// toward that user's quota, including in-flight `pending` reservations).
fn owned_objects_filter(user_id: &str) -> Vec<Filter> {
    vec![Filter {
        field: "uploaded_by".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::Value::String(user_id.to_string()),
    }]
}

/// The storage key a reservation stores its upload's bytes under, within the
/// object's bucket: the object's key with `claim_id` in front of its last
/// segment — `reports/q3.pdf` becomes `reports/{claim_id}~q3.pdf`.
///
/// A key per reservation is what stops an upload that lost its claim from
/// overwriting the bytes of the upload that took the key over: its late
/// write lands on a blob no row names. The last segment keeps the object's
/// file name, extension included, because the local-storage backend derives
/// a blob's content type from its key. `claim_id` is a fresh UUID (no `/`,
/// fixed length), so the key splits back into exactly one `(key, claim_id)`
/// pair, and no object key a user uploaded before it was minted can equal it.
pub fn claim_blob_key(key: &str, claim_id: &str) -> String {
    match key.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/{claim_id}~{name}"),
        None => format!("{claim_id}~{key}"),
    }
}

/// The object key a storage key holds the bytes of: [`claim_blob_key`]
/// undone — `reports/{claim_id}~q3.pdf` is `reports/q3.pdf` — and any other
/// key (a row stored before reservations, a key no reservation minted) as it
/// stands. What a person reading a storage path wants to see; never a lookup
/// key, which is the row's own `blob_key`.
pub fn object_key_of_blob(blob_key: &str) -> String {
    let (dir, name) = match blob_key.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, blob_key),
    };
    let name = match name.split_once('~') {
        Some((claim_id, rest)) if uuid::Uuid::try_parse(claim_id).is_ok() => rest,
        _ => name,
    };
    match dir {
        Some(dir) => format!("{dir}/{name}"),
        None => name.to_string(),
    }
}

/// The storage key the row's bytes are under: its `blob_key`, or — for a row
/// written before migration 005, whose `blob_key` is NULL — its object key.
fn stored_blob_key(key: &str, blob_key: Option<String>) -> String {
    blob_key.unwrap_or_else(|| key.to_string())
}

/// The row for `(bucket, key)`, or `None` when the key holds no object.
///
/// `(bucket, key)` is UNIQUE (`idx_objects_bucket_key`, migration 001), so
/// there is at most one.
pub async fn find_by_bucket_key(
    ctx: &dyn Context,
    bucket: &str,
    key: &str,
) -> Result<Option<ObjectRow>, WaferError> {
    let records = db_read::list_bounded(
        ctx,
        TABLE,
        bucket_key_filters(bucket, key),
        Bound::UniqueKey("idx_objects_bucket_key on (bucket, key)"),
    )
    .await?;
    records.first().map(ObjectRow::from_record).transpose()
}

fn bucket_key_filters(bucket: &str, key: &str) -> Vec<Filter> {
    vec![
        Filter {
            field: "bucket".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(bucket.to_string()),
        },
        Filter {
            field: "key".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(key.to_string()),
        },
    ]
}

/// How long a [`ObjectStatus::Pending`] row is taken to belong to an upload
/// still in flight, in seconds — at most, see [`StoredRow::is_stale`]. Past it
/// the row is an orphan: an upload whose request died between claiming the key
/// and settling it. The largest realistic upload finishes well inside an hour.
///
/// Two readers, one policy: [`reserve_upload`] refuses a key whose `Pending`
/// row is not stale yet and takes over one that is, and
/// `quota::sweep_stale_pending` deletes the uploader's rows past it that
/// never held an object ([`StoredRow::is_unfinished_first_upload`]).
pub const PENDING_RESERVATION_TTL_SECONDS: i64 = 3600;

/// The RFC 3339 instant [`PENDING_RESERVATION_TTL_SECONDS`] ago — compared as
/// a string, the way `uploaded_at` is written.
fn pending_reservation_cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(PENDING_RESERVATION_TTL_SECONDS)).to_rfc3339()
}

thread_local! {
    /// The claims this worker has given out, where it is the only one that
    /// writes ([`crate::host_database::only_writer`]); empty elsewhere. A claim
    /// is taken out when its upload ends, however it does ([`give_back`]), as a
    /// row may go on carrying it. Only that of an upload that was dropped
    /// halfway stays, for the hour a row holds its key at most.
    static GIVEN_OUT: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// A fresh random `claim_id` for a reservation.
fn new_claim_id() -> String {
    let claim_id = uuid::Uuid::new_v4().to_string();
    if crate::host_database::only_writer() {
        GIVEN_OUT.with_borrow_mut(|claims| claims.insert(claim_id.clone()));
    }
    claim_id
}

/// The upload that got `claim_id` has ended.
fn give_back(claim_id: &str) {
    GIVEN_OUT.with_borrow_mut(|claims| claims.remove(claim_id));
}

/// The row of the stored object a [`Reservation`] took the place of, as it
/// read before the reservation overwrote it. [`release_reservation`] writes it
/// back when the storage upload fails.
///
/// A `Complete` row, or the stale `Pending` one of a replacement that never
/// finished: that row still names the object, though it describes the upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedObject {
    pub size: i64,
    pub content_type: String,
    pub status: ObjectStatus,
    pub uploaded_by: String,
    pub uploaded_at: String,
}

/// A claim on `(bucket, key)` held while a storage upload is in flight, taken
/// by [`reserve_upload`] and settled by [`mark_complete`] or
/// [`release_reservation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    /// Row id of the reservation — a new row, or the row it took over.
    pub id: String,
    /// The bucket the claimed key is in.
    pub bucket: String,
    /// The claimed key.
    pub key: String,
    /// This reservation's token, written to the row's `claim_id` column when
    /// the claim was taken. Random per reservation, so the row still carries
    /// it exactly as long as no other reservation has taken the row since —
    /// which is what [`mark_complete`] and [`release_reservation`] require
    /// before they touch it.
    pub claim_id: String,
    /// `Some` when this upload overwrites an object already stored under the
    /// key, carrying what that object's row said. `None` when there was no
    /// stored object to put back: a new key, or the stale row of a first
    /// upload.
    pub replaced: Option<ReplacedObject>,
    /// The storage key this reservation stores its bytes under
    /// ([`claim_blob_key`]) — the row's `blob_key` once [`mark_complete`]
    /// settles it.
    pub blob_key: String,
    /// The blob of the claim this reservation took the row from, unless the
    /// row's object is served from it: whatever an upload that broke off had
    /// stored. No row names it from here on, and none will: that claim is
    /// never written to the row again, so its upload, if it still runs, cannot
    /// complete. Deleted at once.
    pub abandoned_blob: Option<String>,
    /// The other blobs of the row it took over, the replaced object's among
    /// them: named by no row once [`mark_complete`] points the row at
    /// [`Self::blob_key`], or [`release_reservation`] deletes the row, and
    /// deleted then.
    pub superseded_blobs: Vec<String>,
}

/// Why [`reserve_upload`] did not claim the key.
#[derive(Debug)]
pub enum ReserveError {
    /// Another upload holds the key, or took it between this reservation's
    /// read and its write. A conflict the caller retries once that upload
    /// settles.
    Held,
    /// The key is held by a reservation of this same uploader that is younger
    /// than [`PENDING_RESERVATION_TTL_SECONDS`]: an upload of theirs still in
    /// flight, or one whose storage write finished but whose row could not be
    /// marked complete. The row cannot say which, so it is not taken over
    /// early — the row describes one upload in flight, and a second would
    /// leave the first with no row to settle.
    /// `since` is that reservation's `uploaded_at`; the key is free
    /// [`PENDING_RESERVATION_TTL_SECONDS`] after it.
    HeldByOwnEarlierUpload { since: String },
    /// The upload would take its uploader past `max_storage_bytes`: the bytes
    /// they store, in-flight reservations included, plus this upload's, less
    /// those of the row it replaces when that row is theirs.
    OverStorageQuota,
    /// The upload would be one object more than `max_files_per_bucket` among
    /// the rows its uploader holds in the bucket. Never for a row the
    /// uploader already holds there: replacing it adds none.
    OverFileCount,
    /// The database call itself failed.
    Db(WaferError),
}

impl From<WaferError> for ReserveError {
    fn from(error: WaferError) -> Self {
        Self::Db(error)
    }
}

/// Claim `(bucket, key)` for an upload of `size` bytes, BEFORE the storage
/// upload runs, within `quota`'s caps. `uploaded_at` is stamped with
/// [`crate::util::now_rfc3339`], and `claim_id` with a fresh random token the
/// returned [`Reservation`] carries.
///
/// The caps are enforced by the write itself: every insert or take-over this
/// makes is a guarded write ([`quota_guards`]) that the database refuses when
/// the uploader's stored bytes, or their rows in the bucket, as they stand at
/// that write, leave no room for it — [`ReserveError::OverStorageQuota`] or
/// [`ReserveError::OverFileCount`]. The check and the write are one atomic
/// step against every other guarded write to the table, so uploads racing
/// for the same cap cannot all be admitted. Rows in flight count: a
/// reservation charges its size to its uploader from the moment it is taken.
///
/// `(bucket, key)` is UNIQUE, so the key has at most one row, and what that
/// row says decides the claim:
///
/// - **No row**: a guarded insert. If another upload's insert got there
///   first — the unique index refuses this one — it decides again on the row
///   it reads back.
/// - **`Complete`**: a re-upload. The reservation TAKES OVER the row,
///   flipping it to [`ObjectStatus::Pending`] with the new size, content type
///   and uploader. The row stops counting against whoever it was charged to
///   and charges the new size to the new uploader, so a user replacing their
///   own object is charged the difference and adds no file.
///   [`release_reservation`] puts the old values back if the upload fails.
/// - **`Pending`, not stale ([`StoredRow::is_stale`])**: an
///   upload of the key is in flight, or was and could not be recorded.
///   Refused: the row records one upload in flight, and taking it over
///   would leave that upload's completion nothing to settle. [`ReserveError::HeldByOwnEarlierUpload`] when that reservation is
///   this uploader's own, [`ReserveError::Held`] otherwise.
/// - **`Pending`, stale**: an orphan. The orphan of a first upload
///   ([`StoredRow::is_unfinished_first_upload`]) held no object and is taken
///   over as a fresh claim, with nothing to put back. Any other was replacing
///   an object that is still stored, and is taken over like a `Complete` row:
///   the object is served until this upload completes, and
///   [`release_reservation`] puts the row back.
///
/// Also [`ReserveError::Held`] when another upload claimed the row between
/// this one's read and its write (every take-over is conditional on the row
/// still carrying the `claim_id` and the status it was read with), or when the insert lost
/// to another upload whose row is gone again by the read-back — that upload
/// failed and released the key, which is free to retry.
pub async fn reserve_upload(
    ctx: &dyn Context,
    bucket: &str,
    key: &str,
    size: usize,
    content_type: &str,
    uploaded_by: &str,
    quota: &QuotaConfig,
) -> Result<Reservation, ReserveError> {
    let uploaded_at = crate::util::now_rfc3339();
    let claim_id = new_claim_id();
    let claim = PendingClaim {
        bucket,
        key,
        size,
        content_type,
        uploaded_by,
        uploaded_at: &uploaded_at,
        claim_id: &claim_id,
        quota,
    };
    let reserved = reserve(ctx, &claim).await;
    if reserved.is_err() {
        give_back(&claim_id);
    }
    reserved
}

/// [`reserve_upload`]'s claim, under its rules.
async fn reserve(ctx: &dyn Context, claim: &PendingClaim<'_>) -> Result<Reservation, ReserveError> {
    let PendingClaim { bucket, key, .. } = *claim;
    if let Some(existing) = find_stored(ctx, bucket, key).await? {
        return claim_existing(ctx, existing, claim).await;
    }
    let not_inserted = match insert_reservation(ctx, claim).await? {
        Inserted::Created(id) => {
            return Ok(Reservation {
                id,
                bucket: bucket.to_string(),
                key: key.to_string(),
                blob_key: claim.blob_key(),
                claim_id: claim.claim_id.to_string(),
                replaced: None,
                abandoned_blob: None,
                superseded_blobs: Vec::new(),
            })
        }
        Inserted::KeyTaken => ReserveError::Held,
        Inserted::Refused(refusal) => refusal,
    };
    // A refused insert is decided on the key's row as well when there is one
    // by now: an insert is refused on the caps before the unique index is
    // consulted, and a take-over of that row may fit where a new row did not.
    match find_stored(ctx, bucket, key).await? {
        Some(existing) => claim_existing(ctx, existing, claim).await,
        None => Err(not_inserted),
    }
}

/// The column values a [`Reservation`] writes.
struct PendingClaim<'a> {
    bucket: &'a str,
    key: &'a str,
    size: usize,
    content_type: &'a str,
    uploaded_by: &'a str,
    uploaded_at: &'a str,
    claim_id: &'a str,
    /// The caps the claim's write must leave its uploader within.
    quota: &'a QuotaConfig,
}

impl PendingClaim<'_> {
    /// Where this claim's upload stores its bytes.
    fn blob_key(&self) -> String {
        claim_blob_key(self.key, self.claim_id)
    }
}

/// Index in [`quota_guards`] of the storage-bytes guard. It comes first, so an
/// upload over both caps is refused for its bytes.
const STORAGE_GUARD: usize = 0;
/// Index in [`quota_guards`] of the per-bucket file-count guard, present when
/// `max_files_per_bucket` is positive and the write does not replace a row
/// of the uploader's own.
const FILE_COUNT_GUARD: usize = 1;

/// The caps `claim`'s write must leave its uploader within, measured over the
/// table as it stands at the write. `replacing` is the row the write takes
/// over, as it was read, which the guards leave out: its size and its place
/// in the bucket are the claim's once the write lands, whoever they were
/// charged to before.
///
/// - [`STORAGE_GUARD`]: the uploader's `SUM(size)`, plus the claim's size, is
///   at most `max_storage_bytes`.
/// - [`FILE_COUNT_GUARD`]: the uploader's rows in the bucket number fewer
///   than `max_files_per_bucket`, so the write leaves at most that many. A
///   cap of `0` or less is no cap, and adds no guard. Nor does a write that
///   replaces a row the uploader already holds: it adds no file, so a user
///   over the cap — an admin lowered it below what they hold — can still
///   overwrite what they have. The take-over is conditional on the claim the
///   row was read with, so the row is still theirs when the write lands.
fn quota_guards(claim: &PendingClaim<'_>, replacing: Option<&ObjectRow>) -> Vec<CapGuard> {
    let mut owned = owned_objects_filter(claim.uploaded_by);
    if let Some(row) = replacing {
        owned.push(Filter {
            field: "id".to_string(),
            operator: FilterOp::NotEqual,
            value: serde_json::Value::String(row.id.clone()),
        });
    }
    let replaces_own = replacing.is_some_and(|row| row.uploaded_by == claim.uploaded_by);
    let size = i64::try_from(claim.size).unwrap_or(i64::MAX);
    let mut guards = vec![CapGuard::SumAtMost {
        field: "size".to_string(),
        filters: owned.clone(),
        add: size,
        cap: claim.quota.max_storage_bytes,
    }];
    if claim.quota.max_files_per_bucket > 0 && !replaces_own {
        let mut in_bucket = owned;
        in_bucket.push(Filter {
            field: "bucket".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(claim.bucket.to_string()),
        });
        guards.push(CapGuard::CountBelow {
            filters: in_bucket,
            cap: claim.quota.max_files_per_bucket,
        });
    }
    guards
}

/// The refusal a guarded write reports by [`quota_guards`] index.
fn refused_by(guard: usize) -> ReserveError {
    match guard {
        STORAGE_GUARD => ReserveError::OverStorageQuota,
        FILE_COUNT_GUARD => ReserveError::OverFileCount,
        other => ReserveError::Db(WaferError::new(
            ErrorCode::Internal,
            format!("an upload reservation was refused by guard {other}, which it did not set"),
        )),
    }
}

/// The key's row as a writer reads it: the decoded row, plus the `claim_id`
/// a take-over or a delete is conditional on and the `blob_key` it serves.
/// Both are kept off [`ObjectRow`], which is published: the token is the
/// row's lock and the blob key is where storage keeps the bytes, neither of
/// which a reader of the object's metadata needs.
pub struct StoredRow {
    pub row: ObjectRow,
    /// `None` for a row written before migration 004 added the column.
    claim_id: Option<String>,
    /// `None` for a row written before migration 005 added the column: its
    /// bytes are at the object key ([`stored_blob_key`]).
    blob_key: Option<String>,
}

impl StoredRow {
    /// The storage key that holds the object's bytes.
    ///
    /// The one way a reader finds them. The bytes are not at the object key:
    /// they are wherever the reservation that stored them put them, and the
    /// row names that place. A `Pending` row names the blob it serves until
    /// its upload completes — the object it is replacing, or, for a first
    /// upload, the blob that upload is writing, which is absent until it
    /// lands.
    pub fn blob_key(&self) -> String {
        stored_blob_key(&self.row.key, self.blob_key.clone())
    }

    /// Whether this row is a first upload that never completed, rather than a
    /// row that holds an object.
    ///
    /// A `Pending` row is one of two things. A first upload names the blob it
    /// is itself writing ([`claim_blob_key`] of its own claim), so nothing was
    /// ever stored here before it. A replacement leaves the row naming the
    /// blob of the object it replaces until it completes, so that object is
    /// still there, served and shared, however its replacement ended.
    ///
    /// A `Pending` row from before the claim or the blob was recorded cannot
    /// say which it is, and its bytes are at the object key, where a replaced
    /// object's would be. It is not taken for a first upload.
    pub fn is_unfinished_first_upload(&self) -> bool {
        self.row.status == ObjectStatus::Pending
            && self
                .claim_id
                .as_deref()
                .is_some_and(|claim_id| self.blob_key() == claim_blob_key(&self.row.key, claim_id))
    }

    /// Whether this row's upload is over without having settled it.
    ///
    /// A `Pending` row says so by its age ([`PENDING_RESERVATION_TTL_SECONDS`]).
    /// Where one worker at a time has the database, it is over as well when
    /// its claim is not one this worker has given out and not got back: it
    /// ended with the worker that gave it out, or in this one. By the claim and
    /// not by the time, as the device's clock may have been set since.
    pub fn is_stale(&self) -> bool {
        let of_an_ended_worker = || {
            crate::host_database::only_writer()
                && !self
                    .claim_id
                    .as_ref()
                    .is_some_and(|id| GIVEN_OUT.with_borrow(|claims| claims.contains(id)))
        };
        self.row.status == ObjectStatus::Pending
            && (self.row.uploaded_at < pending_reservation_cutoff() || of_an_ended_worker())
    }

    /// Every blob this row may have caused to be stored — what must be
    /// deleted from storage once the row is gone: the one it serves; its
    /// object key, where a row from before migration 005 kept its bytes and
    /// where an isolate still running the previous release writes a
    /// replacement during a rollout; and the one its latest reservation's
    /// upload writes under [`claim_blob_key`].
    ///
    /// None of them is a blob another row serves. The object key is this
    /// row's own (`(bucket, key)` is unique), and a legacy row serves only
    /// its object key. A claim blob key is minted from a fresh random claim
    /// id and never returned by any API, so it equals another row's key only
    /// if a client uploaded an object whose key spells an unseen UUID in
    /// that position. For a claim id written before 005 the claim blob key
    /// was never written at all — the release that minted it stored at the
    /// object key — so deleting it removes nothing.
    pub fn blobs(&self) -> Vec<String> {
        let mut blobs = vec![self.blob_key()];
        let mut add = |blob: String| {
            if !blobs.contains(&blob) {
                blobs.push(blob);
            }
        };
        add(self.row.key.clone());
        if let Some(claim_id) = &self.claim_id {
            add(claim_blob_key(&self.row.key, claim_id));
        }
        blobs
    }
}

/// [`find_by_bucket_key`], keeping the row's `claim_id` and `blob_key`.
pub async fn find_stored(
    ctx: &dyn Context,
    bucket: &str,
    key: &str,
) -> Result<Option<StoredRow>, WaferError> {
    let records = db_read::list_bounded(
        ctx,
        TABLE,
        bucket_key_filters(bucket, key),
        Bound::UniqueKey("idx_objects_bucket_key on (bucket, key)"),
    )
    .await?;
    records.first().map(stored_row).transpose()
}

/// The row whose id is `id`, or `None` when that object was deleted.
pub async fn find_stored_by_id(
    ctx: &dyn Context,
    id: &str,
) -> Result<Option<StoredRow>, WaferError> {
    match db::get(ctx, TABLE, id).await {
        Ok(record) => stored_row(&record).map(Some),
        Err(e) if e.code == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Which of `ids`, the files a page of shares names (at most
/// [`shares::SHARES_PER_PAGE`]), have a row. One statement, and none for none.
pub(super) async fn existing_ids(
    ctx: &dyn Context,
    ids: &HashSet<&str>,
) -> Result<HashSet<String>, WaferError> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let opts = ListOptions {
        columns: Some(vec!["id".to_string()]),
        filters: vec![Filter {
            field: "id".to_string(),
            operator: FilterOp::In,
            value: serde_json::json!(ids),
        }],
        // `id` is the primary key, so there is at most one row per id.
        limit: None,
        skip_count: true,
        ..Default::default()
    };
    let found = db::list(ctx, TABLE, &opts).await?;
    Ok(found.records.into_iter().map(|record| record.id).collect())
}

/// Decode a record into a [`StoredRow`].
fn stored_row(rec: &Record) -> Result<StoredRow, WaferError> {
    Ok(StoredRow {
        row: ObjectRow::from_record(rec)?,
        claim_id: rec.opt_str_field("claim_id"),
        blob_key: rec.opt_str_field("blob_key"),
    })
}

/// Filters matching row `id` only while it still carries `claim_id` — the
/// claim it was read with, or `None` for a row no reservation has written
/// since migration 004.
fn still_claimed_by(id: &str, claim_id: Option<&str>) -> Vec<Filter> {
    let claim = match claim_id {
        Some(claim_id) => Filter {
            field: "claim_id".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(claim_id.to_string()),
        },
        None => Filter {
            field: "claim_id".to_string(),
            operator: FilterOp::IsNull,
            value: serde_json::Value::Null,
        },
    };
    vec![
        Filter {
            field: "id".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(id.to_string()),
        },
        claim,
    ]
}

/// Claim the key's existing row per [`reserve_upload`]'s rules: take over a
/// stored object or an orphaned reservation, refuse an upload in flight — and
/// refuse, the same way, a row another upload claimed since it was read.
async fn claim_existing(
    ctx: &dyn Context,
    existing: StoredRow,
    claim: &PendingClaim<'_>,
) -> Result<Reservation, ReserveError> {
    let holds_an_object = !existing.is_unfinished_first_upload();
    let is_stale = existing.is_stale();
    let served = holds_an_object.then(|| existing.blob_key());
    let abandoned_blob = existing
        .claim_id
        .as_deref()
        .map(|claim_id| claim_blob_key(&existing.row.key, claim_id))
        .filter(|blob| Some(blob) != served.as_ref());
    let mut superseded_blobs = existing.blobs();
    superseded_blobs.retain(|blob| Some(blob) != abandoned_blob.as_ref());
    let StoredRow { row, claim_id, .. } = existing;
    // Before `row`'s fields move into `replaced`.
    let guards = quota_guards(claim, Some(&row));
    match row.status {
        ObjectStatus::Complete => {}
        ObjectStatus::Pending if is_stale => {}
        ObjectStatus::Pending if row.uploaded_by == claim.uploaded_by => {
            return Err(ReserveError::HeldByOwnEarlierUpload {
                since: row.uploaded_at,
            })
        }
        ObjectStatus::Pending => return Err(ReserveError::Held),
    }
    let replaced = holds_an_object.then_some(ReplacedObject {
        size: row.size,
        content_type: row.content_type,
        status: row.status,
        uploaded_by: row.uploaded_by,
        uploaded_at: row.uploaded_at,
    });
    let mut data = crate::util::json_map(serde_json::json!({
        "size": claim.size,
        "content_type": claim.content_type,
        "status": ObjectStatus::Pending,
        "uploaded_by": claim.uploaded_by,
        "uploaded_at": claim.uploaded_at,
        "updated_at": claim.uploaded_at,
        "claim_id": claim.claim_id,
    }));
    // A replaced object stays the row's blob, and is what readers get, until
    // this upload completes: its bytes are still stored, and a failure puts
    // its row back. The orphan of a first upload has nothing to go on
    // serving: the row names this upload's blob, as a new one would.
    if replaced.is_none() {
        data.insert("blob_key".to_string(), serde_json::json!(claim.blob_key()));
    }
    // Conditional on the row still carrying the claim it was read with: two
    // uploads that both read the same `Complete` row (or the same orphan) must
    // not both take it over, or the row ends up describing whichever wrote
    // last while the other's failure puts values back over an upload in
    // flight. Every reservation writes a fresh random `claim_id`, so the first
    // take-over changes it and the second matches nothing — whatever the two
    // clocks said. On the status it was read with as well: a stale upload that
    // completes after all keeps its claim on the row, whose blob is then the
    // object and not an abandoned one. And conditional on the caps, with this
    // row left out of them: what it held is replaced by what this claim writes.
    let mut unchanged = still_claimed_by(&row.id, claim_id.as_deref());
    unchanged.push(status_is(row.status));
    match db::update_guarded(ctx, TABLE, &unchanged, data, &guards).await? {
        UpdateGuardedResponse::Updated { .. } => {}
        // The guards are checked before the claim filter, so a refusal does
        // not say the row was still as read. When another upload has claimed
        // it since, "another upload holds this key" is the answer that tells
        // the user what to do, so one read decides which to give.
        UpdateGuardedResponse::Refused { guard } => {
            let still_as_read = find_stored(ctx, claim.bucket, claim.key)
                .await?
                .is_some_and(|now| {
                    now.row.id == row.id && now.claim_id == claim_id && now.row.status == row.status
                });
            return Err(if still_as_read {
                refused_by(guard)
            } else {
                ReserveError::Held
            });
        }
        UpdateGuardedResponse::NoMatch => return Err(ReserveError::Held),
    }
    Ok(Reservation {
        id: row.id,
        bucket: claim.bucket.to_string(),
        key: claim.key.to_string(),
        claim_id: claim.claim_id.to_string(),
        blob_key: claim.blob_key(),
        replaced,
        abandoned_blob,
        superseded_blobs,
    })
}

/// What [`insert_reservation`] did.
enum Inserted {
    /// The row was inserted, with this id.
    Created(String),
    /// `(bucket, key)` already has a row; nothing was written.
    KeyTaken,
    /// A quota cap refused the insert; nothing was written.
    Refused(ReserveError),
}

/// Insert the `Pending` row `claim` describes, as a guarded write under
/// [`quota_guards`].
///
/// The id is minted here, so a created row is known by the id it was given.
async fn insert_reservation(
    ctx: &dyn Context,
    claim: &PendingClaim<'_>,
) -> Result<Inserted, WaferError> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = crate::util::now_rfc3339();
    let data = crate::util::json_map(serde_json::json!({
        "id": id,
        "bucket": claim.bucket,
        "key": claim.key,
        "size": claim.size,
        "content_type": claim.content_type,
        "status": ObjectStatus::Pending,
        "uploaded_by": claim.uploaded_by,
        "uploaded_at": claim.uploaded_at,
        "claim_id": claim.claim_id,
        "blob_key": claim.blob_key(),
        "created_at": now,
        "updated_at": now,
    }));
    match db::insert_guarded(ctx, TABLE, data, &quota_guards(claim, None)).await {
        Ok(InsertGuardedResponse::Inserted { .. }) => Ok(Inserted::Created(id)),
        Ok(InsertGuardedResponse::Refused { guard }) => Ok(Inserted::Refused(refused_by(guard))),
        Err(e) if e.code == ErrorCode::AlreadyExists => Ok(Inserted::KeyTaken),
        Err(e) => Err(e),
    }
}

/// The refusal [`release_reservation`] answers when the row no longer carries
/// the reservation's `claim_id`: another upload took the key over after the
/// reservation went stale ([`StoredRow::is_stale`]), the uploader's
/// sweep removed it, or the object or its bucket was deleted meanwhile.
/// Whichever it was, the row is not this reservation's to put back or delete.
fn claim_lost() -> WaferError {
    WaferError::new(
        ErrorCode::Aborted,
        "the upload's reservation of this key was taken over",
    )
}

/// Give up a [`Reservation`] whose storage upload failed: delete the row it
/// claimed, or — when it took over the row of an object that is still stored
/// (`put` failed, so the old blob is in place) — put that row back as it was
/// read, so the blob keeps being described and charged as it was. A stale
/// `Pending` row is as stale again, and the next upload takes it over.
///
/// Only the `claim_id` stays this reservation's. The claim it took the row from
/// is over ([`Reservation::abandoned_blob`]), and this one's blob, which the
/// failed upload may have written, is still named if it could not be deleted.
///
/// Only while the row still carries this reservation's `claim_id`; otherwise
/// [`ErrorCode::Aborted`] and nothing is written, because the row now belongs
/// to whichever upload took it over. The row's shares go only with the row
/// ([`delete_shares_of`]): a claim that was lost, or an object put back, keeps
/// them.
///
/// Putting a replaced object back is not held to the quota caps: its bytes
/// are still stored, and the row describes them whatever the caps say. It can
/// leave the object's uploader over a cap in one case — another user's
/// upload took the row over, the object's uploader stored more in the room
/// that freed, and the take-over then failed. Their next upload is refused
/// until they are back under it.
pub async fn release_reservation(
    ctx: &dyn Context,
    reservation: &Reservation,
) -> Result<(), WaferError> {
    give_back(&reservation.claim_id);
    let mine = still_claimed_by(&reservation.id, Some(&reservation.claim_id));
    let touched = match &reservation.replaced {
        None => {
            let deleted = db::delete_by_filters_count(ctx, TABLE, mine).await?;
            if deleted > 0 {
                delete_shares_of(ctx, &[&reservation.id]).await;
            }
            deleted
        }
        Some(previous) => {
            let data = crate::util::json_map(serde_json::json!({
                "size": previous.size,
                "content_type": previous.content_type,
                "status": previous.status,
                "uploaded_by": previous.uploaded_by,
                "uploaded_at": previous.uploaded_at,
            }));
            db::update_by_filters_count(ctx, TABLE, mine, data).await?
        }
    };
    if touched == 0 {
        return Err(claim_lost());
    }
    Ok(())
}

/// How [`mark_complete`] settled a [`Reservation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// The row still carried this reservation and now records the upload.
    Completed,
    /// The key's row belongs to another upload: this reservation outlived
    /// [`PENDING_RESERVATION_TTL_SECONDS`] and was taken over, or the key was
    /// deleted and claimed again since.
    TakenOver,
    /// The key has no row at all: the object or its bucket was deleted while
    /// the upload was in flight (or the uploader's sweep removed the
    /// reservation). Nothing records the bytes the upload stored.
    Deleted,
}

/// Flip a reservation's [`ObjectStatus::Pending`] row to
/// [`ObjectStatus::Complete`] after its storage upload succeeded — the only
/// thing that settles a [`Reservation`] as a stored object — and point it at
/// the reservation's blob. From then on the reservation's
/// [`Reservation::superseded_blobs`] are named by no row — on disk only once
/// the database is stored there ([`crate::host_database::persist`]).
///
/// Only while the row still carries this reservation's `claim_id`. When it
/// does not, nothing is written, and the key's row is read again to say why:
/// [`Completion::TakenOver`] when another upload holds the key,
/// [`Completion::Deleted`] when nothing does. A database failure is an `Err`,
/// never one of those.
///
/// An `Err` means the upload is not recorded: its row stays `pending`, to be
/// swept once it is stale (`quota::sweep_stale_pending`) or, when it was
/// replacing an object, to go on serving that object. The caller reports it
/// rather than answering `uploaded: true`.
pub async fn mark_complete(
    ctx: &dyn Context,
    reservation: &Reservation,
) -> Result<Completion, WaferError> {
    let completed = complete(ctx, reservation).await;
    give_back(&reservation.claim_id);
    completed
}

/// [`mark_complete`]'s writes.
async fn complete(ctx: &dyn Context, reservation: &Reservation) -> Result<Completion, WaferError> {
    let data = crate::util::json_map(serde_json::json!({
        "status": ObjectStatus::Complete,
        "blob_key": reservation.blob_key,
    }));
    let mine = still_claimed_by(&reservation.id, Some(&reservation.claim_id));
    if db::update_by_filters_count(ctx, TABLE, mine, data).await? > 0 {
        return Ok(Completion::Completed);
    }
    Ok(
        match find_by_bucket_key(ctx, &reservation.bucket, &reservation.key).await? {
            Some(_) => Completion::TakenOver,
            None => Completion::Deleted,
        },
    )
}

/// Delete the shares of objects whose rows were just deleted.
///
/// Tidying, not what ends the links: a share opens the object its `object_id`
/// names, and that object is gone. So a failure is logged and not returned —
/// the delete has happened — and the share stays listed as "File deleted"
/// until its owner removes it.
async fn delete_shares_of(ctx: &dyn Context, object_ids: &[&str]) {
    if let Err(e) = shares::delete_for_objects(ctx, object_ids).await {
        tracing::error!(
            error = %e,
            objects = object_ids.len(),
            "could not remove the share links of deleted objects",
        );
    }
}

/// Delete every object row in `bucket` (bucket-deletion metadata cleanup),
/// and then the shares of the objects those rows were.
pub async fn delete_for_bucket(ctx: &dyn Context, bucket: &str) -> Result<(), WaferError> {
    // Read before the delete, so a file uploaded and shared in a bucket made
    // under the same name since is not among them.
    let shared = shares::object_ids_in_bucket(ctx, bucket).await;
    db::delete_by_field(
        ctx,
        TABLE,
        "bucket",
        serde_json::Value::String(bucket.to_string()),
    )
    .await?;
    match shared {
        Ok(ids) => {
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            delete_shares_of(ctx, &ids).await;
        }
        Err(e) => tracing::error!(
            error = %e,
            bucket,
            "could not list the share links of a deleted bucket; they stay, naming no file",
        ),
    }
    Ok(())
}

/// Delete `stored`'s row only while it is as it was read: the same
/// reservation's `claim_id` and the same status. `false` when it has changed
/// since — taken over, completed or put back — so the blobs the caller
/// deletes from what it read may not be all the row names, and the caller
/// reads it again. The object's shares go once its row has
/// ([`delete_shares_of`]), and stay when it has not.
pub async fn delete_if_unchanged(
    ctx: &dyn Context,
    stored: &StoredRow,
) -> Result<bool, WaferError> {
    let mut unchanged = still_claimed_by(&stored.row.id, stored.claim_id.as_deref());
    unchanged.push(status_is(stored.row.status));
    if db::delete_by_filters_count(ctx, TABLE, unchanged).await? == 0 {
        return Ok(false);
    }
    delete_shares_of(ctx, &[&stored.row.id]).await;
    Ok(true)
}

/// Test helper: delete the object row for `(bucket, key)` outright and leave
/// its shares: a concurrent request's delete as far as an upload's row goes,
/// and a delete whose share clean-up failed.
#[cfg(test)]
pub async fn delete_by_bucket_key(
    ctx: &dyn Context,
    bucket: &str,
    key: &str,
) -> Result<i64, WaferError> {
    db::delete_by_filters_count(ctx, TABLE, bucket_key_filters(bucket, key)).await
}

/// Up to `limit` from `offset` of the `pending`-status rows of `user_id` that
/// may be stale, oldest first: those older than
/// [`PENDING_RESERVATION_TTL_SECONDS`], or, where a row's claim says it
/// ([`StoredRow::is_stale`]), all of them. Both kinds of `pending` row are among
/// them ([`StoredRow::is_unfinished_first_upload`]);
/// `quota::sweep_stale_pending` says which it deletes.
pub async fn list_maybe_stale(
    ctx: &dyn Context,
    user_id: &str,
    limit: u32,
    offset: i64,
) -> Result<Vec<StoredRow>, WaferError> {
    let mut filters = vec![
        Filter {
            field: "uploaded_by".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(user_id.to_string()),
        },
        status_is(ObjectStatus::Pending),
    ];
    if !crate::host_database::only_writer() {
        filters.push(Filter {
            field: "uploaded_at".to_string(),
            operator: FilterOp::LessThan,
            value: serde_json::Value::String(pending_reservation_cutoff()),
        });
    }
    let opts = ListOptions {
        filters,
        // The id settles ties, so consecutive pages neither repeat nor skip.
        sort: ["uploaded_at", "id"]
            .map(|field| SortField {
                field: field.to_string(),
                desc: false,
            })
            .to_vec(),
        limit: Some(limit),
        offset,
        skip_count: true,
        ..Default::default()
    };
    db::list(ctx, TABLE, &opts)
        .await?
        .records
        .iter()
        .map(stored_row)
        .collect()
}

/// Search `user_id`'s `complete` objects whose key contains `query` —
/// literally, ASCII case ignored (`FilterOp::ContainsIgnoreCase`) — newest
/// upload first.
pub async fn search_completed(
    ctx: &dyn Context,
    user_id: &str,
    query: &str,
    limit: u32,
    offset: i64,
) -> Result<Page<ObjectRow>, WaferError> {
    let opts = ListOptions {
        filters: vec![
            Filter {
                field: "key".to_string(),
                operator: FilterOp::ContainsIgnoreCase,
                value: serde_json::Value::String(query.to_string()),
            },
            // Only show the current user's files
            Filter {
                field: "uploaded_by".to_string(),
                operator: FilterOp::Equal,
                value: serde_json::Value::String(user_id.to_string()),
            },
            // Exclude pending uploads
            Filter {
                field: "status".to_string(),
                operator: FilterOp::Equal,
                value: serde_json::Value::String("complete".to_string()),
            },
        ],
        sort: vec![SortField {
            field: "uploaded_at".to_string(),
            desc: true,
        }],
        limit: Some(limit),
        offset,
        skip_count: false,
        ..Default::default()
    };
    Page::try_decode(db::list(ctx, TABLE, &opts).await?, ObjectRow::from_record)
}

/// One page of the object rows in `bucket` whose key starts with `prefix`
/// (every row when it is empty), sorted by `key` ascending — the objects
/// `GET /b/storage/api/buckets/{name}/objects` lists. The prefix is
/// literal and case-sensitive on every backend ([`FilterOp::StartsWith`]):
/// object keys are case-sensitive, so `a/B` does not list `a/b.txt`, and no
/// character in it is a wildcard.
pub async fn list_page_for_bucket(
    ctx: &dyn Context,
    bucket: &str,
    prefix: &str,
    limit: u32,
    offset: i64,
) -> Result<Page<ObjectRow>, WaferError> {
    let mut filters = vec![Filter {
        field: "bucket".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::Value::String(bucket.to_string()),
    }];
    if !prefix.is_empty() {
        filters.push(Filter {
            field: "key".to_string(),
            operator: FilterOp::StartsWith,
            value: serde_json::Value::String(prefix.to_string()),
        });
    }
    let opts = ListOptions {
        filters,
        sort: vec![SortField {
            field: "key".to_string(),
            desc: false,
        }],
        limit: Some(limit),
        offset,
        skip_count: false,
        ..Default::default()
    };
    Page::try_decode(db::list(ctx, TABLE, &opts).await?, ObjectRow::from_record)
}

/// List up to `limit` object rows in `bucket`, sorted by `key` ascending
/// (the SSR object-browser order).
pub async fn list_for_bucket(
    ctx: &dyn Context,
    bucket: &str,
    limit: u32,
) -> Result<Page<ObjectRow>, WaferError> {
    let opts = ListOptions {
        filters: vec![Filter {
            field: "bucket".to_string(),
            operator: FilterOp::Equal,
            value: serde_json::Value::String(bucket.to_string()),
        }],
        sort: vec![SortField {
            field: "key".to_string(),
            desc: false,
        }],
        limit: Some(limit),
        ..Default::default()
    };
    Page::try_decode(db::list(ctx, TABLE, &opts).await?, ObjectRow::from_record)
}

/// Object counts per bucket for the given bucket names, via a single
/// GROUP BY aggregate (one row per bucket) — avoids an N+1 `db::count` per
/// bucket. Counts ALL rows in each bucket regardless of `uploaded_by` or
/// status, matching the previous per-bucket `db::count` semantics. Buckets
/// with zero objects are simply absent from the returned map.
pub async fn count_by_bucket(
    ctx: &dyn Context,
    bucket_names: &[String],
) -> Result<HashMap<String, i64>, WaferError> {
    let names: Vec<serde_json::Value> = bucket_names
        .iter()
        .map(|s| serde_json::Value::String(s.clone()))
        .collect();
    let req = wire::AggregateRequest {
        collection: TABLE.to_string(),
        select_columns: vec!["bucket".into()],
        aggregates: vec![wire::AggregateColumnDef::Count {
            alias: "cnt".into(),
        }],
        filters: vec![wire::FilterNode::Leaf(wire::FilterDef {
            field: "bucket".into(),
            operator: "in".into(),
            value: serde_json::Value::Array(names),
            column: None,
        })],
        group_by: vec![wire::GroupByDef::Column("bucket".into())],
        sort: vec![],
        limit: 0,
        having: vec![],
        offset: 0,
    };
    let rows = db::aggregate(ctx, req).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let bucket = r.data.get("bucket").and_then(|v| v.as_str())?.to_string();
            let cnt = r.i64_field("cnt");
            Some((bucket, cnt))
        })
        .collect())
}

/// Number of `complete` object rows (admin stats).
pub async fn count_completed(ctx: &dyn Context) -> Result<i64, WaferError> {
    db::count(ctx, TABLE, &complete_filter()).await
}

/// `SUM(size)` over `complete` object rows (admin stats).
pub async fn sum_size_completed(ctx: &dyn Context) -> Result<f64, WaferError> {
    db::sum(ctx, TABLE, "size", &complete_filter()).await
}

/// Number of object rows uploaded by `user_id` (quota accounting —
/// includes `pending` reservations).
pub async fn count_for_uploader(ctx: &dyn Context, user_id: &str) -> Result<i64, WaferError> {
    db::count(ctx, TABLE, &owned_objects_filter(user_id)).await
}

/// Test helper: number of object rows `user_id` uploaded into `bucket` — the
/// rows [`reserve_upload`]'s file-count guard counts, `pending` reservations
/// included.
#[cfg(test)]
pub async fn count_for_uploader_in_bucket(
    ctx: &dyn Context,
    user_id: &str,
    bucket: &str,
) -> Result<i64, WaferError> {
    let mut filters = owned_objects_filter(user_id);
    filters.push(Filter {
        field: "bucket".to_string(),
        operator: FilterOp::Equal,
        value: serde_json::Value::String(bucket.to_string()),
    });
    db::count(ctx, TABLE, &filters).await
}

/// `SUM(size)` over the rows uploaded by `user_id` (quota accounting —
/// includes `pending` reservations; no row materialization).
pub async fn sum_size_for_uploader(ctx: &dyn Context, user_id: &str) -> Result<f64, WaferError> {
    db::sum(ctx, TABLE, "size", &owned_objects_filter(user_id)).await
}

/// Test-fixture seeding: insert a raw row map exactly as given (no stamped
/// columns), so tests control the precise row shape.
#[cfg(test)]
pub async fn seed(
    ctx: &dyn Context,
    data: HashMap<String, serde_json::Value>,
) -> Result<ObjectRow, WaferError> {
    ObjectRow::from_record(&db::create(ctx, TABLE, data).await?)
}

/// Test helper: every object row, unfiltered.
#[cfg(test)]
pub async fn list_all(ctx: &dyn Context) -> Result<Vec<ObjectRow>, WaferError> {
    db_read::list_every(ctx, TABLE, vec![])
        .await?
        .iter()
        .map(ObjectRow::from_record)
        .collect()
}

/// Test helper: give the key's row a fresh `claim_id`, as another upload's
/// reservation of it does.
#[cfg(test)]
pub async fn reclaim(ctx: &dyn Context, bucket: &str, key: &str) -> Result<i64, WaferError> {
    db::update_by_filters_count(
        ctx,
        TABLE,
        bucket_key_filters(bucket, key),
        crate::util::json_map(serde_json::json!({ "claim_id": uuid::Uuid::new_v4().to_string() })),
    )
    .await
}

/// Test helper: set the `uploaded_at` of the key's row, to age a reservation.
#[cfg(test)]
pub async fn backdate_upload(
    ctx: &dyn Context,
    bucket: &str,
    key: &str,
    uploaded_at: &str,
) -> Result<i64, WaferError> {
    db::update_by_filters_count(
        ctx,
        TABLE,
        bucket_key_filters(bucket, key),
        crate::util::json_map(serde_json::json!({ "uploaded_at": uploaded_at })),
    )
    .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(data: &[(&str, serde_json::Value)]) -> Record {
        Record {
            id: "o1".to_string(),
            data: data
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    #[test]
    fn from_record_decodes_the_whole_row() {
        let row = ObjectRow::from_record(&record(&[
            ("bucket", json!("photos")),
            ("key", json!("nested/a.png")),
            ("size", json!(1024)),
            ("content_type", json!("image/png")),
            ("status", json!(ObjectStatus::Complete)),
            ("uploaded_by", json!("alice")),
            ("uploaded_at", json!("2026-05-06T10:00:00Z")),
            ("created_at", json!("2026-05-06T10:00:00Z")),
            ("updated_at", json!("2026-05-06T10:00:01Z")),
        ]))
        .expect("the row decodes");
        assert_eq!(
            row,
            ObjectRow {
                id: "o1".to_string(),
                bucket: "photos".to_string(),
                key: "nested/a.png".to_string(),
                size: 1024,
                content_type: "image/png".to_string(),
                status: ObjectStatus::Complete,
                uploaded_by: "alice".to_string(),
                uploaded_at: "2026-05-06T10:00:00Z".to_string(),
                created_at: "2026-05-06T10:00:00Z".to_string(),
                updated_at: "2026-05-06T10:00:01Z".to_string(),
            }
        );
    }

    /// `size` is `INTEGER` in the schema but a TEXT-typed backend hands it
    /// back as a string. `i64_field` takes both, so a TEXT-stored size still
    /// counts toward the user's quota instead of reading as zero — the same
    /// class of bug as B13's `public`, on the column that decides whether an
    /// upload is admitted.
    #[test]
    fn from_record_reads_a_text_stored_size() {
        assert_eq!(
            ObjectRow::from_record(&record(&[("size", json!("2048"))]))
                .expect("the row decodes")
                .size,
            2048
        );
        assert_eq!(
            ObjectRow::from_record(&record(&[("size", json!(2048))]))
                .expect("the row decodes")
                .size,
            2048
        );
        assert_eq!(
            ObjectRow::from_record(&record(&[]))
                .expect("the row decodes")
                .size,
            0
        );
    }

    /// `status` decides whether an object is a completed upload or an
    /// in-flight reservation — quota counts both, search and the admin stats
    /// count only `complete`. A row holding anything else belongs to neither
    /// set, so it is a decode failure naming the row, not a value the block
    /// carries around and compares against two literals.
    #[test]
    fn a_status_outside_the_set_is_refused_and_names_the_row() {
        for stored in ["complete", "pending"] {
            assert!(ObjectRow::from_record(&record(&[("status", json!(stored))])).is_ok());
        }
        // An unset column is what the DDL's `DEFAULT 'complete'` produces.
        assert_eq!(
            ObjectRow::from_record(&record(&[]))
                .expect("an unset status decodes")
                .status,
            ObjectStatus::Complete
        );

        let err = ObjectRow::from_record(&record(&[("status", json!("half"))]))
            .expect_err("a status outside the set must not decode");
        assert_eq!(err.code, wafer_run::ErrorCode::Internal);
        assert!(err.message.contains("o1"), "{}", err.message);
        assert!(err.message.contains("status"), "{}", err.message);
        assert!(err.message.contains("half"), "{}", err.message);
    }

    /// A claim's blob key keeps the object's directory and file name and puts
    /// the claim in front of the name, so it splits back into one
    /// `(key, claim)` pair and keeps the extension a content type is guessed
    /// from.
    #[test]
    fn a_claims_blob_key_prefixes_the_file_name_with_the_claim() {
        assert_eq!(claim_blob_key("a.png", "c1"), "c1~a.png");
        assert_eq!(
            claim_blob_key("reports/2026/q3.pdf", "c1"),
            "reports/2026/c1~q3.pdf"
        );
    }

    /// A blob key reads back as the object key it stores, whatever the
    /// directory; a name whose prefix is not a claim id is left alone.
    #[test]
    fn a_blob_key_reads_back_as_its_object_key() {
        let claim = "22d8ce89-8a0f-47ac-b57a-19b31dd5f104";
        for key in [
            "a.png",
            "nested/b report.png",
            "x~y.txt",
            "dir/not-a-uuid~z",
        ] {
            assert_eq!(
                object_key_of_blob(&claim_blob_key(key, claim)),
                key,
                "{key}"
            );
            assert_eq!(
                object_key_of_blob(key),
                key,
                "an unclaimed key stands: {key}"
            );
        }
    }

    /// A take-over is conditional on the claim the row was read with, not on
    /// a timestamp.
    ///
    /// The condition used to be the row's `updated_at`, and a claim stamps
    /// `updated_at` with its own `uploaded_at` — taken at the START of
    /// `reserve_upload`, on whatever clock the isolate has. A second upload
    /// that read the row before the first one's claim landed could therefore
    /// find the claim's stamp EQUAL to the one it read (same millisecond, or
    /// two clocks that disagree) and take the row too: two uploads in flight
    /// on one row. Pinning the first claim's stamp to the value both read is
    /// that collision, forced.
    #[tokio::test]
    async fn a_second_take_over_from_the_same_read_is_refused_whatever_the_clocks_say() {
        let ctx = crate::test_support::TestContext::with_files().await;
        let read_at = "2026-05-06T10:00:01Z";
        seed(
            &ctx,
            crate::util::json_map(json!({
                "bucket": "assets",
                "key": "same.txt",
                "size": 3,
                "status": ObjectStatus::Complete,
                "uploaded_by": "alice",
                "uploaded_at": "2026-05-06T10:00:00Z",
                "created_at": "2026-05-06T10:00:00Z",
                "updated_at": read_at,
            })),
        )
        .await
        .expect("seed a stored object");
        let first_read = find_stored(&ctx, "assets", "same.txt")
            .await
            .expect("read")
            .expect("the row");
        let second_read = find_stored(&ctx, "assets", "same.txt")
            .await
            .expect("read")
            .expect("the row");

        let quota = QuotaConfig::effective_default();
        let a = PendingClaim {
            bucket: "assets",
            key: "same.txt",
            size: 5,
            content_type: "text/plain",
            uploaded_by: "alice",
            uploaded_at: read_at,
            claim_id: "claim-a",
            quota: &quota,
        };
        claim_existing(&ctx, first_read, &a)
            .await
            .expect("the first take-over claims the row");

        let b = PendingClaim {
            uploaded_at: read_at,
            claim_id: "claim-b",
            size: 9,
            ..a
        };
        let second = claim_existing(&ctx, second_read, &b).await;

        assert!(
            matches!(second, Err(ReserveError::Held)),
            "the row was claimed since it was read: {second:?}"
        );
        let row = find_stored(&ctx, "assets", "same.txt")
            .await
            .expect("read")
            .expect("the row");
        assert_eq!(
            (row.row.size, row.claim_id.as_deref()),
            (5, Some("claim-a")),
            "the row still describes the first claim"
        );
    }

    /// A stale upload that completes between another's read of the row and its
    /// take-over keeps the key: the blob of its claim is the object by then.
    #[tokio::test]
    async fn a_stale_upload_that_completes_after_all_is_not_taken_over() {
        let ctx = crate::test_support::TestContext::with_files().await;
        let quota = QuotaConfig::effective_default();
        let slow = reserve_upload(&ctx, "assets", "a.txt", 5, "text/plain", "alice", &quota)
            .await
            .expect("the slow upload's");
        backdate_upload(&ctx, "assets", "a.txt", "2026-01-01T00:00:00Z")
            .await
            .expect("age it");
        let stored = || async {
            find_stored(&ctx, "assets", "a.txt")
                .await
                .expect("read")
                .expect("the row")
        };
        let read_before = stored().await;
        assert_eq!(
            mark_complete(&ctx, &slow).await.expect("complete"),
            Completion::Completed
        );

        let claim = PendingClaim {
            bucket: "assets",
            key: "a.txt",
            size: 9,
            content_type: "text/plain",
            uploaded_by: "alice",
            uploaded_at: &crate::util::now_rfc3339(),
            claim_id: "later-claim",
            quota: &quota,
        };
        let taken = claim_existing(&ctx, read_before, &claim).await;

        assert!(matches!(taken, Err(ReserveError::Held)), "{taken:?}");
        let now = stored().await;
        assert_eq!(
            (now.row.status, now.blob_key()),
            (ObjectStatus::Complete, slow.blob_key)
        );
    }

    /// A take-over refused by a cap after another upload claimed the row
    /// since it was read answers `Held` — retry once that upload settles —
    /// not the quota refusal: the guards are checked before the claim filter,
    /// so the refusal alone does not say the row was still as read.
    #[tokio::test]
    async fn a_refused_take_over_of_a_row_claimed_since_it_was_read_is_held() {
        let ctx = crate::test_support::TestContext::with_files().await;
        seed(
            &ctx,
            crate::util::json_map(json!({
                "bucket": "assets",
                "key": "same.txt",
                "size": 3,
                "status": ObjectStatus::Complete,
                "uploaded_by": "alice",
                "uploaded_at": "2026-05-06T10:00:00Z",
            })),
        )
        .await
        .expect("seed a stored object");
        let stale_read = find_stored(&ctx, "assets", "same.txt")
            .await
            .expect("read")
            .expect("the row");
        reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            4,
            "text/plain",
            "carol",
            &QuotaConfig::effective_default(),
        )
        .await
        .expect("carol takes the row over");

        let tiny = QuotaConfig {
            max_storage_bytes: 1,
            ..QuotaConfig::effective_default()
        };
        let bob = PendingClaim {
            bucket: "assets",
            key: "same.txt",
            size: 9,
            content_type: "text/plain",
            uploaded_by: "bob",
            uploaded_at: "2026-05-06T10:00:02Z",
            claim_id: "claim-bob",
            quota: &tiny,
        };
        let refused = claim_existing(&ctx, stale_read, &bob).await;

        assert!(
            matches!(refused, Err(ReserveError::Held)),
            "carol's upload holds the key: {refused:?}"
        );
    }

    /// The same when the upload the row was read with has completed since: the
    /// claim on the row is still the one read, and its status is not.
    #[tokio::test]
    async fn a_refused_take_over_of_a_row_completed_since_it_was_read_is_held() {
        let ctx = crate::test_support::TestContext::with_files().await;
        let quota = QuotaConfig::effective_default();
        let slow = reserve_upload(&ctx, "assets", "a.txt", 5, "text/plain", "alice", &quota)
            .await
            .expect("the slow upload's");
        backdate_upload(&ctx, "assets", "a.txt", "2026-01-01T00:00:00Z")
            .await
            .expect("age it");
        let stale_read = find_stored(&ctx, "assets", "a.txt")
            .await
            .expect("read")
            .expect("the row");
        mark_complete(&ctx, &slow).await.expect("complete");

        let bob = PendingClaim {
            bucket: "assets",
            key: "a.txt",
            size: 9,
            content_type: "text/plain",
            uploaded_by: "bob",
            uploaded_at: "2026-05-06T10:00:02Z",
            claim_id: "claim-bob",
            quota: &QuotaConfig {
                max_storage_bytes: 1,
                ..quota
            },
        };
        let refused = claim_existing(&ctx, stale_read, &bob).await;

        assert!(matches!(refused, Err(ReserveError::Held)), "{refused:?}");
    }

    /// A claim is this worker's while its upload runs, and no longer.
    #[tokio::test]
    async fn an_upload_that_ended_leaves_no_claim_given_out() {
        crate::host_database::kept_in_memory(|| Box::pin(std::future::ready(Ok(()))));
        let given_out = || GIVEN_OUT.with_borrow(HashSet::len);
        let ctx = crate::test_support::TestContext::with_files().await;
        let failing = crate::test_support::FailingDbOpContext::new(
            ctx.clone(),
            vec![("database.update_where_count", TABLE)],
        );
        let quota = QuotaConfig::effective_default();
        let reserve = |key| reserve_upload(&ctx, "assets", key, 5, "text/plain", "alice", &quota);

        for (key, completes, releases) in [
            ("complete.txt", &ctx as &dyn Context, false),
            ("not-recorded.txt", &failing, false),
            ("not-stored.txt", &ctx, true),
        ] {
            let reservation = reserve(key).await.expect(key);
            assert_eq!(given_out(), 1, "{key}");
            assert!(matches!(
                reserve(key).await,
                Err(ReserveError::HeldByOwnEarlierUpload { .. })
            ));
            assert_eq!(given_out(), 1, "the refused one gave its own back: {key}");
            if releases {
                release_reservation(completes, &reservation)
                    .await
                    .expect(key);
            } else {
                let _ = mark_complete(completes, &reservation).await;
            }
            assert_eq!(given_out(), 0, "{key}");
        }
        reserve("not-recorded.txt")
            .await
            .expect("the key of an upload that was not recorded is free");
    }

    /// The claim is this worker's until the row says that the upload is
    /// complete: without it the row would read as one of an ended worker, and
    /// another upload could take the key.
    #[tokio::test]
    async fn a_claim_is_given_back_only_once_the_row_is_complete() {
        crate::host_database::kept_in_memory(|| Box::pin(std::future::ready(Ok(()))));
        let ctx = crate::test_support::TestContext::with_files().await;
        let quota = QuotaConfig::effective_default();
        let reservation = reserve_upload(&ctx, "assets", "a", 5, "text/plain", "alice", &quota)
            .await
            .expect("reserve");
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let at_the_write = seen.clone();
        let observed = crate::test_support::AfterDbOpContext::new(
            ctx.clone(),
            "database.update_where_count",
            TABLE,
            async move {
                at_the_write.store(
                    GIVEN_OUT.with_borrow(HashSet::len),
                    std::sync::atomic::Ordering::SeqCst,
                );
            },
        );

        mark_complete(&observed, &reservation)
            .await
            .expect("complete");

        assert!(observed.fired());
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(GIVEN_OUT.with_borrow(HashSet::len), 0);
    }

    /// Which rows are a first upload that never completed, and so hold no
    /// object.
    #[test]
    fn only_a_row_naming_its_own_claims_blob_is_an_unfinished_first_upload() {
        let row = |status, claim_id: Option<&str>, blob_key: Option<&str>| {
            stored_row(&record(&[
                ("key", json!("a/b.txt")),
                ("status", json!(status)),
                ("claim_id", json!(claim_id)),
                ("blob_key", json!(blob_key)),
            ]))
            .expect("a row")
            .is_unfinished_first_upload()
        };
        let (pending, complete) = (ObjectStatus::Pending, ObjectStatus::Complete);
        let own = claim_blob_key("a/b.txt", "c2");
        let earlier = claim_blob_key("a/b.txt", "c1");

        assert!(row(pending, Some("c2"), Some(&own)), "a first upload");
        assert!(!row(complete, Some("c2"), Some(&own)), "a stored object");
        assert!(
            !row(pending, Some("c2"), Some(&earlier)),
            "a replacement: the row names the object it replaces"
        );
        assert!(
            !row(pending, Some("c2"), None),
            "a replacement of an object stored at its own key"
        );
        assert!(
            !row(pending, None, None),
            "no claim recorded: it may be a replacement"
        );
        assert!(!row(complete, None, None), "a stored object without either");
    }

    /// A reservation settles only the row it still holds.
    ///
    /// A reservation past [`PENDING_RESERVATION_TTL_SECONDS`] is an orphan to
    /// every other upload, which takes the row over. If the first upload then
    /// finishes, its `mark_complete` must not flip the NEW upload's row to
    /// `Complete` while that upload's bytes are still in flight, and its
    /// `release_reservation` must not delete the row out from under it — both
    /// used to act on the row id alone.
    #[tokio::test]
    async fn a_superseded_reservation_neither_completes_nor_releases_the_row() {
        let ctx = crate::test_support::TestContext::with_files().await;
        let alice = reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            5,
            "text/plain",
            "alice",
            &crate::blocks::files::models::QuotaConfig::effective_default(),
        )
        .await
        .expect("alice reserves");
        // Alice's upload stalls past the TTL.
        let stale = (chrono::Utc::now()
            - chrono::Duration::seconds(2 * PENDING_RESERVATION_TTL_SECONDS))
        .to_rfc3339();
        db::update(
            &ctx,
            TABLE,
            &alice.id,
            crate::util::json_map(json!({ "uploaded_at": stale })),
        )
        .await
        .expect("age alice's reservation");
        let bob = reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            9,
            "text/csv",
            "bob",
            &crate::blocks::files::models::QuotaConfig::effective_default(),
        )
        .await
        .expect("bob takes over the orphan");
        assert_eq!(bob.id, alice.id, "one key, one row");

        let completed = mark_complete(&ctx, &alice).await.expect("the row is read");
        let released = release_reservation(&ctx, &alice).await;

        assert_eq!(
            completed,
            Completion::TakenOver,
            "alice no longer holds the row"
        );
        assert_eq!(
            released.map_err(|e| e.code),
            Err(ErrorCode::Aborted),
            "alice no longer holds the row"
        );
        let rows = list_all(&ctx).await.expect("rows");
        assert_eq!(rows.len(), 1, "bob's reservation must not be deleted");
        assert_eq!(
            (rows[0].status, rows[0].uploaded_by.as_str(), rows[0].size),
            (ObjectStatus::Pending, "bob", 9),
            "bob's upload is still in flight and must stay so"
        );

        assert_eq!(
            mark_complete(&ctx, &bob).await.expect("the row is read"),
            Completion::Completed,
            "bob settles his own reservation"
        );
    }

    /// A key held by the uploader's OWN fresh reservation is refused with
    /// what holds it, not as someone else's upload.
    #[tokio::test]
    async fn a_key_held_by_the_uploaders_own_reservation_says_so() {
        let ctx = crate::test_support::TestContext::with_files().await;
        let first = reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            5,
            "text/plain",
            "alice",
            &crate::blocks::files::models::QuotaConfig::effective_default(),
        )
        .await
        .expect("alice reserves");
        let began = find_by_bucket_key(&ctx, "assets", "same.txt")
            .await
            .expect("read")
            .expect("the row")
            .uploaded_at;

        let own = reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            5,
            "text/plain",
            "alice",
            &crate::blocks::files::models::QuotaConfig::effective_default(),
        )
        .await;
        let other = reserve_upload(
            &ctx,
            "assets",
            "same.txt",
            5,
            "text/plain",
            "bob",
            &crate::blocks::files::models::QuotaConfig::effective_default(),
        )
        .await;

        match own {
            Err(ReserveError::HeldByOwnEarlierUpload { since }) => assert_eq!(since, began),
            other => panic!("alice's own reservation holds the key: {other:?}"),
        }
        assert!(
            matches!(other, Err(ReserveError::Held)),
            "bob is told another upload holds it: {other:?}"
        );
        assert_eq!(
            mark_complete(&ctx, &first).await.expect("the row is read"),
            Completion::Completed,
            "neither refusal touched alice's reservation"
        );
    }
}
