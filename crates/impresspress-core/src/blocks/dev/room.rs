//! Room for a change: which earlier versions go when what is stored would
//! outgrow its limit.
//!
//! The store keeps the content of the workspace's files and of every version
//! retention keeps ([`super::retention`]), and all of it together has a limit
//! ([`super::offer::Limits::max_stored_bytes`]). A change that would go past
//! it takes the room of the oldest versions, as many as it needs.
//!
//! # What never goes
//!
//! * The version that is live, and the one before it, which is what a rollback
//!   is for most of the time.
//! * One that is being activated, or that the journal names.
//! * One that somebody reads ([`retention::Reading`]): a rollback that waits for
//!   its turn, or a download that collects its files.
//!
//! The version before the live one and those somebody reads are
//! [`retention::kept_by_id`]: neither its age nor the room for a change takes
//! one of them.
//!
//! # First the decision, then the drop
//!
//! [`plan`] works out what would go from what the store lists. Where even
//! dropping every version that may go is not enough, the change is refused and
//! nothing has happened.
//!
//! Then the ledger forgets the versions, in one write, and is saved
//! ([`super::RuntimeControl::persist`]). After that their content goes and the
//! counters are set to what is left. The order matters where the database is
//! in memory and stored content is not: a sandbox that stops before the ledger
//! is saved starts again with the versions and their content, and one that
//! stops after it with content that nothing names, which the next collection
//! takes ([`super::gc`]), and counters that say too much and never too little.
//! A ledger that cannot be saved stops the change with every content there.
//!
//! All of it runs under `DevShared::workspace_manifest`. A generation is
//! staged under that lock too, so none can appear while this looks.

use std::collections::{BTreeMap, BTreeSet};

use wafer_run::{context::Context, WaferError};

use super::{
    blobs, gc, paths,
    repo::{generations, runtime_state},
    retention, workspace,
    workspace::Workspace,
    DevShared,
};

/// Why there is no room.
#[derive(Debug)]
pub(super) enum NoRoom {
    /// What has to stay and the change take `needed` bytes, which is more than
    /// is kept.
    Full { needed: u64 },
    /// The store or the ledger did not answer.
    Storage(WaferError),
}

impl From<WaferError> for NoRoom {
    fn from(error: WaferError) -> Self {
        Self::Storage(error)
    }
}

/// What refuses a change that does not fit into `max` bytes.
pub(super) fn refusal(needed: u64, max: u64) -> String {
    format!(
        "There is no room for this change. With it, what has to be kept takes {needed} bytes: the \
         files, the version that is live, the one before it, and any version in use right now. \
         At most {max} bytes are kept. Nothing was written, and no earlier version was dropped. \
         Write less at once, or delete files that are not needed: their room is free after one \
         more change to the site."
    )
}

/// One version as [`plan`] sees it.
struct Version {
    id: String,
    /// The content its site is made of, by hash.
    content: BTreeSet<String>,
    /// Whether it may go.
    may_go: bool,
}

/// What [`plan`] decided.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    /// The versions that go.
    dropped: Vec<String>,
    /// The content that stays, by hash.
    kept: BTreeSet<String>,
}

/// Which of `versions`, oldest first, have to go so that what is left and
/// `always` take at most `max` bytes: none, or the oldest that may, one after
/// the other. `sizes` is how much each content takes. One that is not in it is
/// not stored and takes nothing.
///
/// `Err` is how many bytes stay when all that may go have gone.
fn plan(
    versions: &[Version],
    always: BTreeSet<String>,
    sizes: &BTreeMap<String, u64>,
    max: u64,
) -> Result<Plan, u64> {
    let size = |sha: &str| sizes.get(sha).copied().unwrap_or(0);
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    let contents = versions.iter().flat_map(|version| &version.content);
    for sha in contents.chain(&always) {
        *named.entry(sha).or_default() += 1;
    }
    let mut stays: u64 = named.keys().map(|sha| size(sha)).sum();

    let mut dropped = Vec::new();
    let mut may_go = versions.iter().filter(|version| version.may_go);
    while stays > max {
        let Some(oldest) = may_go.next() else {
            return Err(stays);
        };
        for sha in &oldest.content {
            let names = named.get_mut(sha.as_str()).expect("counted above");
            *names -= 1;
            if *names == 0 {
                named.remove(sha.as_str());
                stays -= size(sha);
            }
        }
        dropped.push(oldest.id.clone());
    }
    let kept = named.into_keys().map(str::to_string).collect();
    Ok(Plan { dropped, kept })
}

/// Make sure that `change`, each content by its hash with its size, fits into
/// `max` stored bytes beside what is there: see the module's own text.
///
/// The caller holds `DevShared::workspace_manifest` and has loaded `ws` under
/// it. Where something was collected, `ws` is loaded again, with counters that
/// say what the store holds.
///
/// The answer is how many versions were dropped for the change. One that only
/// its age drops is not counted: it would have gone without the change too.
///
/// The store is only listed when the counters say that there is no room, which
/// most writes never see. Content that was replaced and not collected yet goes
/// first that way, before any version does.
pub(super) async fn make(
    ctx: &dyn Context,
    shared: &DevShared,
    ws: &mut Workspace,
    change: &BTreeMap<String, u64>,
    max: u64,
) -> Result<usize, NoRoom> {
    let new: u64 = change
        .iter()
        .filter(|(sha, _)| !ws.references(sha))
        .map(|(_, size)| size)
        .sum();
    if ws.blob_bytes.saturating_add(new) <= max {
        return Ok(0);
    }

    let stored = gc::list_all(ctx, blobs::FOLDER).await?;
    let journal = runtime_state::read(ctx).await?;
    // Newest first. Only the last ones, which are kept whatever their age, may
    // be out of order, and none of those may go.
    let rows = retention::retained(ctx, &shared.reading).await?;
    let kept = retention::kept_by_id(ctx, &shared.reading).await?;
    let stays = |row: &generations::GenerationRow| {
        let id = Some(row.id.as_str());
        row.status.survives_retention()
            || id == journal.active_generation_id.as_deref()
            || id == journal.desired_generation_id.as_deref()
            || kept.contains(&row.id)
    };
    let mut versions = Vec::with_capacity(rows.len());
    for row in rows.iter().rev() {
        let content = gc::readable_manifest(row)?
            .map(|manifest| manifest.site.files.into_iter().map(|file| file.sha256))
            .into_iter()
            .flatten()
            .collect();
        versions.push(Version {
            id: row.id.clone(),
            content,
            may_go: !stays(row),
        });
    }

    let mut sizes: BTreeMap<String, u64> = stored
        .iter()
        .map(|object| (object.key.clone(), gc::size_of(object)))
        // One that is larger than any file is no file's content, and goes with
        // the collection below.
        .filter(|(_, size)| *size <= paths::MAX_FILE_BYTES as u64)
        .collect();
    sizes.extend(change.clone());
    let files = ws.files.values().map(|file| file.sha256.clone());
    let always = files.chain(change.keys().cloned()).collect();
    let Plan { dropped, kept } =
        plan(&versions, always, &sizes, max).map_err(|needed| NoRoom::Full { needed })?;

    // What is past the window is in no version above, so its content goes
    // too, and its row has to go before that.
    retention::prune(ctx, &shared.reading).await?;
    generations::delete_many(ctx, &dropped).await?;
    let mut report = gc::GcReport::default();
    let collected = gc::collect_blobs(ctx, shared, stored, kept, &mut report).await;
    tracing::info!(
        versions = dropped.len(),
        blobs = report.blobs_deleted,
        bytes = report.bytes_freed,
        "dev sandbox: made room for a change",
    );
    collected?;
    *ws = workspace::load(ctx).await?;
    Ok(dropped.len())
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::Ordering, Arc};

    use serde_json::json;
    use wafer_block::http_codec::collect_http_response;

    use super::*;
    use crate::{
        blocks::dev::{
            activation,
            control::ShellSource,
            test_support::{dev_get, dev_post, FakeControl, FakeShell},
        },
        test_support::TestContext,
    };

    fn version(id: &str, content: &[&str], may_go: bool) -> Version {
        Version {
            id: id.to_string(),
            content: content.iter().map(|sha| sha.to_string()).collect(),
            may_go,
        }
    }

    /// [`plan`] where every content takes ten bytes, and `c` is always there.
    fn planned(versions: &[Version], max: u64) -> Result<Vec<String>, u64> {
        let sizes = ["a", "b", "c", "d", "e"].map(|sha| (sha.to_string(), 10));
        let always = BTreeSet::from(["c".to_string()]);
        plan(versions, always, &sizes.into(), max).map(|plan| plan.dropped)
    }

    #[test]
    fn the_oldest_go_one_after_the_other_until_it_fits() {
        let versions = [
            version("1", &["a", "b"], true),
            version("2", &["b"], true),
            version("3", &["d"], true),
            version("4", &["c"], false),
        ];
        assert_eq!(planned(&versions, 40), Ok(vec![]));
        assert_eq!(planned(&versions, 39), Ok(vec!["1".into()]));
        // What the second has in common with the first is free after both.
        assert_eq!(planned(&versions, 29), Ok(vec!["1".into(), "2".into()]));
        assert_eq!(
            planned(&versions, 10),
            Ok(vec!["1".into(), "2".into(), "3".into()])
        );
        assert_eq!(planned(&versions, 9), Err(10));
    }

    #[test]
    fn one_that_may_not_go_is_passed_over() {
        let versions = [
            version("1", &["a"], false),
            version("2", &["b"], true),
            version("3", &["d", "gone from the store"], true),
        ];
        assert_eq!(planned(&versions, 30), Ok(vec!["2".into()]));
        assert_eq!(planned(&versions, 20), Ok(vec!["2".into(), "3".into()]));
        assert_eq!(planned(&versions, 19), Err(20));
    }

    /// Bytes in each version of the page these tests write.
    const PAGE: usize = 100;

    /// The page's `n`th version: no two are alike.
    fn page(n: usize) -> String {
        format!("{n:0PAGE$}")
    }

    fn sha(n: usize) -> String {
        blobs::sha256_hex(page(n).as_bytes())
    }

    /// The change that writes the page's `n`th version.
    fn change(n: usize) -> BTreeMap<String, u64> {
        BTreeMap::from([(sha(n), PAGE as u64)])
    }

    async fn write(ctx: &TestContext, n: usize) {
        let expected = (n > 1).then(|| sha(n - 1));
        let request =
            json!({"path": "site/index.html", "content": page(n), "expected_sha256": expected});
        let answer = dev_post(ctx, "/b/dev/api/files/write", request).await;
        assert_eq!(collect_http_response(answer).await.status, 200, "{n}");
    }

    /// A site whose one page was written `versions` times.
    async fn site(versions: usize) -> (TestContext, Arc<DevShared>) {
        site_over(FakeControl::new(), versions).await
    }

    async fn site_over(
        control: Arc<FakeControl>,
        versions: usize,
    ) -> (TestContext, Arc<DevShared>) {
        let ctx = TestContext::with_dev(control).await;
        for n in 1..=versions {
            write(&ctx, n).await;
        }
        ctx.drain_deferred().await;
        let shared = ctx.dev_shared();
        (ctx, shared)
    }

    /// [`make`] as a write calls it.
    async fn make_room(
        ctx: &TestContext,
        shared: &DevShared,
        change: &BTreeMap<String, u64>,
        max: u64,
    ) -> Result<Workspace, NoRoom> {
        let _held = shared.workspace_manifest.lock().await;
        let mut ws = workspace::load(ctx).await?;
        make(ctx, shared, &mut ws, change, max).await?;
        Ok(ws)
    }

    fn holds(shared: &DevShared, id: &str) -> bool {
        shared.reading.ids().iter().any(|held| held == id)
    }

    /// Wait until somebody reads the version `id`.
    async fn held(shared: &DevShared, id: &str) {
        for _ in 0..10_000 {
            if holds(shared, id) {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("nobody holds the version {id}");
    }

    /// The ids of the versions the ledger has, oldest first.
    async fn ids(ctx: &TestContext) -> Vec<String> {
        let mut rows = generations::list_recent(ctx, 200)
            .await
            .expect("the ledger");
        rows.reverse();
        rows.into_iter().map(|row| row.id).collect()
    }

    /// Which of the page's first `n` versions have their content stored.
    async fn stored(ctx: &TestContext, n: usize) -> Vec<usize> {
        let mut there = Vec::new();
        for n in 1..=n {
            if blobs::exists(ctx, &sha(n)).await.expect("the store") {
                there.push(n);
            }
        }
        there
    }

    #[tokio::test]
    async fn a_change_that_fits_drops_nothing() {
        let (ctx, shared) = site(5).await;
        make_room(&ctx, &shared, &change(6), 600)
            .await
            .expect("room");
        assert_eq!(ids(&ctx).await.len(), 5);
        // Nor does content that is there already.
        make_room(&ctx, &shared, &change(5), 500)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [1, 2, 3, 4, 5]);
    }

    #[tokio::test]
    async fn as_many_versions_go_as_the_change_needs_and_the_count_is_right() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        let ws = make_room(&ctx, &shared, &change(6), 400)
            .await
            .expect("room");
        assert_eq!(ids(&ctx).await, before[2..]);
        assert_eq!(stored(&ctx, 5).await, [3, 4, 5]);
        assert_eq!((ws.blob_bytes, ws.blob_count), (300, 3));
        assert_eq!(workspace::load(&ctx).await.expect("load"), ws);
    }

    #[tokio::test]
    async fn the_live_version_and_the_one_before_it_stay() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        let ws = workspace::load(&ctx).await.expect("load");

        // One byte short: the change is refused and nothing is different.
        match make_room(&ctx, &shared, &change(6), 299).await {
            Err(NoRoom::Full { needed }) => assert_eq!(needed, 300),
            other => panic!("{other:?}"),
        }
        assert_eq!(ids(&ctx).await, before);
        assert_eq!(stored(&ctx, 5).await, [1, 2, 3, 4, 5]);
        assert_eq!(workspace::load(&ctx).await.expect("load"), ws);

        make_room(&ctx, &shared, &change(6), 300)
            .await
            .expect("room");
        assert_eq!(ids(&ctx).await, before[3..]);
        assert_eq!(stored(&ctx, 5).await, [4, 5]);
    }

    /// Neither do failed attempts in between take the one before, whatever
    /// their number, nor the room for a change.
    #[tokio::test]
    async fn the_version_before_the_live_one_stays_past_a_window_of_failures() {
        let control = FakeControl::new();
        let (ctx, shared) = site_over(control.clone(), 3).await;
        let before = ids(&ctx).await;
        for _ in 0..retention::RETAINED_GENERATIONS {
            let failed = generations::list_recent(&ctx, 1).await.expect("the ledger")[0].clone();
            let row = generations::NewGeneration {
                id: super::super::repo::new_id(),
                parent_id: None,
                cause: failed.cause,
                brought_by: None,
                site_manifest_json: failed.site_manifest_json,
                block_manifest_json: failed.block_manifest_json,
                manifest_sha256: failed.manifest_sha256,
            };
            let row = generations::insert(&ctx, &row).await.expect("insert");
            let status = generations::GenerationStatus::Failed;
            generations::set_status(&ctx, &row.id, status, None, None)
                .await
                .expect("set status");
        }
        make_room(&ctx, &shared, &change(4), 300)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 3).await, [2, 3]);
        let left = ids(&ctx).await;
        assert!(!left.contains(&before[0]));
        assert_eq!(left[..2], before[1..]);
    }

    /// A version past the window goes with its content, not after it, and is
    /// not counted as one that made room.
    #[tokio::test]
    async fn a_version_past_the_window_goes_with_its_content() {
        let window = retention::RETAINED_GENERATIONS;
        let (ctx, shared) = site(window).await;
        write(&ctx, window + 1).await;
        let before = ids(&ctx).await;
        assert_eq!(before.len(), window + 1, "the pass has not run yet");

        let _held = shared.workspace_manifest.lock().await;
        let mut ws = workspace::load(&ctx).await.expect("load");
        let room = ((window + 1) * PAGE) as u64;
        let dropped = make(&ctx, &shared, &mut ws, &change(window + 2), room)
            .await
            .expect("room");
        assert_eq!(dropped, 0);
        assert_eq!(ids(&ctx).await, before[1..]);
        assert_eq!(stored(&ctx, 2).await, [2]);
    }

    /// The pass by age waits for whoever has the workspace's lock, which is
    /// what a version is read and held under.
    #[tokio::test]
    async fn age_drops_nothing_while_somebody_has_the_workspace() {
        let window = retention::RETAINED_GENERATIONS;
        let (ctx, shared) = site(window).await;
        write(&ctx, window + 1).await;
        let has_it = shared.workspace_manifest.lock().await;
        let meanwhile = async {
            for _ in 0..1_000 {
                tokio::task::yield_now().await;
            }
            assert_eq!(ids(&ctx).await.len(), window + 1);
            drop(has_it);
        };
        futures::join!(activation::maintain(&ctx, &shared), meanwhile);
        assert_eq!(ids(&ctx).await.len(), window);
    }

    /// Something larger than any file is no version's content, whatever its
    /// name: no version goes to make room for it, it goes itself.
    #[tokio::test]
    async fn what_is_larger_than_any_file_takes_no_versions_room() {
        let (ctx, shared) = site(5).await;
        let large = vec![b' '; paths::MAX_FILE_BYTES + 1];
        wafer_core::clients::storage::put(&ctx, blobs::FOLDER, &sha(1), &large, "text/plain")
            .await
            .expect("store");
        make_room(&ctx, &shared, &change(6), 500)
            .await
            .expect("room");
        assert_eq!(ids(&ctx).await.len(), 5);
        assert_eq!(stored(&ctx, 5).await, [2, 3, 4, 5]);
    }

    /// Content the workspace has needs no room, so nothing is looked for.
    #[tokio::test]
    async fn content_already_in_use_needs_no_room() {
        let (ctx, shared) = site(3).await;
        blobs::put(&ctx, page(9).as_bytes()).await.expect("store");
        let mut ws = workspace::load(&ctx).await.expect("load");
        ws.record_blob_stored(PAGE as u64);
        workspace::save(&ctx, &ws).await.expect("save");

        make_room(&ctx, &shared, &change(3), 400)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 9).await, [1, 2, 3, 9]);
    }

    /// The site can be put back to a version by a change, too.
    #[tokio::test]
    async fn content_the_change_has_in_common_with_a_dropped_version_stays() {
        let (ctx, shared) = site(5).await;
        let ws = make_room(&ctx, &shared, &change(1), 300)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [1, 4, 5]);
        assert_eq!(ws.blob_bytes, 300);
    }

    #[tokio::test]
    async fn content_no_version_has_goes_before_any_version() {
        let (ctx, shared) = site(3).await;
        blobs::put(&ctx, page(9).as_bytes()).await.expect("store");
        let mut ws = workspace::load(&ctx).await.expect("load");
        ws.record_blob_stored(PAGE as u64);
        workspace::save(&ctx, &ws).await.expect("save");

        make_room(&ctx, &shared, &change(4), 400)
            .await
            .expect("room");
        assert_eq!(ids(&ctx).await.len(), 3);
        assert_eq!(stored(&ctx, 9).await, [1, 2, 3]);
    }

    #[tokio::test]
    async fn a_version_somebody_reads_stays_until_they_are_done() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        let reading = &shared.reading;
        let (one, two) = (reading.hold(&before[0]), reading.hold(&before[0]));
        drop(one);

        make_room(&ctx, &shared, &change(6), 400)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [1, 4, 5]);
        assert!(ids(&ctx).await.contains(&before[0]));

        drop(two);
        make_room(&ctx, &shared, &change(6), 300)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [4, 5]);
    }

    /// The journal names a version whose changes could not be put back.
    #[tokio::test]
    async fn a_version_the_journal_names_stays() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        let mut journal = runtime_state::read(&ctx).await.expect("the journal");
        journal.desired_generation_id = Some(before[1].clone());
        runtime_state::write(&ctx, &journal).await.expect("write");

        make_room(&ctx, &shared, &change(6), 400)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [2, 4, 5]);
    }

    /// A rollback that waits for its turn while a change takes the room of the
    /// oldest versions still finds the one it goes back to.
    #[tokio::test]
    async fn a_rollback_that_waits_keeps_its_version() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        let compiling = shared.workspace.compile.lock().await;
        let path = format!("/b/dev/api/generations/{}/rollback", before[0]);
        let rollback = dev_post(&ctx, &path, json!({}));
        let meanwhile = async {
            held(&shared, &before[0]).await;
            make_room(&ctx, &shared, &change(6), 400)
                .await
                .expect("room");
            drop(compiling);
        };
        let (answer, ()) = futures::join!(rollback, meanwhile);
        assert_eq!(collect_http_response(answer).await.status, 200);
        assert_eq!(stored(&ctx, 5).await, [1, 4, 5]);
        let ws = workspace::load(&ctx).await.expect("load");
        assert_eq!(ws.get("site/index.html").expect("the page").sha256, sha(1));
        assert!(!holds(&shared, &before[0]));
    }

    /// A shell whose files come once the gate is open.
    struct GatedShell {
        shell: FakeShell,
        open: std::sync::atomic::AtomicBool,
    }

    #[wafer_block::wafer_async_trait]
    impl ShellSource for GatedShell {
        fn root(&self) -> &str {
            self.shell.root()
        }

        async fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
            while !self.open.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
            self.shell.fetch(path).await
        }
    }

    /// A site of one version, whose download waits for its shell.
    async fn downloadable() -> (TestContext, Arc<GatedShell>) {
        let shell = Arc::new(GatedShell {
            shell: FakeShell::new(),
            open: false.into(),
        });
        let ctx = TestContext::with_products()
            .await
            .with_auth_added()
            .await
            .with_dev_added_and_shell(FakeControl::new(), shell.clone())
            .await;
        write(&ctx, 1).await;
        (ctx, shell)
    }

    /// A download is of the version that was live when it began, whatever
    /// becomes of it before the last file is read.
    #[tokio::test]
    async fn a_download_keeps_its_version_until_it_has_every_file() {
        let (ctx, shell) = downloadable().await;
        let shared = ctx.dev_shared();
        let live = ids(&ctx).await.remove(0);
        let download = dev_get(&ctx, "/b/dev/api/export");
        let meanwhile = async {
            held(&shared, &live).await;
            for n in 2..=4 {
                write(&ctx, n).await;
            }
            make_room(&ctx, &shared, &change(5), 400)
                .await
                .expect("room");
            shell.open.store(true, Ordering::SeqCst);
        };
        let (answer, ()) = futures::join!(download, meanwhile);
        assert_eq!(collect_http_response(answer).await.status, 200);
        assert_eq!(stored(&ctx, 4).await, [1, 3, 4]);
        assert!(!holds(&shared, &live));
    }

    /// A sandbox that stops while the ledger is being saved starts with the
    /// one from before: every version in that has its content.
    #[tokio::test]
    async fn no_content_goes_before_the_ledger_is_saved() {
        let control = FakeControl::new();
        let (ctx, shared) = site_over(control.clone(), 5).await;
        let before = ids(&ctx).await;
        let (saves, save) = (control.persists(), control.gate_next_persist());
        let change = change(6);
        let room = make_room(&ctx, &shared, &change, 400);
        let meanwhile = async {
            for _ in 0..10_000 {
                if control.persists() > saves {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(ids(&ctx).await, before[2..]);
            assert_eq!(stored(&ctx, 5).await, [1, 2, 3, 4, 5]);
            save.send(()).expect("nothing asked for a save");
        };
        let (room, ()) = futures::join!(room, meanwhile);
        room.expect("room");
        assert_eq!(stored(&ctx, 5).await, [3, 4, 5]);
    }

    /// Also by the next change, which finds the versions gone from the ledger
    /// already and still has to have that saved.
    #[tokio::test]
    async fn a_ledger_that_cannot_be_saved_stops_the_change_with_all_content_there() {
        let control = FakeControl::new();
        let (ctx, shared) = site_over(control.clone(), 5).await;
        for _ in 0..2 {
            control.fail_next_persist("the disk is full");
            match make_room(&ctx, &shared, &change(6), 400).await {
                Err(NoRoom::Storage(e)) => {
                    assert!(e.message.contains("the disk is full"), "{}", e.message);
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(stored(&ctx, 5).await, [1, 2, 3, 4, 5]);
            let ws = workspace::load(&ctx).await.expect("load");
            assert_eq!((ws.blob_bytes, ws.blob_count), (500, 5));
        }
        make_room(&ctx, &shared, &change(6), 400)
            .await
            .expect("room");
        assert_eq!(stored(&ctx, 5).await, [3, 4, 5]);
    }

    /// The same order after an activation, for the version that its age drops.
    #[tokio::test]
    async fn what_age_drops_goes_after_the_ledger_is_saved_too() {
        let control = FakeControl::new();
        let window = retention::RETAINED_GENERATIONS;
        let (ctx, _) = site_over(control.clone(), window).await;
        write(&ctx, window + 1).await;
        control.fail_next_persist("the disk is full");
        ctx.drain_deferred().await;
        assert_eq!(ids(&ctx).await.len(), window);
        assert_eq!(stored(&ctx, 2).await, [1, 2]);

        write(&ctx, window + 2).await;
        ctx.drain_deferred().await;
        assert_eq!(stored(&ctx, 3).await, [3]);
    }

    /// A download of a version that more than a window of later ones follow
    /// before it has its last file.
    #[tokio::test]
    async fn a_download_keeps_a_version_past_the_window() {
        let window = retention::RETAINED_GENERATIONS;
        let (ctx, shell) = downloadable().await;
        let shared = ctx.dev_shared();
        let live = ids(&ctx).await.remove(0);
        let download = dev_get(&ctx, "/b/dev/api/export");
        let meanwhile = async {
            held(&shared, &live).await;
            for n in 2..=window + 2 {
                write(&ctx, n).await;
                ctx.drain_deferred().await;
            }
            assert_eq!(stored(&ctx, 3).await, [1, 3]);
            shell.open.store(true, Ordering::SeqCst);
        };
        let (answer, ()) = futures::join!(download, meanwhile);
        assert_eq!(collect_http_response(answer).await.status, 200);
        write(&ctx, window + 3).await;
        ctx.drain_deferred().await;
        assert!(!ids(&ctx).await.contains(&live));
    }

    /// A rollback to the oldest version there is waits for a compile while a
    /// change publishes one more than are kept.
    #[tokio::test]
    async fn a_rollback_that_waits_keeps_a_version_past_the_window() {
        let window = retention::RETAINED_GENERATIONS;
        let (ctx, shared) = site(window).await;
        let oldest = ids(&ctx).await.remove(0);
        let compiling = shared.workspace.compile.lock().await;
        let path = format!("/b/dev/api/generations/{oldest}/rollback");
        let rollback = dev_post(&ctx, &path, json!({}));
        let meanwhile = async {
            held(&shared, &oldest).await;
            write(&ctx, window + 1).await;
            ctx.drain_deferred().await;
            assert_eq!(stored(&ctx, 2).await, [1, 2], "the pass of the change");
            // The room of another change asks the same.
            let room = (window + 1) * PAGE;
            make_room(&ctx, &shared, &change(window + 2), room as u64)
                .await
                .expect("room");
            assert_eq!(stored(&ctx, 2).await, [1]);
            drop(compiling);
        };
        let (answer, ()) = futures::join!(rollback, meanwhile);
        assert_eq!(collect_http_response(answer).await.status, 200);
        let ws = workspace::load(&ctx).await.expect("load");
        assert_eq!(ws.get("site/index.html").expect("the page").sha256, sha(1));

        // Its row goes with the next pass.
        ctx.drain_deferred().await;
        assert!(!ids(&ctx).await.contains(&oldest));
    }

    /// Stopped after the ledger forgot the versions and before their content
    /// was gone: what is live works, the count is what is stored, and the next
    /// change goes in.
    #[tokio::test]
    async fn stopped_in_between_the_site_works_and_the_count_is_right() {
        let (ctx, shared) = site(5).await;
        let before = ids(&ctx).await;
        ctx.fail_next_storage_delete_of("impresspress/dev", "blobs", &sha(1), "stopped");
        match make_room(&ctx, &shared, &change(6), 400).await {
            Err(NoRoom::Storage(_)) => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(ids(&ctx).await, before[2..]);
        let left = stored(&ctx, 5).await;
        assert!(left.ends_with(&[3, 4, 5]) && left.contains(&1), "{left:?}");
        let ws = workspace::load(&ctx).await.expect("load");
        assert_eq!(ws.blob_bytes, (left.len() * PAGE) as u64);

        gc::collect(&ctx, &shared)
            .await
            .expect("the next collection");
        assert_eq!(stored(&ctx, 5).await, [3, 4, 5]);
        write(&ctx, 6).await;
    }
}
