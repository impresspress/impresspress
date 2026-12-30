//! The files of the site: their content in the storage folder [`FOLDER`],
//! each under its SHA-256, and `impresspress__site__files` with a row for each.
//!
//! The rows say what the store holds, so that nobody lists it or asks it for a
//! file that may not be there. A row's `stored_at`, the file's mark, says when
//! the content was last written. It is a promise: a publication takes a file
//! that has it without asking the store. So it is set after the content is
//! written, taken before the content is deleted, and taken when a read finds
//! the content damaged or gone ([`get`]). A file without it is sent again.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::json;
use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::OnConflict,
};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{
    config::{self, MOST_FILE_BYTES},
    versions::{self, FileEntry},
    SiteShared, Writing, EARLIER_VERSIONS,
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

/// How long after it was written a file may not be found yet: a store can take
/// a while to show what it was given.
const SHOWS_LATE: Duration = Duration::minutes(10);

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
        ("stored_at", json!("")),
        ("wanted_at", json!(now)),
        ("created_at", json!(now)),
        ("updated_at", json!(now)),
    ];
    // A file that is there already keeps its mark: a version can name it, and
    // it stays what it is until the new content has taken its place.
    db::upsert(
        ctx,
        TABLE,
        row.map(|(name, value)| (name.to_string(), value)).into(),
        vec!["id".into()],
        OnConflict::SetColumns(vec!["wanted_at".into(), "updated_at".into()]),
    )
    .await
    .map_err(|e| db_failed("site: note a file", e))?;
    // Written whatever the store shows, which can be a file that was deleted.
    stored_content::overwrite(ctx, FOLDER, sha256, bytes).await?;
    let now = timestamp(Utc::now());
    let mark = json!({ "stored_at": now, "updated_at": now });
    db::update(ctx, TABLE, sha256, json_map(mark))
        .await
        .map(drop)
        .map_err(|e| db_failed("site: mark a file", e))
}

/// The content of the file `sha256`. The error's code is as in
/// [`stored_content`].
///
/// A file that is damaged or gone loses its mark, so publishing the same pages
/// again asks for it and puts it right. Not found counts only [`SHOWS_LATE`]
/// after the file was written: before that it says nothing about the file.
pub async fn get(ctx: &dyn Context, sha256: &str) -> Result<Vec<u8>, WaferError> {
    let began = Utc::now();
    let read = stored_content::get(ctx, FOLDER, sha256, MOST_FILE_BYTES).await;
    let written_before = match &read {
        Err(e) if e.code == ErrorCode::DataLoss => began,
        Err(e) if e.code == ErrorCode::NotFound => began - SHOWS_LATE,
        _ => return read,
    };
    if let Err(e) = lose_mark(ctx, sha256, &timestamp(written_before)).await {
        tracing::warn!(sha256, error = %e, "site: a lost file kept its mark");
    }
    read
}

/// Take the mark of a file that was written before `written_before`, unless it
/// is written again in the meantime. A time that is still to come, from before
/// the clock was set back, says nothing and keeps no mark. A file that has none
/// costs no write, however often it is asked for.
async fn lose_mark(
    ctx: &dyn Context,
    sha256: &str,
    written_before: &str,
) -> Result<(), WaferError> {
    let row = match db::get(ctx, TABLE, sha256).await {
        Ok(row) => row,
        Err(e) if e.code == ErrorCode::NotFound => return Ok(()),
        Err(e) => return Err(db_failed("site: read a file's mark", e)),
    };
    let stored_at = row.str_field("stored_at");
    let now = timestamp(Utc::now());
    let written_since = written_before <= stored_at && stored_at <= now.as_str();
    if stored_at.is_empty() || written_since {
        return Ok(());
    }
    take_mark(ctx, sha256, Some(("stored_at", stored_at)))
        .await
        .map(drop)
}

/// Take the mark of the file `sha256`, if its row still has the value `seen`
/// in that column. Whether it had.
async fn take_mark(
    ctx: &dyn Context,
    sha256: &str,
    seen: Option<(&str, &str)>,
) -> Result<bool, WaferError> {
    let change = json!({ "stored_at": "", "updated_at": timestamp(Utc::now()) });
    db::update_by_filters_count(ctx, TABLE, file_as_seen(sha256, seen), json_map(change))
        .await
        .map(|rows| rows > 0)
        .map_err(|e| db_failed("site: take a file's mark", e))
}

fn file_as_seen(sha256: &str, seen: Option<(&str, &str)>) -> Vec<Filter> {
    [("id", sha256)]
        .into_iter()
        .chain(seen)
        .map(|(field, value)| Filter {
            field: field.into(),
            operator: FilterOp::Equal,
            value: json!(value),
        })
        .collect()
}

/// Which of `files` are stored, with their sizes, by SHA-256. Those are wanted
/// from now on, so a clean-up leaves them until the publication is through.
pub(super) async fn want(
    ctx: &dyn Context,
    files: &[FileEntry],
) -> Result<HashMap<String, u64>, WaferError> {
    let ids: HashSet<&str> = files.iter().map(|file| file.sha256.as_str()).collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    let now = timestamp(Utc::now());
    let wanted = json!({ "wanted_at": now, "updated_at": now });
    db::update_by_filters(ctx, TABLE, are_stored(&ids), json_map(wanted))
        .await
        .map_err(|e| db_failed("site: want files", e))?;
    stored(ctx, &ids).await
}

/// The files `ids` that have their mark.
fn are_stored(ids: &[&str]) -> Vec<Filter> {
    vec![
        Filter {
            field: "id".into(),
            operator: FilterOp::In,
            value: json!(ids),
        },
        Filter {
            field: "stored_at".into(),
            operator: FilterOp::NotEqual,
            value: json!(""),
        },
    ]
}

/// Which of the files `ids` are stored, with their sizes, by SHA-256.
async fn stored(ctx: &dyn Context, ids: &[&str]) -> Result<HashMap<String, u64>, WaferError> {
    let rows = db_read::list_bounded(
        ctx,
        TABLE,
        are_stored(ids),
        Bound::OnePer("file of one version, of which the settings allow 2,000"),
    )
    .await
    .map_err(|e| db_failed("site: read which files are stored", e))?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id.clone(), row.u64_field("size")))
        .collect())
}

/// The files without a mark, by SHA-256: damaged or gone, or never sent whole.
/// They are few, and it is one query for all versions together.
pub(super) async fn without_mark(ctx: &dyn Context) -> Result<HashSet<String>, WaferError> {
    let no_mark = Filter {
        field: "stored_at".into(),
        operator: FilterOp::Equal,
        value: json!(""),
    };
    let rows = db_read::list_every(ctx, TABLE, vec![no_mark])
        .await
        .map_err(|e| db_failed("site: read which files are not stored", e))?;
    Ok(rows.into_iter().map(|row| row.id).collect())
}

/// Whether the content of the file `sha256` is there, which is found out by
/// reading it ([`get`]). One that lost its mark is not. Every other failure is
/// an error, also that a file is not found so soon after it was written.
pub(super) async fn is_whole(ctx: &dyn Context, sha256: &str) -> Result<bool, WaferError> {
    match get(ctx, sha256).await {
        Ok(_) => Ok(true),
        Err(e) if stored_content::is_lost(&e) && stored(ctx, &[sha256]).await?.is_empty() => {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Make room for the file `sha256` of `size` bytes among those no version
/// names. Together they have at most `most` bytes, the size of a site, so
/// uploads that nobody finished do not pile up. The ones wanted longest ago go.
///
/// Files that cannot be deleted make no others go in their place. With them,
/// the unnamed files have at most twice the size of a site.
///
/// Beside a version that cannot be read nothing is deleted, since it may name
/// any file. That lasts until it is out of reach of *Undo*, and each of up to
/// [`EARLIER_VERSIONS`] publications before that can leave the files of the
/// version it drops. So those have room, beside twice the size of a site and
/// what the versions that cannot be read had themselves.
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
    // The files before the versions: whatever gets a name in between is
    // wanted anew, and so not what was read here ([`delete`]).
    let mut unnamed = db_read::list_every(ctx, TABLE, Vec::new())
        .await
        .map_err(|e| db_failed("site: read the files", e))?;
    let now = timestamp(Utc::now());
    let named = versions::named_files(ctx).await?;
    if named.files.contains(sha256) {
        return Ok(());
    }
    unnamed.retain(|row| row.id != sha256 && !named.files.contains(&row.id));
    let mut taken: u64 = unnamed.iter().map(|row| row.u64_field("size")).sum();
    let too_much = |why: &str| {
        let message = format!(
            "there is no room for the file: {why}. Try again later, or allow a larger site"
        );
        Err(WaferError::new(ErrorCode::ResourceExhausted, message))
    };
    if let Some(unread) = named.unread {
        let room = unread.bytes + (EARLIER_VERSIONS as u64 + 2) * most;
        if taken + size > room {
            return too_much("an earlier version cannot be read, so no old files are deleted");
        }
        return Ok(());
    }

    // A time still to come is from before the clock was set back: the oldest.
    unnamed.sort_by_key(|row| {
        let wanted_at = row.str_field("wanted_at").to_string();
        (wanted_at <= now, wanted_at)
    });
    let mut stuck = 0;
    for row in &unnamed {
        if taken + size <= most {
            break;
        }
        let bytes = row.u64_field("size");
        match delete(ctx, writing, row).await {
            Ok(true) => taken -= bytes,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(sha256 = row.id, error = %e, "site: an unfinished upload stays");
                taken -= bytes;
                stuck += bytes;
            }
        }
    }
    if taken + stuck + size > 2 * most {
        return too_much("older uploads that are in no version cannot be deleted");
    }
    Ok(())
}

/// Delete the file of `row`, which no version names, unless somebody wants it
/// since the row was read. Whether it is gone.
///
/// The mark goes first and the row last: where this stops, the file counts as
/// not stored and its row is still there for the next clean-up.
///
/// The lock is one process's. Another can send the file while this deletes it,
/// and then the row stays, without the mark, so that it is sent once more.
async fn delete(ctx: &dyn Context, _: &Writing<'_>, row: &Record) -> Result<bool, WaferError> {
    let sha256 = row.id.as_str();
    let seen = Some(("wanted_at", row.str_field("wanted_at")));
    if !take_mark(ctx, sha256, seen).await? {
        return Ok(false);
    }
    stored_content::delete(ctx, FOLDER, sha256).await?;
    let rows = db::delete_by_filters_count(ctx, TABLE, file_as_seen(sha256, seen))
        .await
        .map_err(|e| db_failed("site: forget a file", e))?;
    if rows == 0 {
        take_mark(ctx, sha256, None).await?;
    }
    Ok(true)
}

/// Delete the versions that *Undo* does not reach, and the files that no kept
/// version names and nobody wanted in the 24 hours before `now`. For a file
/// that was wanted at a time still to come, the 24 hours begin `now`.
///
/// A file that cannot be deleted does not keep the others from going. The
/// error of the last one is the answer.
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
    // Such a time is from before the clock was set back, or from a publication
    // of this very moment, which must keep its files.
    let to_come = Filter {
        field: "wanted_at".into(),
        operator: FilterOp::GreaterThan,
        value: json!(timestamp(now)),
    };
    let wanted_now = json_map(json!({ "wanted_at": timestamp(now) }));
    db::update_by_filters(ctx, TABLE, vec![to_come], wanted_now)
        .await
        .map_err(|e| db_failed("site: correct when files were wanted", e))?;
    let unwanted = Filter {
        field: "wanted_at".into(),
        operator: FilterOp::LessThan,
        value: json!(timestamp(now - KEPT_UNNAMED)),
    };
    // The files before the versions, as in [`make_room`].
    let candidates = db_read::list_every(ctx, TABLE, vec![unwanted])
        .await
        .map_err(|e| db_failed("site: read the files", e))?;
    if candidates.is_empty() {
        return Ok(());
    }
    let named = versions::named_files(ctx).await?.all()?;
    let mut failed = Ok(());
    for row in candidates.iter().filter(|row| !named.contains(&row.id)) {
        if let Err(e) = delete(ctx, writing, row).await {
            failed = Err(e);
        }
    }
    failed
}
