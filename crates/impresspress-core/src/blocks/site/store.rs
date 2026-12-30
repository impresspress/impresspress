//! The files of the site: their content in the storage folder [`FOLDER`],
//! each under its SHA-256, and `impresspress__site__files` with a row for each.
//!
//! The rows say what the store holds, so that nobody lists it or asks it for a
//! file that may not be there. A row's `stored` is 1 once the content is
//! written, and 0 again when a read finds something else in its place. That a
//! read finds nothing does not count: a store can take a while to show what it
//! was given.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::json;
use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::OnConflict,
};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{
    config::{self, MOST_FILE_BYTES},
    versions::{self, FileEntry},
    SiteShared, Writing,
};
use crate::{
    blocks::errors::db_failed,
    db_read::{self, Bound},
    stored_content,
    util::{json_map, sha256_hex, RecordExt},
};

pub const TABLE: &str = "impresspress__site__files";

/// The storage folder, in the block's own namespace.
pub const FOLDER: &str = "files";

/// How long a file that no version names stays after somebody wanted it last.
const KEPT_UNNAMED: Duration = Duration::hours(24);

/// `at` as the tables hold it: always the same number of digits, so that the
/// texts sort as the times do.
pub(super) fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Store `bytes`, whose SHA-256 is `sha256`, for a version to come.
pub async fn put(
    ctx: &dyn Context,
    shared: &SiteShared,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), WaferError> {
    let refused = |why: &str| Err(WaferError::new(ErrorCode::InvalidArgument, why));
    if sha256_hex(bytes) != sha256 {
        return refused("the content has another SHA-256 than the one it was sent under");
    }
    let limits = config::limits(ctx).await?;
    let size = bytes.len() as u64;
    if bytes.len() > limits.max_file_bytes || size > limits.max_site_bytes {
        return refused("the file is larger than a file of this site can be");
    }

    let writing = shared.writing.lock().await;
    make_room(ctx, &writing, sha256, size, limits.max_site_bytes).await?;
    let now = timestamp(Utc::now());
    let row = [
        ("id", json!(sha256)),
        ("size", json!(size)),
        ("stored", json!(0)),
        ("wanted_at", json!(now)),
        ("created_at", json!(now)),
        ("updated_at", json!(now)),
    ];
    db::upsert(
        ctx,
        TABLE,
        row.map(|(name, value)| (name.to_string(), value)).into(),
        vec!["id".into()],
        OnConflict::SetColumns(vec![
            "stored".into(),
            "wanted_at".into(),
            "updated_at".into(),
        ]),
    )
    .await
    .map_err(|e| db_failed("site: note a file", e))?;
    stored_content::put(ctx, FOLDER, sha256, bytes, MOST_FILE_BYTES).await?;
    mark(ctx, sha256, true).await
}

/// The content of the file `sha256`.
///
/// The error's code is as in [`stored_content`]. When something else is stored
/// in its place, the file loses its mark, and so the next publication of it
/// asks for it again.
pub async fn get(ctx: &dyn Context, sha256: &str) -> Result<Vec<u8>, WaferError> {
    let read = stored_content::get(ctx, FOLDER, sha256, MOST_FILE_BYTES).await;
    if matches!(&read, Err(e) if e.code == ErrorCode::DataLoss) {
        if let Err(e) = mark(ctx, sha256, false).await {
            tracing::warn!(sha256, error = %e, "site: a damaged file kept its mark");
        }
    }
    read
}

async fn mark(ctx: &dyn Context, sha256: &str, stored: bool) -> Result<(), WaferError> {
    let change = json!({ "stored": i64::from(stored), "updated_at": timestamp(Utc::now()) });
    db::update(ctx, TABLE, sha256, json_map(change))
        .await
        .map(drop)
        .map_err(|e| db_failed("site: mark a file", e))
}

/// Which of `files` are stored, with their sizes, by SHA-256. Those are wanted
/// from now on, so a clean-up leaves them until the publication is through.
pub(super) async fn want(
    ctx: &dyn Context,
    files: &[FileEntry],
) -> Result<HashMap<String, u64>, WaferError> {
    let ids: HashSet<&str> = files.iter().map(|file| file.sha256.as_str()).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids: Vec<&str> = ids.into_iter().collect();
    let stored = || {
        vec![
            Filter {
                field: "id".into(),
                operator: FilterOp::In,
                value: json!(ids),
            },
            Filter {
                field: "stored".into(),
                operator: FilterOp::Equal,
                value: json!(1),
            },
        ]
    };
    let now = timestamp(Utc::now());
    let wanted = json!({ "wanted_at": now, "updated_at": now });
    db::update_by_filters(ctx, TABLE, stored(), json_map(wanted))
        .await
        .map_err(|e| db_failed("site: want files", e))?;
    let rows = db_read::list_bounded(
        ctx,
        TABLE,
        stored(),
        Bound::OnePer("file of one version, of which the settings allow 2,000"),
    )
    .await
    .map_err(|e| db_failed("site: read which files are stored", e))?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id.clone(), row.u64_field("size")))
        .collect())
}

/// Make room for the file `sha256` of `size` bytes among those no version
/// names. Together they have at most `most` bytes, so uploads that nobody
/// finished do not pile up. The ones wanted longest ago go.
async fn make_room(
    ctx: &dyn Context,
    writing: &Writing<'_>,
    sha256: &str,
    size: u64,
    most: u64,
) -> Result<(), WaferError> {
    let all = db::sum(ctx, TABLE, "size", &[])
        .await
        .map_err(|e| db_failed("site: add up the files", e))?;
    if all + size as f64 <= most as f64 {
        return Ok(());
    }
    let named = versions::named_files(ctx).await?;
    if named.contains(sha256) {
        return Ok(());
    }
    let mut unnamed = db_read::list_every(ctx, TABLE, Vec::new())
        .await
        .map_err(|e| db_failed("site: read the files", e))?;
    unnamed.retain(|row| row.id != sha256 && !named.contains(&row.id));
    unnamed.sort_by(|a, b| a.str_field("wanted_at").cmp(b.str_field("wanted_at")));
    let mut taken: u64 = unnamed.iter().map(|row| row.u64_field("size")).sum();
    for row in &unnamed {
        if taken + size <= most {
            break;
        }
        delete(ctx, writing, &row.id).await?;
        taken -= row.u64_field("size");
    }
    Ok(())
}

/// Delete a file that no version names. The mark goes first and the row last:
/// where this stops, the file counts as not stored and its row is still there
/// for the next clean-up.
async fn delete(ctx: &dyn Context, _: &Writing<'_>, sha256: &str) -> Result<(), WaferError> {
    mark(ctx, sha256, false).await?;
    stored_content::delete(ctx, FOLDER, sha256).await?;
    db::delete(ctx, TABLE, sha256)
        .await
        .map_err(|e| db_failed("site: forget a file", e))
}

/// Delete the versions that are too old for *Undo*, and the files that no kept
/// version names and nobody wanted in the 24 hours before `now`.
pub async fn clean_up(
    ctx: &dyn Context,
    shared: &SiteShared,
    now: DateTime<Utc>,
) -> Result<(), WaferError> {
    let writing = shared.writing.lock().await;
    clean_up_held(ctx, &writing, now).await
}

/// [`clean_up`] for whoever has the lock.
pub(super) async fn clean_up_held(
    ctx: &dyn Context,
    writing: &Writing<'_>,
    now: DateTime<Utc>,
) -> Result<(), WaferError> {
    versions::drop_old(ctx, writing).await?;
    let unwanted = Filter {
        field: "wanted_at".into(),
        operator: FilterOp::LessThan,
        value: json!(timestamp(now - KEPT_UNNAMED)),
    };
    let candidates = db_read::list_every(ctx, TABLE, vec![unwanted])
        .await
        .map_err(|e| db_failed("site: read the files", e))?;
    if candidates.is_empty() {
        return Ok(());
    }
    let named = versions::named_files(ctx).await?;
    for row in candidates.iter().filter(|row| !named.contains(&row.id)) {
        delete(ctx, writing, &row.id).await?;
    }
    Ok(())
}
