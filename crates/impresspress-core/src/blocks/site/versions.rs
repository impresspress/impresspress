//! The versions of the site, `impresspress__site__versions`.
//!
//! The row with the highest number is live. A row never changes, and a new one
//! has the number after the live one's. `back_to` says which version undoing
//! brings back, and which one after that is in that version's row: the live
//! version and what this chain reaches in [`EARLIER_VERSIONS`] steps are kept
//! ([`drop_old`]). A version that was undone is on no chain and goes, so the
//! numbers of the kept rows can have gaps.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::json;
use wafer_block::{
    db::{Filter, FilterOp, ListOptions, SortField},
    wire::database::OnConflict,
};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{config, store, SiteShared, Writing, EARLIER_VERSIONS};
use crate::{
    blocks::errors::db_failed,
    db_read::{self, Bound},
    pages_site,
    util::RecordExt,
};

pub const TABLE: &str = "impresspress__site__versions";

/// One file of a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Its path in the site, without a leading `/`.
    pub path: String,
    /// The SHA-256 of its content, as 64 hex digits in lower case.
    pub sha256: String,
    /// How many bytes it has.
    pub size: u64,
}

/// One published version of the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    pub number: i64,
    pub published_at: String,
    /// The version that undoing this one brings back, 0 for none.
    pub back_to: i64,
    /// Its files, in path order.
    pub files: Vec<FileEntry>,
}

/// Why nothing was published. The site is what it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotPublished {
    /// It did not start from the version that is live, which is this one.
    Outdated { live: Option<Version> },
    /// These rules are broken, a sentence for each.
    Refused(Vec<String>),
    /// The content of these files is not stored. By SHA-256.
    Missing(Vec<String>),
    /// The live version, which is this one, has exactly these files.
    AlreadyLive(Version),
    /// There is no version before the live one to go back to.
    NothingToUndo,
    /// The version to bring back is damaged, and the nearest whole one before
    /// it is this one.
    AnotherVersion(Version),
    /// There are versions before the live one, and each is damaged.
    Damaged,
}

/// A row as a [`Version`]. A list of files that cannot be read is an error
/// and never an empty one: what a version does not name can be deleted.
fn decode(row: &Record) -> Result<Version, WaferError> {
    let number = row.i64_field("number");
    let files = serde_json::from_str(&row.json_text_field("files")).map_err(|e| {
        WaferError::new(
            ErrorCode::DataLoss,
            format!("the list of files of version {number} of the site cannot be read: {e}"),
        )
    })?;
    Ok(Version {
        number,
        published_at: row.str_field("created_at").to_string(),
        back_to: row.i64_field("back_to"),
        files,
    })
}

/// The live version, `None` before the first.
pub async fn live(ctx: &dyn Context) -> Result<Option<Version>, WaferError> {
    let newest = ListOptions {
        sort: vec![SortField {
            field: "number".into(),
            desc: true,
        }],
        limit: Some(1),
        skip_count: true,
        ..Default::default()
    };
    let rows = db::list(ctx, TABLE, &newest)
        .await
        .map_err(|e| db_failed("site: read the live version", e))?;
    rows.records.first().map(decode).transpose()
}

/// The rows of the kept versions.
async fn kept(ctx: &dyn Context) -> Result<Vec<Record>, WaferError> {
    db_read::list_bounded(
        ctx,
        TABLE,
        Vec::new(),
        Bound::OnePer(
            "kept version: the live one, the ones for Undo, and what the next clean-up deletes",
        ),
    )
    .await
    .map_err(|e| db_failed("site: read the versions", e))
}

/// Make `files` the live site.
///
/// `base` is the number of the version they were made from, 0 for none. When
/// that is not the live one, somebody published in the meantime and nothing
/// happens.
///
/// When exactly these files are live, there is nothing to publish, whatever
/// `base` is. So whoever did not get the answer can ask again.
pub async fn publish(
    ctx: &dyn Context,
    shared: &SiteShared,
    base: i64,
    mut files: Vec<FileEntry>,
) -> Result<Result<Version, NotPublished>, WaferError> {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let writing = shared.writing.lock().await;
    let live = live(ctx).await?;
    let is_live = live.as_ref().is_some_and(|live| live.files == files);
    if !is_live && number_of(live.as_ref()) != base {
        return Ok(Err(NotPublished::Outdated { live }));
    }
    if let Err(why) = can_be_live(ctx, live.as_ref(), &files).await? {
        return Ok(Err(why));
    }
    if let Some(live) = live.filter(|_| is_live) {
        return Ok(Err(NotPublished::AlreadyLive(live)));
    }
    go_live(ctx, &writing, base, base, files).await
}

/// What keeps `files`, which are in path order, from being the site in the place
/// of `live`. They are wanted from now on ([`store::want`]).
///
/// Of files that are live as they are the rules are not asked again: a rule or
/// a limit can be younger than they are.
pub(super) async fn can_be_live(
    ctx: &dyn Context,
    live: Option<&Version>,
    files: &[FileEntry],
) -> Result<Result<(), NotPublished>, WaferError> {
    if live.is_some_and(|live| live.files == files) {
        return are_stored(ctx, files).await;
    }
    can_go_live(ctx, files).await
}

/// Whether every rule holds for `files` and the store has all of them.
async fn can_go_live(
    ctx: &dyn Context,
    files: &[FileEntry],
) -> Result<Result<(), NotPublished>, WaferError> {
    let limits = config::limits(ctx).await?;
    let refused = pages_site::refusals(&limits, files.iter().map(|f| (f.path.as_str(), f.size)));
    if !refused.is_empty() {
        return Ok(Err(NotPublished::Refused(refused)));
    }
    are_stored(ctx, files).await
}

/// Whether the store has all of `files`, each with the size it says.
async fn are_stored(
    ctx: &dyn Context,
    files: &[FileEntry],
) -> Result<Result<(), NotPublished>, WaferError> {
    let stored = store::want(ctx, files).await?;
    let mut missing: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    for file in files {
        match stored.get(&file.sha256) {
            None if missing.contains(&file.sha256) => {}
            None => missing.push(file.sha256.clone()),
            Some(size) if *size != file.size => refused.push(format!(
                "{} has {size} bytes and not {}.",
                file.path, file.size
            )),
            Some(_) => {}
        }
    }
    Ok(if !refused.is_empty() {
        Err(NotPublished::Refused(refused))
    } else if !missing.is_empty() {
        Err(NotPublished::Missing(missing))
    } else {
        Ok(())
    })
}

/// Put the version before the live one back, as a new version. Done again, it
/// goes one more step back, at most [`EARLIER_VERSIONS`] in all, and nothing
/// takes an undo back. `base` is as in [`publish`].
///
/// `to` is the version that is expected to come back. When another one would,
/// nothing happens: the live version would be gone for one nobody asked for.
///
/// A damaged version is stepped over. Which ones are known to be, [`earlier`]
/// says. Of the one to bring back, every file that is not online already is
/// read before it goes live, one after another. That can take a while, so it
/// is done without the lock, and what was found out is only used while `base`
/// is still live.
///
/// A file that cannot be read now, although it may be whole, is an error, and
/// nothing happens.
///
/// The rules are not asked again: the version was online, and a limit can have
/// been lowered since.
pub async fn undo(
    ctx: &dyn Context,
    shared: &SiteShared,
    base: i64,
    to: i64,
) -> Result<Result<Version, NotPublished>, WaferError> {
    // Whether the versions looked at so far are whole, by number.
    let mut whole: BTreeMap<i64, bool> = BTreeMap::new();
    loop {
        let writing = shared.writing.lock().await;
        let live = match live(ctx).await? {
            Some(live) if live.number == base => live,
            None if base == 0 => return Ok(Err(NotPublished::NothingToUndo)),
            live => return Ok(Err(NotPublished::Outdated { live })),
        };
        let earlier = earlier(ctx, &live).await?;
        if earlier.is_empty() {
            return Ok(Err(NotPublished::NothingToUndo));
        }
        let mut earlier = earlier.into_iter().flatten();
        let Some(version) = earlier.find(|v| whole.get(&v.number) != Some(&false)) else {
            return Ok(Err(NotPublished::Damaged));
        };
        if whole.contains_key(&version.number) {
            if version.number != to {
                return Ok(Err(NotPublished::AnotherVersion(version)));
            }
            return go_live(ctx, &writing, base, version.back_to, version.files).await;
        }
        drop(writing);
        let is_whole = comes_back_whole(ctx, &version, &live).await?;
        whole.insert(version.number, is_whole);
    }
}

/// The versions that undoing `live` can bring back, the nearest first. `None`
/// is one whose list of files cannot be read or that has a file which is known
/// to be damaged or gone.
///
/// This only reads.
pub(super) async fn earlier(
    ctx: &dyn Context,
    live: &Version,
) -> Result<Vec<Option<Version>>, WaferError> {
    if live.back_to == 0 {
        return Ok(Vec::new());
    }
    let mut rows: BTreeMap<i64, Record> = kept(ctx)
        .await?
        .into_iter()
        .map(|row| (row.i64_field("number"), row))
        .collect();
    let lost = store::without_mark(ctx).await?;
    let mut back_to = live.back_to;
    let mut earlier = Vec::new();
    while let Some(row) = rows
        .remove(&back_to)
        .filter(|_| earlier.len() < EARLIER_VERSIONS)
    {
        back_to = row.i64_field("back_to");
        let version = decode(&row)
            .inspect_err(|e| tracing::warn!(error = %e, "site: a version cannot come back"))
            .ok();
        earlier.push(version.filter(|v| v.files.iter().all(|file| !lost.contains(&file.sha256))));
    }
    Ok(earlier)
}

/// Whether every file of `version` that `live` does not have can be read.
async fn comes_back_whole(
    ctx: &dyn Context,
    version: &Version,
    live: &Version,
) -> Result<bool, WaferError> {
    let of = |version: &Version| -> BTreeSet<String> {
        let files = version.files.iter();
        files.map(|file| file.sha256.clone()).collect()
    };
    for sha256 in &of(version) - &of(live) {
        if !store::is_whole(ctx, &sha256).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn number_of(version: Option<&Version>) -> i64 {
    version.map_or(0, |version| version.number)
}

/// Insert `files`, which are stored and in path order, as the version after
/// `live`.
///
/// The one insert is the publication. Two at the same moment, which the lock
/// does not keep apart when they are not of one block, want the same number,
/// and the database gives it to one of them.
async fn go_live(
    ctx: &dyn Context,
    writing: &Writing<'_>,
    live: i64,
    back_to: i64,
    files: Vec<FileEntry>,
) -> Result<Result<Version, NotPublished>, WaferError> {
    let now = store::timestamp(chrono::Utc::now());
    let list = serde_json::to_string(&files)
        .map_err(|e| WaferError::new(ErrorCode::Internal, format!("write the files: {e}")))?;
    let row = [
        ("id", json!(uuid::Uuid::now_v7().to_string())),
        ("number", json!(live + 1)),
        ("back_to", json!(back_to)),
        ("files", json!(list)),
        ("file_count", json!(files.len())),
        (
            "total_bytes",
            json!(files.iter().map(|file| file.size).sum::<u64>()),
        ),
        ("created_at", json!(now)),
        ("updated_at", json!(now)),
    ];
    let inserted = db::upsert_returning(
        ctx,
        TABLE,
        row.map(|(name, value)| (name.to_string(), value)).into(),
        vec!["number".into()],
        // No columns to set: `DO NOTHING` on a conflict.
        OnConflict::SetColumns(Vec::new()),
    )
    .await
    .map_err(|e| db_failed("site: publish a version", e))?;
    let Some(row) = inserted else {
        let live = self::live(ctx).await?;
        return Ok(Err(NotPublished::Outdated { live }));
    };
    let version = decode(&row)?;

    // It is live. What is left over is for the next clean-up.
    if let Err(e) = store::clean_up_held(ctx, writing, chrono::Utc::now()).await {
        tracing::warn!(error = %e, "site: what nobody needs any more was not cleaned up");
    }
    Ok(Ok(version))
}

/// Delete the versions that neither are live nor can be reached from the live
/// one with [`EARLIER_VERSIONS`] times *Undo*.
///
/// Reads the numbers of all rows, without the lists of files. They are the
/// kept ones and the few that came since the last clean-up.
pub(super) async fn drop_old(ctx: &dyn Context, _: &Writing<'_>) -> Result<(), WaferError> {
    let numbers = ListOptions {
        columns: Some(vec!["id".into(), "number".into(), "back_to".into()]),
        skip_count: true,
        ..Default::default()
    };
    let rows = db::list(ctx, TABLE, &numbers)
        .await
        .map_err(|e| db_failed("site: read the numbers of the versions", e))?;
    let back_to: BTreeMap<i64, i64> = rows
        .records
        .iter()
        .map(|row| (row.i64_field("number"), row.i64_field("back_to")))
        .collect();
    let live = back_to.last_key_value().map(|(number, _)| *number);
    let kept: HashSet<i64> = std::iter::successors(live, |number| back_to.get(number).copied())
        .take_while(|number| back_to.contains_key(number))
        .take(1 + EARLIER_VERSIONS)
        .collect();
    let old: Vec<i64> = back_to
        .into_keys()
        .filter(|number| !kept.contains(number))
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    // By name: a version that came after the rows were read is none of them.
    let old = Filter {
        field: "number".into(),
        operator: FilterOp::In,
        value: json!(old),
    };
    db::delete_by_filters(ctx, TABLE, vec![old])
        .await
        .map_err(|e| db_failed("site: delete old versions", e))
}

/// The files that the kept versions name.
pub(super) struct Named {
    /// By SHA-256, those of every version that can be read.
    pub files: HashSet<String>,
    /// The versions that cannot be read. They may name any other file.
    pub unread: Option<Unread>,
}

/// The versions whose lists of files cannot be read.
pub(super) struct Unread {
    /// The size of their files, which has a column of its own.
    pub bytes: u64,
    /// What is wrong with the last one.
    pub error: WaferError,
}

impl Named {
    /// Every file that a kept version names, an error when that is not known.
    pub fn all(self) -> Result<HashSet<String>, WaferError> {
        match self.unread {
            Some(unread) => Err(unread.error),
            None => Ok(self.files),
        }
    }
}

pub(super) async fn named_files(ctx: &dyn Context) -> Result<Named, WaferError> {
    let mut files = HashSet::new();
    let mut unread: Option<Unread> = None;
    for row in &kept(ctx).await? {
        match decode(row) {
            Ok(version) => files.extend(version.files.into_iter().map(|file| file.sha256)),
            Err(error) => {
                let before = unread.map_or(0, |unread| unread.bytes);
                let bytes = before + row.u64_field("total_bytes");
                unread = Some(Unread { bytes, error });
            }
        }
    }
    Ok(Named { files, unread })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{RendezvousDbOpContext, TestContext},
        util::sha256_hex,
    };

    /// Two blocks over one database, so no lock keeps them apart: both have
    /// read that version 1 is live before either inserts version 2.
    #[tokio::test]
    async fn two_publications_at_the_same_moment_leave_one() {
        let ctx = TestContext::with_site().await;
        let publishers = [SiteShared::default(), SiteShared::default()];
        let mut lists = Vec::new();
        for page in ["first", "one", "other"] {
            let sha256 = sha256_hex(page.as_bytes());
            store::put(&ctx, &publishers[0], &sha256, page.as_bytes())
                .await
                .expect("store a file");
            lists.push(vec![FileEntry {
                path: "index.html".into(),
                sha256,
                size: page.len() as u64,
            }]);
        }
        let [first, one, other] = lists.try_into().expect("three lists");
        publish(&ctx, &publishers[0], 0, first)
            .await
            .expect("the database works")
            .expect("nothing is in the way");

        let at_once = RendezvousDbOpContext::new(ctx.clone(), "database.list", TABLE, 2);
        let (a, b) = tokio::join!(
            publish(&at_once, &publishers[0], 1, one),
            publish(&at_once, &publishers[1], 1, other),
        );
        let answers = [
            a.expect("the database works"),
            b.expect("the database works"),
        ];
        let live = live(&ctx).await.expect("read it");
        assert_eq!(live.as_ref().map(|version| version.number), Some(2));
        let outdated = Err(NotPublished::Outdated { live: live.clone() });
        let published = Ok(live.expect("there is one"));
        assert!(answers.contains(&published), "{answers:?}");
        assert!(answers.contains(&outdated), "{answers:?}");
        let kept = db::count(&ctx, TABLE, &[]).await;
        assert_eq!(kept.expect("count them"), 2);
    }
}
