//! Generations, the activation queue, the site publisher and boot recovery.
//!
//! Gated on `block-dev` for the same reason `dev_files.rs` is: these tests
//! drive the workspace half of the block (its routes and the
//! `TestContext::with_dev*` fixtures), which no build without that feature
//! compiles. The runtime half's own seed-to-live-site path is
//! `tests/site_runtime.rs`, on the `site-runtime` build.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::{
        auth::repo::users::InitialRole,
        dev::{
            activation::{self, ActivationError, ActivationIntent},
            artifacts, blobs,
            control::{DynamicBlockSpec, DynamicRoute, GenerationAnnouncement, RouteAccessKind},
            generation::{self, GenerationManifest, SiteManifest},
            repo::{
                self,
                generations::{self, GenerationCause, GenerationStatus, NewGeneration},
                runtime_state::{self, ActivationPhase, RuntimeState},
            },
            test_support::{
                dev_get, dev_post, dev_status, dev_with_accounts, signed_in_as, FakeControl,
            },
            workspace::{self, FileEntry},
            WAFER_GUEST_VERSION,
        },
    },
    test_support::{
        admin_msg, anon_msg, output_http_header, output_http_status, output_json,
        FailingDbOpContext, FailingServiceOpContext, HeldGet, TestContext,
    },
};
use serde_json::json;
use wafer_block::ServiceOp;
use wafer_run::{context::Context, streams::output::TerminalNotResponse, ErrorCode, WaferError};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Write `content` at `path`, expecting the file to hold `expected`.
async fn write_file(
    ctx: &TestContext,
    path: &str,
    content: &str,
    expected: Option<&str>,
) -> serde_json::Value {
    output_json(
        dev_post(
            ctx,
            "/b/dev/api/files/write",
            json!({"path": path, "content": content, "expected_sha256": expected}),
        )
        .await,
    )
    .await
}

/// The published site object at `key`, or `None` when nothing is there.
async fn served(ctx: &TestContext, key: &str) -> Option<Vec<u8>> {
    ctx.storage_get("wafer-run/web", "site", key).await.ok()
}

/// [`served`] for several files, as text, naming the ones that are not there.
async fn served_all(ctx: &TestContext, paths: &[&str]) -> Vec<String> {
    let mut contents = Vec::new();
    for path in paths {
        let content = served(ctx, path).await;
        contents.push(content.map_or_else(
            || format!("no {path}"),
            |bytes| String::from_utf8(bytes).expect("utf-8"),
        ));
    }
    contents
}

/// The workspace's site, as path and content hash: what the next site write
/// composes its generation from.
async fn workspace_site(ctx: &TestContext) -> Vec<(String, String)> {
    let ws = workspace::load(ctx).await.expect("read workspace.json");
    workspace::site_manifest(&ws)
        .into_iter()
        .map(|entry| (entry.path, entry.sha256))
        .collect()
}

/// The sha256 of `content`, as the files API reports it — the value a write
/// passes back as `expected_sha256`.
fn sha_of(content: &str) -> String {
    blobs::sha256_hex(content.as_bytes())
}

/// What `POST /b/dev/api/files/read` answers for `path`: the workspace's copy.
async fn read_file(ctx: &TestContext, path: &str) -> serde_json::Value {
    output_json(dev_post(ctx, "/b/dev/api/files/read", json!({"path": path})).await).await
}

/// The status and the `message` of a refused request.
async fn refusal(out: wafer_run::OutputStream) -> (u16, String) {
    let refused = wafer_block::http_codec::collect_http_response(out).await;
    let body: serde_json::Value = serde_json::from_slice(&refused.body).expect("json refusal");
    let message = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("a refusal carries a message: {body}"))
        .to_string();
    (refused.status, message)
}

/// The dev block's own handler for `msg`, over `over` instead of the
/// fixture's context: how a request meets a call that is refused or fails
/// underneath it.
async fn handled_over(
    ctx: &TestContext,
    over: &dyn Context,
    msg: wafer_run::Message,
    body: serde_json::Value,
) -> wafer_run::OutputStream {
    let dev = ctx
        .blocks
        .lock()
        .expect("blocks mutex")
        .get(impresspress_core::blocks::dev::BLOCK_NAME)
        .cloned()
        .expect("the fixture registers the dev block");
    dev.handle(
        over,
        msg,
        wafer_run::InputStream::from_bytes(serde_json::to_vec(&body).expect("encode body")),
    )
    .await
}

/// Wait for a call to park on `hold`. Bounded as the park itself is, so a
/// call that never comes is a failure and not a hang.
async fn once_parked(hold: &HeldGet) {
    for _ in 0..100_000 {
        if hold.was_reached() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("no call parked, so there is nothing to interleave with");
}

/// Let `request` get as far as it can while something else stands still, and
/// see that it waits there.
async fn still_waits<T>(request: &mut (impl std::future::Future<Output = T> + Unpin)) {
    for _ in 0..100 {
        assert!(
            futures::poll!(&mut *request).is_pending(),
            "the request finished without waiting"
        );
        tokio::task::yield_now().await;
    }
}

/// Poll `request` until `reached` says it has got where the test wants it, and
/// leave it suspended there. Dropped after that, it is a process that ended at
/// that point.
async fn drive_until<T>(
    request: &mut (impl std::future::Future<Output = T> + Unpin),
    reached: impl Fn() -> bool,
) {
    while !reached() {
        assert!(
            futures::poll!(&mut *request).is_pending(),
            "the request finished without stopping there"
        );
        tokio::task::yield_now().await;
    }
}

// ---------------------------------------------------------------------------
// A site write publishes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_site_write_creates_and_activates_a_generation_without_rebuilding_the_runtime() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let w = write_file(&ctx, "site/index.html", "<h1>v1</h1>", None).await;
    assert_eq!(w["generation"]["cause"], "site_write");
    assert_eq!(w["generation"]["status"], "active");
    assert_eq!(w["generation"]["site_files"], 1);
    assert_eq!(w["generation"]["blocks"], 0);
    assert!(
        control.rebuilds().is_empty(),
        "site-only changes never rebuild the runtime: {:?}",
        control.rebuilds()
    );

    // The published site folder holds exactly the manifest.
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(b"<h1>v1</h1>".as_slice())
    );

    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], w["generation"]["id"]);
    // Nothing is in flight once the request has answered.
    assert_eq!(status["activation"], serde_json::Value::Null);
}

// ---------------------------------------------------------------------------
// An activation is announced to the page (design §2.6)
// ---------------------------------------------------------------------------

/// The announcement an activation of generation `id` is expected to make.
fn announced(
    id: &serde_json::Value,
    cause: GenerationCause,
    paths: &[&str],
) -> GenerationAnnouncement {
    GenerationAnnouncement {
        id: id.as_str().expect("generation id").to_string(),
        cause,
        changed_paths: paths.iter().map(|p| p.to_string()).collect(),
    }
}

#[tokio::test]
async fn a_site_write_announces_its_generation_with_the_paths_it_published() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let first = write_file(&ctx, "site/index.html", "<h1>v1</h1>", None).await;
    assert_eq!(
        control.announcements(),
        vec![announced(
            &first["generation"]["id"],
            GenerationCause::SiteWrite,
            &["site/index.html"],
        )]
    );

    // Only what this generation published: the unchanged `index.html` is not
    // named again, which is what lets the page treat a stylesheet edit as
    // CSS-only.
    let second = write_file(&ctx, "site/style.css", "a{}", None).await;
    assert_eq!(
        control.announcements(),
        vec![
            announced(
                &first["generation"]["id"],
                GenerationCause::SiteWrite,
                &["site/index.html"],
            ),
            announced(
                &second["generation"]["id"],
                GenerationCause::SiteWrite,
                &["site/style.css"],
            ),
        ]
    );
}

#[tokio::test]
async fn a_site_delete_announces_the_path_it_removed() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let w = write_file(&ctx, "site/a.css", "a{}", None).await;

    let d = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/delete",
            json!({"path": "site/a.css", "expected_sha256": w["sha256"]}),
        )
        .await,
    )
    .await;
    assert_eq!(
        control.announcements().last(),
        Some(&announced(
            &d["generation"]["id"],
            GenerationCause::SiteDelete,
            &["site/a.css"],
        ))
    );
}

#[tokio::test]
async fn deleting_a_site_file_removes_it_from_the_served_folder() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    let w = write_file(&ctx, "site/a.css", "a{}", None).await;
    let sha = w["sha256"].as_str().expect("sha256").to_string();
    assert_eq!(
        served(&ctx, "a.css").await.as_deref(),
        Some(b"a{}".as_slice())
    );

    let d = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/delete",
            json!({"path": "site/a.css", "expected_sha256": sha}),
        )
        .await,
    )
    .await;
    assert_eq!(d["generation"]["cause"], "site_delete");
    assert_eq!(d["generation"]["site_files"], 0);
    // A delete activates as a write does, and reports the same phases.
    let phases: Vec<&str> = d["progress"]
        .as_array()
        .unwrap_or_else(|| panic!("a site delete carries its progress: {d}"))
        .iter()
        .map(|step| step["phase"].as_str().expect("phase"))
        .collect();
    assert_eq!(phases, ["validating", "publishing", "active"]);
    assert!(
        served(&ctx, "a.css").await.is_none(),
        "the published site must not keep a file the generation dropped"
    );
}

#[tokio::test]
async fn block_source_writes_do_not_create_generations() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    let w = write_file(&ctx, "blocks/hello/src/lib.rs", "// rust", None).await;
    assert_eq!(w["generation"], serde_json::Value::Null);
    // Nothing activated, so no phase ran.
    assert_eq!(w["progress"], json!([]));

    let l = output_json(dev_get(&ctx, "/b/dev/api/generations").await).await;
    assert!(
        l["generations"].as_array().expect("generations").is_empty(),
        "only a compile publishes a block: {l}"
    );
    assert_eq!(
        dev_status(&ctx).await["active_generation"],
        serde_json::Value::Null
    );

    // Deleting block source publishes nothing either.
    let sha = w["sha256"].as_str().expect("sha256").to_string();
    let d = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/delete",
            json!({"path": "blocks/hello/src/lib.rs", "expected_sha256": sha}),
        )
        .await,
    )
    .await;
    assert_eq!(d["generation"], serde_json::Value::Null);
    assert_eq!(d["progress"], json!([]));
}

/// Validation asks whether the blobs and artifacts the manifest names are
/// stored on every activation — every keystroke-save included. Asking by
/// downloading would make each save transfer every blob of the site and every
/// block's artifact (up to 4 MiB each), so an activation must read in full
/// only what it publishes. And a site write probes only the blobs it adds: the
/// generation it follows was validated when it activated, and the collector
/// keeps every blob a retained generation names.
///
/// Counted at the object store, underneath the storage block: a buffered `get`
/// is a full-body read, a `get_streaming` answers from the object's metadata
/// and transfers only what its consumer reads.
#[tokio::test]
async fn a_site_write_reads_in_full_only_the_content_it_publishes() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let shared = ctx.dev_shared();

    // A live block and two site files: everything validation has to vouch for
    // on the next save.
    write_file(&ctx, "site/index.html", "<h1>v1</h1>", None).await;
    write_file(&ctx, "site/style.css", "h1{}", None).await;
    let intent = compile_of(&ctx, &["hello"]).await;
    activation::request(
        &ctx,
        &shared,
        GenerationCause::BlockCompile,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect("the block activates");

    let before = ctx.storage_reads().len();
    write_file(
        &ctx,
        "site/index.html",
        "<h1>v2</h1>",
        Some(&sha_of("<h1>v1</h1>")),
    )
    .await;
    let reads: Vec<String> = ctx.storage_reads()[before..].to_vec();

    // The one blob a full read is owed: the changed page, which the publisher
    // copies into the site folder. Nothing else — not the unchanged
    // stylesheet, not the new page a second time.
    let published = format!("get impresspress/dev/blobs/{}", sha_of("<h1>v2</h1>"));
    let full_blob_reads: Vec<&String> = reads
        .iter()
        .filter(|read| read.starts_with("get impresspress/dev/blobs/"))
        .collect();
    assert_eq!(full_blob_reads, vec![&published], "all reads: {reads:#?}");
    // And no artifact read of any kind: the builds ledger answers for them.
    assert!(
        !reads
            .iter()
            .any(|read| read.contains("impresspress/dev/artifacts/")),
        "all reads: {reads:#?}",
    );
    // The presence check ran, as a probe, for the one blob the write added —
    // and not for the unchanged stylesheet, which the generation before this
    // one already vouched for.
    assert!(
        reads.contains(&format!(
            "get_streaming impresspress/dev/blobs/{}",
            sha_of("<h1>v2</h1>")
        )),
        "all reads: {reads:#?}",
    );
    assert!(
        !reads.iter().any(|read| read.ends_with(&sha_of("h1{}"))),
        "all reads: {reads:#?}",
    );
}

/// A site write trusts only the generation it follows, and it still probes
/// what it adds: a manifest naming a new blob that is not stored is refused,
/// with the missing content named, although every other blob it names is one
/// the active generation already vouched for.
#[tokio::test]
async fn a_site_write_whose_new_blob_is_missing_is_refused() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let shared = ctx.dev_shared();
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;

    // The active site plus one new stylesheet whose blob was written and then
    // removed behind the activation's back.
    let mut site = site_of(&ctx, "v1").await;
    let (gone, _stored) = blobs::put(&ctx, b"h1{}").await.expect("store the blob");
    blobs::delete(&ctx, &gone).await.expect("remove the blob");
    site.files.push(FileEntry {
        path: "style.css".to_string(),
        sha256: gone.clone(),
        size: 4,
    });

    let err = activation::request(
        &ctx,
        &shared,
        GenerationCause::SiteWrite,
        ActivationIntent::BlockSet {
            site: Some(site),
            blocks: Vec::new(),
        },
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a new blob that is not stored cannot activate");
    assert_eq!(err.status(), 422, "{err:?}");
    assert!(
        matches!(&err, ActivationError::Validation(missing)
            if missing.len() == 1 && missing[0].contains(&gone)),
        "{err:?}"
    );
    assert_eq!(
        dev_status(&ctx).await["active_generation"]["id"],
        g1["generation"]["id"]
    );
}

/// A rollback trusts nothing: every blob the generation it republishes names
/// is probed — including the ones the generation it replaces also names,
/// which the collector could not have removed. Rollbacks are rare, so they
/// deliberately skip the shortcut an everyday edit takes (defence in depth).
#[tokio::test]
async fn a_rollback_probes_every_blob_it_republishes() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    // The target holds v1 and the stylesheet; the generation it replaces
    // holds v2 and the same stylesheet.
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    let target = write_file(&ctx, "site/style.css", "h1{}", None).await["generation"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;

    let before = ctx.storage_reads().len();
    let out = dev_post(
        &ctx,
        &format!("/b/dev/api/generations/{target}/rollback"),
        json!({}),
    )
    .await;
    assert_eq!(output_http_status(out).await, 200);
    let reads: Vec<String> = ctx.storage_reads()[before..].to_vec();

    for content in ["v1", "h1{}"] {
        assert!(
            reads.contains(&format!(
                "get_streaming impresspress/dev/blobs/{}",
                sha_of(content)
            )),
            "{content:?} was not probed; all reads: {reads:#?}",
        );
    }
}

// ---------------------------------------------------------------------------
// Driving the queue directly
// ---------------------------------------------------------------------------

/// A site manifest holding one `index.html` with `content`, its blob stored.
async fn site_of(ctx: &TestContext, content: &str) -> SiteManifest {
    let (sha256, _stored) = blobs::put(ctx, content.as_bytes())
        .await
        .expect("store the blob a manifest names");
    SiteManifest {
        files: vec![FileEntry {
            path: "index.html".to_string(),
            sha256,
            size: content.len() as u64,
        }],
    }
}

/// One block named `name`, stored the way staging stores one — a build row,
/// then the artifact — so validation passes.
///
/// The row is not decoration: activation answers "is this artifact stored?"
/// from the builds ledger (`activation::missing_content`), and every path that
/// stores an artifact in production writes one. A spec whose bytes were put
/// with no row is a state only a test can build.
async fn block_spec(ctx: &TestContext, name: &str) -> DynamicBlockSpec {
    // Distinct bytes per block, so two specs are distinguishable by artifact
    // as well as by name.
    let bytes = format!("\0asm\x01{name}").into_bytes();
    let registered = format!("site/{name}");
    repo::builds::insert(
        ctx,
        &repo::builds::NewBuild {
            block_name: registered.clone(),
            source_manifest_sha256: "src".to_string(),
            artifact_sha256: blobs::sha256_hex(&bytes),
            block_info_json: "null".to_string(),
            diagnostics_json: "[]".to_string(),
            compiler_version: "rubrc@pinned".to_string(),
            artifact_bytes: bytes.len() as u64,
        },
    )
    .await
    .expect("record the build");
    let artifact_sha256 = artifacts::put(ctx, &bytes)
        .await
        .expect("store the artifact a manifest names");
    DynamicBlockSpec {
        name: registered,
        artifact_sha256,
        routes: vec![DynamicRoute {
            prefix: format!("/b/{name}/"),
            access: RouteAccessKind::Public,
        }],
        capabilities: wafer_block::BlockCapabilities::default(),
        wafer_guest_version: WAFER_GUEST_VERSION,
    }
}

/// The intent Task 8 will produce from a successful compile: the workspace's
/// own site, plus this block set.
async fn compile_of(ctx: &TestContext, names: &[&str]) -> ActivationIntent {
    let mut blocks = Vec::new();
    for name in names {
        blocks.push(block_spec(ctx, name).await);
    }
    ActivationIntent::BlockSet { site: None, blocks }
}

/// The block names the active generation declares, sorted.
async fn active_block_names(ctx: &TestContext) -> Vec<String> {
    let status = dev_status(ctx).await;
    let mut names: Vec<String> = status["blocks"]
        .as_array()
        .expect("blocks")
        .iter()
        .map(|b| b["name"].as_str().expect("name").to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn rollback_republishes_an_earlier_generation_as_a_new_one() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );

    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let r = output_json(
        dev_post(
            &ctx,
            &format!("/b/dev/api/generations/{id1}/rollback"),
            json!({}),
        )
        .await,
    )
    .await;
    assert_eq!(r["generation"]["cause"], "rollback");
    assert_ne!(r["generation"]["id"], json!(id1), "history is append-only");
    assert!(
        r["generation"]["parent_id"].is_string(),
        "a rollback is derived from whatever was live, not from its target"
    );
    // The progress list ends at `active`, as every activation's does.
    let phases: Vec<&str> = r["progress"]
        .as_array()
        .expect("progress")
        .iter()
        .map(|s| s["phase"].as_str().expect("phase"))
        .collect();
    assert_eq!(phases.last(), Some(&"active"), "{phases:?}");
    assert!(
        !phases.contains(&"building_runtime"),
        "a site-only rollback rebuilds nothing"
    );

    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
    // The workspace follows the rollback so the next edit starts from v1.
    let read = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/read",
            json!({"path": "site/index.html"}),
        )
        .await,
    )
    .await;
    assert_eq!(read["content"], "v1");
    assert_eq!(read["sha256"], json!(sha1));
}

/// A rollback replaces the workspace's site before it goes live, so a
/// workspace that cannot be saved is a rollback that did not happen: the
/// site, the workspace and the ledger all say what they said before, and the
/// same rollback can be sent again.
#[tokio::test]
async fn a_rollback_whose_workspace_update_fails_changes_nothing() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let g2 = write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;

    // The publish goes through; the save of `workspace.json` that adopts the
    // rolled-back site does not.
    ctx.fail_next_storage_put_to("impresspress/dev", "", "workspace.json", "disk is full");
    let rollback_path = format!("/b/dev/api/generations/{id1}/rollback");
    let (status, message) = refusal(dev_post(&ctx, &rollback_path, json!({})).await).await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("disk is full"), "{message}");

    // What was live is live, in the folder, in the workspace and in the
    // ledger, and the generation that did not make it says why.
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
    assert_eq!(
        read_file(&ctx, "site/index.html").await["content"],
        "v2",
        "the workspace still holds the site that is live"
    );
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], g2["generation"]["id"]);
    assert_eq!(status["active_generation"]["status"], "active");
    assert_eq!(status["activation"], serde_json::Value::Null);
    let newest = &list_generations(&ctx, Some(1)).await["generations"][0];
    assert_eq!(newest["cause"], "rollback");
    assert_eq!(newest["status"], "failed");
    assert_eq!(newest["failure_message"], json!(message));
    // Nothing went live, so no page was told anything did.
    assert_eq!(control.announcements().len(), 2);

    // The same rollback again, with nothing in its way.
    let retried = output_json(dev_post(&ctx, &rollback_path, json!({})).await).await;
    assert_eq!(retried["generation"]["cause"], "rollback", "{retried}");
    assert_eq!(retried["generation"]["status"], "active", "{retried}");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
    assert_eq!(read_file(&ctx, "site/index.html").await["content"], "v1");
}

/// A rollback rewrites the workspace as well as publishing, and both have to
/// happen under one queue lease.
///
/// The window this closes: with the adoption outside the queue, a site write
/// admitted while the rollback was in flight dequeued *between* the rollback's
/// publish and its workspace rewrite. It composed its manifest from the
/// workspace the rollback had not yet touched, republished the pre-rollback
/// site over the rolled-back one, and the adoption then rewrote the workspace
/// to the rollback's — leaving the published folder and the workspace
/// disagreeing, with nothing left to reconcile them.
#[tokio::test]
async fn a_site_write_racing_a_rollback_leaves_the_workspace_and_the_site_agreeing() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let shared = ctx.dev_shared();

    // g1: v1 and no blocks — the rollback target.
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    // A block, so rolling back to g1 changes the block set and therefore
    // rebuilds — which is the one place the fixture can hold the queue open.
    activation::request(
        &ctx,
        &shared,
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("the block activates");
    // v2, so the workspace and the rollback target genuinely differ.
    write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;

    let rollback_path = format!("/b/dev/api/generations/{id1}/rollback");
    let v2 = sha_of("v2");
    let release = control.gate_next_rebuild();
    let (rollback, write, ()) = tokio::join!(
        dev_post(&ctx, &rollback_path, json!({})),
        write_file(&ctx, "site/index.html", "v3", Some(&v2)),
        async {
            let _ = release.send(());
        },
    );
    let rollback = output_json(rollback).await;
    assert_eq!(rollback["generation"]["cause"], "rollback", "{rollback}");
    assert!(write["generation"].is_object(), "{write}");

    // The last intent to dequeue was the site write, and it composed its
    // manifest from the workspace the rollback had already adopted — so the
    // two agree, and they agree on the rolled-back content.
    let published = served(&ctx, "index.html").await;
    assert_eq!(published.as_deref(), Some(&b"v1"[..]));
    let read = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/read",
            json!({"path": "site/index.html"}),
        )
        .await,
    )
    .await;
    assert_eq!(read["content"], "v1", "{read}");
    assert_eq!(read["sha256"], json!(sha_of("v1")));

    // Two rebuilds — the compile and the rollback. A site-only publish never
    // rebuilds, whichever generation it is composed against.
    assert_eq!(control.rebuilds().len(), 2);
}

#[tokio::test]
async fn a_failed_runtime_rebuild_leaves_the_previous_generation_active() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;
    let before = dev_status(&ctx).await;

    control.fail_next_rebuild("wasmi: boom");
    // Task 8 stages a block; here drive the queue directly with a manifest
    // that carries one.
    let err = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a refused rebuild must refuse the activation");
    assert!(
        matches!(&err, ActivationError::Runtime(m) if m.contains("boom")),
        "{err:?}"
    );

    let after = dev_status(&ctx).await;
    assert_eq!(
        after["active_generation"]["id"],
        before["active_generation"]["id"]
    );
    // The journal is back at rest: nothing is owed on the next boot.
    assert_eq!(after["activation"], serde_json::Value::Null);
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    let l = output_json(dev_get(&ctx, "/b/dev/api/generations").await).await;
    assert_eq!(l["generations"][0]["status"], "failed");
    assert_eq!(l["generations"][0]["cause"], "block_compile");
    assert_eq!(l["generations"][1]["status"], "active");
    // A generation that never went live is never announced: only the site
    // write before it reached the page.
    let announcements = control.announcements();
    assert_eq!(announcements.len(), 1, "{announcements:?}");
    assert_eq!(announcements[0].id, before["active_generation"]["id"]);
}

#[tokio::test]
async fn a_manifest_naming_content_that_is_not_stored_is_refused() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    // An explicit site (rather than the workspace's own) is the only way to
    // name content the store does not hold: a `SiteOnly` intent reads the
    // workspace, whose every entry is stored by construction.
    let mut site = site_of(&ctx, "v1").await;
    site.files[0].sha256 = blobs::sha256_hex(b"never stored");

    let err = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::SiteWrite,
        ActivationIntent::BlockSet {
            site: Some(site),
            blocks: Vec::new(),
        },
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a manifest naming content that is not stored cannot activate");
    assert!(matches!(err, ActivationError::Validation(_)), "{err:?}");
    assert_eq!(err.status(), 422);

    // The staged generation is on the ledger as `failed`, not silently gone.
    let l = output_json(dev_get(&ctx, "/b/dev/api/generations").await).await;
    assert_eq!(l["generations"][0]["status"], "failed");
    assert_eq!(
        dev_status(&ctx).await["active_generation"],
        serde_json::Value::Null
    );
}

/// The 422 as a caller sees it, through a real endpoint: a rollback to a
/// generation whose blobs have been collected.
#[tokio::test]
async fn rolling_back_to_a_generation_whose_content_is_gone_is_a_422() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;

    blobs::delete(&ctx, &sha1).await.expect("collect the blob");

    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let out = dev_post(
        &ctx,
        &format!("/b/dev/api/generations/{id1}/rollback"),
        json!({}),
    )
    .await;
    assert_eq!(output_http_status(out).await, 422);

    // Nothing moved: the site and the workspace both still hold v2.
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
    let read = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/read",
            json!({"path": "site/index.html"}),
        )
        .await,
    )
    .await;
    assert_eq!(read["content"], "v2");
}

/// A generation that failed says why, wherever the ledger is read — not only
/// in the refusal of the request that staged it. An agent that comes back
/// later (another tab, the next session, after boot recovery abandoned an
/// activation) has only the ledger to ask.
#[tokio::test]
async fn a_failed_generation_publishes_why_it_failed() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;
    blobs::delete(&ctx, &sha1).await.expect("collect the blob");

    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let refusal = match dev_post(
        &ctx,
        &format!("/b/dev/api/generations/{id1}/rollback"),
        json!({}),
    )
    .await
    .collect_buffered()
    .await
    {
        Err(TerminalNotResponse::Error(e)) => e.message,
        other => panic!("a rollback to collected content is refused: {other:?}"),
    };

    let listed = output_json(dev_get(&ctx, "/b/dev/api/generations").await).await;
    let failed = &listed["generations"][0];
    assert_eq!(failed["status"], "failed", "{listed}");
    // The same words the refusal carried, and they name what is missing.
    assert_eq!(failed["failure_message"], refusal.as_str(), "{listed}");
    assert!(
        refusal.contains(&format!("no blob is stored for site content {sha1}")),
        "{refusal}"
    );

    let failed_id = failed["id"].as_str().expect("id");
    let detail =
        output_json(dev_get(&ctx, &format!("/b/dev/api/generations/{failed_id}")).await).await;
    assert_eq!(
        detail["summary"]["failure_message"],
        refusal.as_str(),
        "{detail}"
    );

    // A generation that did not fail carries `null`, not an absent field.
    let active = &listed["generations"][1];
    assert_eq!(active["status"], "active", "{listed}");
    assert_eq!(
        active.get("failure_message"),
        Some(&serde_json::Value::Null),
        "{listed}"
    );
    assert_eq!(
        dev_status(&ctx).await["active_generation"].get("failure_message"),
        Some(&serde_json::Value::Null)
    );
}

// ---------------------------------------------------------------------------
// The journal first, then the site
// ---------------------------------------------------------------------------

/// The journal names a generation, and is saved, before the first of its
/// files is written. So a process that ends any time after that — here at the
/// earliest moment, with the save still under way — leaves a journal its next
/// start finishes from.
#[tokio::test]
async fn nothing_is_published_before_the_journal_is_saved() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;

    let saves = control.persists();
    let _held = control.gate_next_persist();
    let v1 = sha_of("v1");
    let mut write = Box::pin(write_file(&ctx, "site/index.html", "v2", Some(&v1)));
    drive_until(&mut write, || control.persists() > saves).await;

    // The journal says what is being published, and none of it is yet.
    let status = dev_status(&ctx).await;
    assert_eq!(status["activation"]["phase"], "publishing", "{status}");
    let publishing = status["activation"]["generation_id"].clone();
    assert!(publishing.is_string(), "{status}");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    // The process ends here, and the next one starts.
    drop(write);
    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], publishing);
    assert_eq!(status["activation"], serde_json::Value::Null);
}

/// A journal that cannot be saved stops the publish before it starts: the
/// request is refused with the reason, and no file of the site is touched.
#[tokio::test]
async fn a_publish_whose_journal_cannot_be_saved_changes_nothing() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;

    control.fail_next_persist("disk is full");
    let before = ctx.storage_ops().len();
    let (status, message) = refusal(
        dev_post(
            &ctx,
            "/b/dev/api/files/write",
            json!({
                "path": "site/index.html",
                "content": "v2",
                "expected_sha256": sha_of("v1"),
            }),
        )
        .await,
    )
    .await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("disk is full"), "{message}");

    let ops = ctx.storage_ops()[before..].to_vec();
    assert!(
        !ops.iter().any(|op| op.contains("wafer-run/web/site")),
        "the published site is not written to: {ops:#?}"
    );
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], g1["generation"]["id"]);
    assert_eq!(status["activation"], serde_json::Value::Null);
    let newest = &list_generations(&ctx, Some(1)).await["generations"][0];
    assert_eq!(newest["status"], "failed");
    assert_eq!(newest["failure_message"], json!(message));
}

/// The same for a generation with a new block: by then its runtime is built
/// and swapped in, so the one that was serving goes back.
#[tokio::test]
async fn a_new_block_whose_journal_cannot_be_saved_is_not_left_running() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let intent = compile_of(&ctx, &["hello"]).await;

    control.fail_next_persist("disk is full");
    let err = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a journal that cannot be saved must fail the activation");
    assert!(err.to_string().contains("disk is full"), "{err}");

    assert_eq!(control.rebuilds().len(), 1);
    assert_eq!(control.restores(), 1, "the retained runtime went back");
    assert_eq!(control.live_blocks(), None);
    assert_eq!(
        dev_status(&ctx).await["activation"],
        serde_json::Value::Null
    );
}

/// A store that does not answer while a rollback is being checked says
/// nothing about the content the rollback names, so it is an error rather
/// than a refusal of the request — and it ends the activation like any other:
/// the generation is `failed` with the reason and nothing is in flight.
#[tokio::test]
async fn an_error_while_checking_a_rollback_leaves_nothing_in_flight() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let g2 = write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;

    // Activation opens every blob a rollback names (`blobs::exists`) with a
    // streaming read; nothing else on this path makes one.
    let unanswered = FailingServiceOpContext::failing_with(
        ctx.clone(),
        "wafer-run/storage",
        vec![ServiceOp::STORAGE_GET_STREAMING],
        WaferError::new(ErrorCode::Internal, "the store did not answer"),
    );
    let (status, message) = refusal(
        handled_over(
            &ctx,
            &unanswered,
            admin_msg("create", &format!("/b/dev/api/generations/{id1}/rollback")),
            json!({}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("the store did not answer"), "{message}");

    let newest = &list_generations(&ctx, Some(1)).await["generations"][0];
    assert_eq!(newest["cause"], "rollback");
    assert_eq!(newest["status"], "failed");
    assert_eq!(newest["failure_message"], json!(message));
    let status = dev_status(&ctx).await;
    assert_eq!(status["activation"], serde_json::Value::Null);
    assert_eq!(status["active_generation"]["id"], g2["generation"]["id"]);
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
}

/// Take away the ledger row of the generation that is being published. The
/// activation does everything it would have done, except that its commit
/// fails.
async fn delete_the_row_in_flight(ctx: &TestContext) {
    let journal = runtime_state::read(ctx).await.expect("read journal");
    let publishing = journal
        .desired_generation_id
        .expect("an activation is going on");
    generations::delete_many(ctx, &[publishing])
        .await
        .expect("delete the row");
}

/// The commit is the last thing that can fail, after the runtime, the site
/// and the workspace have all changed, so this is the failure that has the
/// most to put back.
#[tokio::test]
async fn a_rollback_whose_commit_fails_puts_back_everything_it_changed() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    // The target has no block; what is live has one, and another page.
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("the block activates");
    let live = write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;
    let live = live["generation"]["id"].as_str().expect("id").to_string();

    let publishing = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("v1"));
    let rollback_path = format!("/b/dev/api/generations/{id1}/rollback");
    let (refused, ()) = tokio::join!(dev_post(&ctx, &rollback_path, json!({})), async {
        once_parked(&publishing).await;
        delete_the_row_in_flight(&ctx).await;
        publishing.release();
    });
    assert!(!publishing.budget_expired());
    let (status, message) = refusal(refused).await;
    assert_eq!(status, 500, "{message}");

    // The runtime, the site and the workspace are what they were.
    assert_eq!(control.restores(), 1, "the retained runtime went back");
    let running: Vec<String> = control
        .live_blocks()
        .expect("a block set is live")
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    assert_eq!(running, vec!["site/hello".to_string()]);
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
    assert_eq!(read_file(&ctx, "site/index.html").await["content"], "v2");

    // And so is the ledger.
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], json!(live));
    assert_eq!(status["activation"], serde_json::Value::Null);
    assert_eq!(
        status_of_generation(&ctx, &live).await.as_deref(),
        Some("active")
    );
}

/// From the moment a rollback replaces the workspace's site until it is
/// through or undone, an edit that arrives waits. It is then made to what the
/// rollback leaves, and it is kept.
#[tokio::test]
async fn an_edit_that_arrives_while_a_rollback_is_undone_is_kept() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;

    let publishing = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("v1"));
    let rollback_path = format!("/b/dev/api/generations/{id1}/rollback");
    let (refused, edited) = tokio::join!(dev_post(&ctx, &rollback_path, json!({})), async {
        once_parked(&publishing).await;
        delete_the_row_in_flight(&ctx).await;
        // The next stop: the commit has failed and the site is going back.
        let undoing = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("v2"));
        publishing.release();
        once_parked(&undoing).await;

        let mut edit = Box::pin(write_file(&ctx, "site/new.txt", "new", None));
        still_waits(&mut edit).await;
        undoing.release();
        let edited = edit.await;
        assert!(!undoing.budget_expired());
        edited
    });
    assert_eq!(refusal(refused).await.0, 500);
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    assert_eq!(
        served_all(&ctx, &["index.html", "new.txt"]).await,
        ["v2", "new"]
    );
    assert_eq!(
        workspace_site(&ctx).await,
        [("index.html", sha_of("v2")), ("new.txt", sha_of("new"))]
            .map(|(path, sha)| (path.to_string(), sha))
    );
}

/// So does one that arrives while the rollback is being committed. That can
/// still fail, and the workspace then goes back to what it was before the
/// rollback, without anything that was saved to it in between.
#[tokio::test]
async fn an_edit_that_arrives_while_a_rollback_is_committed_is_kept() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;

    let (ctx, commit) = ctx.hold_next_database_batch(generations::TABLE);
    let rollback_path = format!("/b/dev/api/generations/{id1}/rollback");
    let (refused, edited) = tokio::join!(dev_post(&ctx, &rollback_path, json!({})), async {
        once_parked(&commit).await;
        let mut edit = Box::pin(write_file(&ctx, "site/new.txt", "new", None));
        still_waits(&mut edit).await;
        delete_the_row_in_flight(&ctx).await;
        commit.release();
        edit.await
    });
    assert!(!commit.budget_expired());
    assert_eq!(refusal(refused).await.0, 500);
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    assert_eq!(
        served_all(&ctx, &["index.html", "new.txt"]).await,
        ["v2", "new"]
    );
    assert_eq!(
        workspace_site(&ctx).await,
        [("index.html", sha_of("v2")), ("new.txt", sha_of("new"))]
            .map(|(path, sha)| (path.to_string(), sha))
    );
}

/// Once the commit is through the generation is live, and that is what the
/// caller is told, also when its row cannot be read back for the answer.
#[tokio::test]
async fn a_generation_whose_row_cannot_be_read_back_is_still_reported_live() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;

    // The write reads the active generation when it starts and its own when
    // it is done.
    let unreadable = FailingDbOpContext::new(
        ctx.clone(),
        vec![(ServiceOp::DATABASE_GET, generations::TABLE)],
    )
    .after_passing(1);
    let written = output_json(
        handled_over(
            &ctx,
            &unreadable,
            admin_msg("create", "/b/dev/api/files/write"),
            json!({
                "path": "site/index.html",
                "content": "v2",
                "expected_sha256": sha_of("v1"),
            }),
        )
        .await,
    )
    .await;
    let reported = &written["generation"];
    assert_eq!(reported["status"], "active", "{written}");

    // Word for word what the ledger holds.
    assert_eq!(
        *reported,
        dev_status(&ctx).await["active_generation"],
        "{written}"
    );
    assert!(reported["activated_at"].is_string(), "{written}");
}

// ---------------------------------------------------------------------------
// Boot recovery
// ---------------------------------------------------------------------------

/// Stage a generation the way a crashed activation would have left one: the
/// row exists, its blobs are stored, and the journal points at it mid-publish.
async fn insert_staged_generation(ctx: &TestContext, content: &str) -> String {
    let site = site_of(ctx, content).await;
    insert_staged_site(ctx, site).await
}

/// [`insert_staged_generation`] for a whole site manifest.
async fn insert_staged_site(ctx: &TestContext, site: SiteManifest) -> String {
    let state = runtime_state::read(ctx).await.expect("read journal");
    let id = repo::new_id();
    let mut manifest = GenerationManifest::staged(site, Vec::new());
    manifest.identify(id.clone(), state.active_generation_id.clone());

    generations::insert(
        ctx,
        &NewGeneration {
            id,
            parent_id: manifest.parent_id.clone(),
            cause: GenerationCause::SiteWrite,
            site_manifest_json: generation::canonical_text(&manifest.site).expect("canonical"),
            block_manifest_json: generation::canonical_text(&manifest.blocks).expect("canonical"),
            manifest_sha256: generation::manifest_sha256(&manifest).expect("hash"),
        },
    )
    .await
    .expect("stage the generation");

    runtime_state::write(
        ctx,
        &RuntimeState {
            desired_generation_id: Some(manifest.generation_id.clone()),
            activation_phase: ActivationPhase::Publishing,
            ..state
        },
    )
    .await
    .expect("journal the interrupted activation");
    manifest.generation_id
}

#[tokio::test]
async fn boot_converges_an_interrupted_activation() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;

    // Simulate a crash mid-activation: desired points at a staged generation.
    let staged = insert_staged_generation(&ctx, "v2").await;

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert!(
        blocks.is_empty(),
        "the active generation declares no blocks"
    );

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(state.active_generation_id.as_deref(), Some(staged.as_str()));
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
}

/// Boot convergence trusts nothing, by the same policy as a rollback: every
/// blob the generation it converges on names is probed — including the ones
/// the active generation also names, which a crash cannot have removed.
#[tokio::test]
async fn boot_convergence_probes_every_blob_it_publishes() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    write_file(&ctx, "site/style.css", "h1{}", None).await;

    // The interrupted generation adds a page and keeps the active stylesheet.
    let mut site = site_of(&ctx, "v2").await;
    site.files.push(FileEntry {
        path: "style.css".to_string(),
        sha256: sha_of("h1{}"),
        size: 4,
    });
    let staged = insert_staged_site(&ctx, site).await;

    let before = ctx.storage_reads().len();
    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    let reads: Vec<String> = ctx.storage_reads()[before..].to_vec();

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.active_generation_id.as_deref(), Some(staged.as_str()));
    for content in ["v2", "h1{}"] {
        assert!(
            reads.contains(&format!(
                "get_streaming impresspress/dev/blobs/{}",
                sha_of(content)
            )),
            "{content:?} was not probed; all reads: {reads:#?}",
        );
    }
}

/// Convergence that cannot succeed must still leave a coherent instance: the
/// previous generation live, its site published, and nothing owed.
#[tokio::test]
async fn a_failed_convergence_restores_the_previous_generation() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let active = g1["generation"]["id"].as_str().expect("id").to_string();

    let staged = insert_staged_generation(&ctx, "v2").await;
    // Collect the blob the staged generation names, so it can never activate.
    let (sha, _) = blobs::put(&ctx, b"v2").await.expect("hash");
    blobs::delete(&ctx, &sha).await.expect("collect");

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("a failed convergence is not a failed boot");
    assert!(blocks.is_empty());

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(state.active_generation_id.as_deref(), Some(active.as_str()));
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    let detail =
        output_json(dev_get(&ctx, &format!("/b/dev/api/generations/{staged}")).await).await;
    assert_eq!(detail["summary"]["status"], "failed");
}

/// With nothing live to put back, a boot that cannot finish what the journal
/// names leaves the published files as it found them: nothing it can read
/// says what else should be there.
#[tokio::test]
async fn a_failed_convergence_with_nothing_live_leaves_the_published_site_alone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;
    let staged = insert_staged_generation(&ctx, "v2").await;
    let state = runtime_state::read(&ctx).await.expect("read journal");
    runtime_state::write(
        &ctx,
        &RuntimeState {
            active_generation_id: None,
            desired_generation_id: Some(staged.clone()),
            activation_phase: ActivationPhase::Publishing,
            ..state
        },
    )
    .await
    .expect("journal");
    blobs::delete(&ctx, &sha_of("v2")).await.expect("delete");

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("a failed convergence is not a failed boot");
    assert!(blocks.is_empty(), "{blocks:?}");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
    assert_eq!(
        status_of_generation(&ctx, &staged).await.as_deref(),
        Some("failed")
    );
    assert_eq!(
        dev_status(&ctx).await["activation"],
        serde_json::Value::Null
    );
}

/// Publish `v1` with `a{}`, then `v2` with `b{}`, and roll back to the first
/// up to the moment its stylesheet is published and its `index.html`, which
/// is always last, is not. There the process ends: the request is dropped.
///
/// Returns the generation that was live, and still is.
async fn stop_a_rollback_half_way(ctx: &TestContext) -> String {
    write_file(ctx, "site/index.html", "v1", None).await;
    let target = write_file(ctx, "site/style.css", "a{}", None).await;
    let target = target["generation"]["id"].as_str().expect("id").to_string();
    write_file(ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;
    let live = write_file(ctx, "site/style.css", "b{}", Some(&sha_of("a{}"))).await;

    let hold = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("v1"));
    let rollback_path = format!("/b/dev/api/generations/{target}/rollback");
    let mut rollback = Box::pin(dev_post(ctx, &rollback_path, json!({})));
    drive_until(&mut rollback, || hold.was_reached()).await;
    drop(rollback);
    assert_eq!(
        served_all(ctx, &["index.html", "style.css"]).await,
        ["v2", "a{}"]
    );
    live["generation"]["id"].as_str().expect("id").to_string()
}

/// A rollback that ends half way is finished by the next start, the workspace
/// included. So the next edit builds on the site that was rolled back to
/// instead of bringing the replaced one back.
#[tokio::test]
async fn a_rollback_stopped_half_way_is_finished_at_boot() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    stop_a_rollback_half_way(&ctx).await;

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");

    // The next edit is to a file neither generation has.
    let edited = write_file(&ctx, "site/new.txt", "new", None).await;
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    assert_eq!(
        served_all(&ctx, &["index.html", "new.txt", "style.css"]).await,
        ["v1", "new", "a{}"]
    );
    assert_eq!(
        workspace_site(&ctx).await,
        [
            ("index.html", sha_of("v1")),
            ("new.txt", sha_of("new")),
            ("style.css", sha_of("a{}")),
        ]
        .map(|(path, sha)| (path.to_string(), sha))
    );
}

/// A rollback the next start cannot finish is undone there instead: the
/// folder the ended process left half published, and the workspace, whether
/// or not it had got as far as replacing that.
#[tokio::test]
async fn a_rollback_boot_cannot_finish_is_undone() {
    for adopted in [false, true] {
        let ctx = TestContext::with_dev(FakeControl::new()).await;
        let live = stop_a_rollback_half_way(&ctx).await;
        if adopted {
            // The save the rollback was about to make when it ended.
            let mut ws = workspace::load(&ctx).await.expect("read workspace.json");
            ws.insert("site/index.html", sha_of("v1"), 2);
            ws.insert("site/style.css", sha_of("a{}"), 3);
            workspace::save(&ctx, &ws)
                .await
                .expect("save workspace.json");
        }

        // Content the rollback needs is gone when the next process starts.
        blobs::delete(&ctx, &sha_of("v1")).await.expect("delete");
        activation::converge_on_boot(&ctx, &ctx.dev_shared())
            .await
            .expect("a rollback that cannot be finished is not a failed boot");

        let status = dev_status(&ctx).await;
        assert_eq!(status["active_generation"]["id"], json!(live));
        assert_eq!(status["activation"], serde_json::Value::Null);
        assert_eq!(
            served_all(&ctx, &["index.html", "style.css"]).await,
            ["v2", "b{}"],
            "the published site, adopted: {adopted}"
        );
        assert_eq!(
            workspace_site(&ctx).await,
            [("index.html", sha_of("v2")), ("style.css", sha_of("b{}"))]
                .map(|(path, sha)| (path.to_string(), sha)),
            "the workspace's site, adopted: {adopted}"
        );
    }
}

// ---------------------------------------------------------------------------
// What could not be put back
// ---------------------------------------------------------------------------

/// The files of both generations below.
const SITE: [&str; 3] = ["a.css", "b.css", "index.html"];
/// What the generation that is live has in them.
const LIVE: [&str; 3] = ["a2", "b2", "v2"];
/// What the one that is rolled back to has.
const TARGET: [&str; 3] = ["a1", "b1", "v1"];

/// A rollback that failed, and could not be undone.
struct Owed {
    /// The generation that was live, and still is.
    live: String,
    /// The one that did not go live.
    failed: String,
    /// The answer to the rollback.
    message: String,
}

/// Publish `contents` in [`SITE`] as one generation, over the files `replaced`
/// describes, and return its id.
async fn publish(ctx: &TestContext, contents: [&str; 3], replaced: Option<[&str; 3]>) -> String {
    let files: Vec<serde_json::Value> = SITE
        .iter()
        .enumerate()
        .map(|(n, path)| {
            json!({
                "path": format!("site/{path}"),
                "content": contents[n],
                "expected_sha256": replaced.map(|contents| sha_of(contents[n])),
            })
        })
        .collect();
    let written = output_json(
        dev_post(
            ctx,
            "/b/dev/api/files/write-batch",
            json!({ "files": files }),
        )
        .await,
    )
    .await;
    written["generation"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a generation is published: {written}"))
        .to_string()
}

/// Publish [`TARGET`] and then [`LIVE`], and roll back to the first on a disk
/// with room for `room` more files. The rollback stops at the first that does
/// not fit; with room for its site and for the workspace, it stops at its
/// commit instead. The disk is full by then, so what the rollback has changed
/// cannot be put back.
///
/// The disk stays full until `TestContext::free_storage`.
async fn fail_a_rollback_and_its_undo(ctx: &TestContext, room: usize) -> Owed {
    let target = publish(ctx, TARGET, None).await;
    let live = publish(ctx, LIVE, Some(TARGET)).await;
    let commit_fails = commit_fails(ctx);
    let over: &dyn Context = if room > SITE.len() {
        &commit_fails
    } else {
        ctx
    };

    ctx.fill_storage_after(room, "disk is full");
    let (status, message) = refusal(roll_back(ctx, over, &target).await).await;
    assert_eq!(status, 500, "{message}");

    let newest = &list_generations(ctx, Some(1)).await["generations"][0];
    assert_eq!(newest["cause"], "rollback");
    Owed {
        live,
        failed: newest["id"].as_str().expect("id").to_string(),
        message,
    }
}

/// `ctx`, with a ledger that refuses the commit of the next activation and
/// nothing after it.
fn commit_fails(ctx: &TestContext) -> FailingDbOpContext {
    let batch = (ServiceOp::DATABASE_BATCH, generations::TABLE);
    // The first one stages the generation.
    FailingDbOpContext::new(ctx.clone(), vec![batch])
        .after_passing(1)
        .once()
}

/// The answer to a rollback to `target`, handled over `over`.
async fn roll_back(ctx: &TestContext, over: &dyn Context, target: &str) -> wafer_run::OutputStream {
    let path = format!("/b/dev/api/generations/{target}/rollback");
    handled_over(ctx, over, admin_msg("create", &path), json!({})).await
}

/// That nothing is owed any more: `owed.live` is what is live, nothing is in
/// flight, and the rollback is `failed` for the reason it was answered with.
async fn assert_settled(ctx: &TestContext, owed: &Owed, live: &str) {
    let status = dev_status(ctx).await;
    assert_eq!(status["active_generation"]["id"], json!(live), "{status}");
    assert_eq!(status["activation"], serde_json::Value::Null, "{status}");
    let row = generations::get(ctx, &owed.failed).await.expect("row");
    assert_eq!(row.status, GenerationStatus::Failed);
    assert_eq!(row.failure_message.as_deref(), Some(owed.message.as_str()));
}

/// The workspace's site as [`workspace_site`] returns it, for `contents`.
fn as_site<const N: usize>(paths: [&str; N], contents: [&str; N]) -> Vec<(String, String)> {
    paths
        .into_iter()
        .zip(contents)
        .map(|(path, content)| (path.to_string(), sha_of(content)))
        .collect()
}

/// A disk that is full stops a publish half way, and stops what would put it
/// back. The next edit does that first, whatever file it is to, so that every
/// file is served as the workspace has it.
#[tokio::test]
async fn an_edit_first_puts_back_what_a_failed_publish_left() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, 1).await;
    assert_eq!(served_all(&ctx, &SITE).await, ["a1", "b2", "v2"]);

    ctx.free_storage();
    let edited = write_file(&ctx, "site/new.txt", "new", None).await;
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    let paths = ["a.css", "b.css", "index.html", "new.txt"];
    assert_eq!(served_all(&ctx, &paths).await, ["a2", "b2", "v2", "new"]);
    assert_eq!(
        workspace_site(&ctx).await,
        as_site(paths, ["a2", "b2", "v2", "new"])
    );
    let edit = edited["generation"]["id"].as_str().expect("id");
    assert_settled(&ctx, &owed, edit).await;
}

/// So does the next start. It does not finish the publish: its caller was
/// told that it failed, and that is what the generation goes on saying.
#[tokio::test]
async fn a_start_puts_back_what_a_failed_publish_left() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, 1).await;
    ctx.free_storage();

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert_eq!(served_all(&ctx, &SITE).await, LIVE);
    assert_eq!(workspace_site(&ctx).await, as_site(SITE, LIVE));
    assert_settled(&ctx, &owed, &owed.live).await;
}

/// A rollback that got as far as the workspace is put back there too.
#[tokio::test]
async fn a_start_puts_back_the_workspace_a_failed_rollback_left() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    // Room for the site and the workspace; then the commit fails.
    let owed = fail_a_rollback_and_its_undo(&ctx, SITE.len() + 1).await;
    assert_eq!(served_all(&ctx, &SITE).await, TARGET);
    assert_eq!(workspace_site(&ctx).await, as_site(SITE, TARGET));
    ctx.free_storage();

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert_eq!(served_all(&ctx, &SITE).await, LIVE);
    assert_eq!(workspace_site(&ctx).await, as_site(SITE, LIVE));
    assert_settled(&ctx, &owed, &owed.live).await;
}

/// An edit is made to the site that is live, not to the one a rollback that
/// failed left in the workspace. So its author, who was told that the
/// rollback failed, can go on from the file as it was.
#[tokio::test]
async fn an_edit_after_a_failed_rollback_builds_on_the_live_site() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, SITE.len() + 1).await;
    ctx.free_storage();

    let edited = write_file(&ctx, "site/index.html", "v3", Some(&sha_of("v2"))).await;
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    assert_eq!(served_all(&ctx, &SITE).await, ["a2", "b2", "v3"]);
    assert_eq!(
        workspace_site(&ctx).await,
        as_site(SITE, ["a2", "b2", "v3"])
    );
    let edit = edited["generation"]["id"].as_str().expect("id");
    assert_settled(&ctx, &owed, edit).await;
}

/// What a publish added is removed first when it is undone. On a disk that it
/// has filled, that is the room for what it replaced.
#[tokio::test]
async fn what_a_failed_publish_added_makes_room_for_what_it_replaced() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    write_file(&ctx, "site/b.css", "b2", Some(&sha_of("b1"))).await;
    let deleted = output_json(
        dev_post(
            &ctx,
            "/b/dev/api/files/delete",
            json!({"path": "site/a.css", "expected_sha256": sha_of("a1")}),
        )
        .await,
    )
    .await;
    assert_eq!(deleted["generation"]["status"], "active", "{deleted}");

    // Room for `a.css`, and then none for `b.css`.
    ctx.fill_storage_after(1, "disk is full");
    let (status, message) = refusal(roll_back(&ctx, &ctx, &target).await).await;
    assert_eq!(status, 500, "{message}");
    assert!(
        message.contains("disk is full") && !message.contains("restoring"),
        "{message}"
    );
    assert_eq!(served_all(&ctx, &SITE).await, ["no a.css", "b2", "v1"]);
    let status = dev_status(&ctx).await;
    assert_eq!(status["activation"], serde_json::Value::Null, "{status}");
}

/// Until it can be put back, nothing new is staged, published or written to
/// the workspace, and whoever asks is told why.
#[tokio::test]
async fn nothing_new_is_published_until_a_failed_publish_is_put_back() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let compile = compile_of(&ctx, &["hello"]).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, 1).await;
    let status = dev_status(&ctx).await;
    let ledger = list_generations(&ctx, None).await;
    let site = served_all(&ctx, &SITE).await;
    let workspace = workspace_site(&ctx).await;

    let compiled = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("the failed publish is put back first");
    assert_eq!(compiled.status(), 500);
    let mut answers = vec![compiled.to_string()];
    for (path, body) in [
        (
            format!("/b/dev/api/generations/{}/rollback", owed.live),
            json!({}),
        ),
        (
            "/b/dev/api/files/write".to_string(),
            json!({"path": "site/new.txt", "content": "new", "expected_sha256": null}),
        ),
        (
            "/b/dev/api/files/write-batch".to_string(),
            json!({"files": [
                {"path": "site/new.txt", "content": "new", "expected_sha256": null},
            ]}),
        ),
        (
            "/b/dev/api/files/delete".to_string(),
            json!({"path": "site/a.css", "expected_sha256": sha_of("a2")}),
        ),
    ] {
        let (status, message) = refusal(dev_post(&ctx, &path, body).await).await;
        assert_eq!(status, 500, "{path}: {message}");
        answers.push(message);
    }
    for answer in answers {
        assert!(
            answer.contains(&owed.failed) && answer.contains("disk is full"),
            "{answer}"
        );
    }

    assert_eq!(dev_status(&ctx).await, status);
    assert_eq!(list_generations(&ctx, None).await, ledger);
    assert_eq!(served_all(&ctx, &SITE).await, site);
    assert_eq!(workspace_site(&ctx).await, workspace);
    assert!(control.rebuilds().is_empty());
    assert_eq!(control.announcements().len(), 2);
}

/// While something is still to be put back, the status names the generation
/// that failed, with the reason the ledger has. What is live is unchanged.
#[tokio::test]
async fn the_status_shows_a_failed_publish_until_it_is_put_back() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, 1).await;

    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], json!(owed.live));
    assert_eq!(
        status["activation"],
        json!({
            "generation_id": owed.failed,
            "phase": "failed",
            "detail": owed.message,
        })
    );
    for said in [
        "publishing the site failed: disk is full",
        "restoring the previous site failed: disk is full",
        "the next publish or start tries again",
    ] {
        assert!(owed.message.contains(said), "{}", owed.message);
    }

    // A start on a disk that is still full serves what is live, and goes on
    // saying so.
    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("what cannot be put back is not a failed start");
    assert_eq!(dev_status(&ctx).await, status);
}

/// An edit that arrives while a rollback is being undone waits for the end of
/// that, and if the undo fails, for another one: it is made to the site that
/// is live, and is kept.
#[tokio::test]
async fn an_edit_that_waits_for_an_undo_that_fails_is_kept() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    publish(&ctx, LIVE, Some(TARGET)).await;
    let commit_fails = commit_fails(&ctx);

    // Where the first of the live files goes back: the commit has failed.
    let undoing = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("a2"));
    let (refused, edited) = tokio::join!(roll_back(&ctx, &commit_fails, &target), async {
        once_parked(&undoing).await;
        ctx.fail_next_storage_put_to("wafer-run/web", "site", "a.css", "disk is full");
        ctx.fail_next_storage_put_to("impresspress/dev", "", "workspace.json", "disk is full");
        let mut edit = Box::pin(write_file(&ctx, "site/new.txt", "new", None));
        still_waits(&mut edit).await;
        undoing.release();
        edit.await
    });
    assert!(!undoing.budget_expired());
    let (status, message) = refusal(refused).await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("restoring the workspace"), "{message}");

    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    let paths = ["a.css", "b.css", "index.html", "new.txt"];
    let contents = ["a2", "b2", "v2", "new"];
    assert_eq!(served_all(&ctx, &paths).await, contents);
    assert_eq!(workspace_site(&ctx).await, as_site(paths, contents));
}

/// An edit that arrives while the failure is being recorded waits for that
/// too: only then does the journal say that the rollback is over, and that its
/// site is still in the workspace. The edit takes it out and is made to the
/// site that is live.
#[tokio::test]
async fn an_edit_that_waits_for_a_failure_to_be_recorded_builds_on_the_live_site() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    publish(&ctx, LIVE, Some(TARGET)).await;
    // The commit fails before it gets this far, so what is held is the record
    // of that failure.
    let (ctx, record) = ctx.hold_next_database_batch(generations::TABLE);
    let commit_fails = commit_fails(&ctx);

    // Room for the site and the workspace, and then for nothing they replaced.
    ctx.fill_storage_after(SITE.len() + 1, "disk is full");
    let (refused, edited) = tokio::join!(roll_back(&ctx, &commit_fails, &target), async {
        once_parked(&record).await;
        assert_eq!(workspace_site(&ctx).await, as_site(SITE, TARGET));
        ctx.free_storage();
        let v2 = sha_of("v2");
        let mut edit = Box::pin(write_file(&ctx, "site/index.html", "v3", Some(&v2)));
        still_waits(&mut edit).await;
        record.release();
        edit.await
    });
    assert!(!record.budget_expired());
    let (status, message) = refusal(refused).await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("restoring the workspace"), "{message}");

    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    let contents = ["a2", "b2", "v3"];
    assert_eq!(served_all(&ctx, &SITE).await, contents);
    assert_eq!(workspace_site(&ctx).await, as_site(SITE, contents));
}

/// A file whose content is no longer stored can never be put back, so nothing
/// waits for it. The next edit puts the others back and goes live, and the
/// generation that failed names the file that stays as it is.
#[tokio::test]
async fn a_failed_publish_is_put_back_without_a_file_whose_content_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let owed = fail_a_rollback_and_its_undo(&ctx, 2).await;
    assert_eq!(served_all(&ctx, &SITE).await, ["a1", "b1", "v2"]);
    blobs::delete(&ctx, &sha_of("a2")).await.expect("delete");
    ctx.free_storage();

    let edited = write_file(&ctx, "site/new.txt", "new", None).await;
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    let paths = ["a.css", "b.css", "index.html", "new.txt"];
    assert_eq!(served_all(&ctx, &paths).await, ["a1", "b2", "v2", "new"]);
    assert_eq!(
        workspace_site(&ctx).await,
        as_site(paths, ["a2", "b2", "v2", "new"])
    );
    let status = dev_status(&ctx).await;
    assert_eq!(status["activation"], serde_json::Value::Null, "{status}");

    let row = generations::get(&ctx, &owed.failed).await.expect("row");
    assert_eq!(row.status, GenerationStatus::Failed);
    let said = row.failure_message.expect("why it failed");
    let left = said
        .strip_prefix(&owed.message)
        .unwrap_or_else(|| panic!("it goes on saying why it failed: {said}"));
    assert!(
        left.contains("site/a.css") && !left.contains("site/b.css"),
        "{said}"
    );
}

/// Nor does a publish that fails leave anything owed over such a file. Its
/// caller is told which one it is.
#[tokio::test]
async fn a_publish_that_fails_is_undone_without_a_file_whose_content_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    let live = publish(&ctx, LIVE, Some(TARGET)).await;
    blobs::delete(&ctx, &sha_of("a2")).await.expect("delete");

    let refused = roll_back(&ctx, &commit_fails(&ctx), &target).await;
    let (status, message) = refusal(refused).await;
    assert_eq!(status, 500, "{message}");
    assert!(
        message.contains("site/a.css") && !message.contains("tries again"),
        "{message}"
    );
    assert_eq!(served_all(&ctx, &SITE).await, ["a1", "b2", "v2"]);
    assert_eq!(workspace_site(&ctx).await, as_site(SITE, LIVE));
    let failed = list_generations(&ctx, Some(1)).await["generations"][0].clone();
    let owed = Owed {
        live: live.clone(),
        failed: failed["id"].as_str().expect("id").to_string(),
        message,
    };
    assert_settled(&ctx, &owed, &live).await;
}

/// A failure the ledger could not record leaves the journal naming the
/// generation in the phase it had reached. No activation runs any more, so
/// the next one closes that generation before it stages its own.
#[tokio::test]
async fn an_activation_whose_failure_was_not_recorded_is_closed_by_the_next() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    let live = publish(&ctx, LIVE, Some(TARGET)).await;
    // Every batch but the one that stages the generation.
    let unwritable = FailingDbOpContext::new(
        ctx.clone(),
        vec![(ServiceOp::DATABASE_BATCH, generations::TABLE)],
    )
    .after_passing(1);
    let refused = roll_back(&ctx, &unwritable, &target).await;
    assert_eq!(refusal(refused).await.0, 500);
    let status = dev_status(&ctx).await;
    assert_eq!(status["activation"]["phase"], "publishing", "{status}");
    let unrecorded = status["activation"]["generation_id"]
        .as_str()
        .expect("id")
        .to_string();

    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("the block activates");
    let row = generations::get(&ctx, &unrecorded).await.expect("row");
    assert_eq!(row.status, GenerationStatus::Failed);
    assert_eq!(
        row.failure_message.as_deref(),
        Some("activation abandoned before it completed")
    );
    assert_eq!(
        status_of_generation(&ctx, &live).await.as_deref(),
        Some("superseded")
    );
    assert_eq!(served_all(&ctx, &SITE).await, LIVE);
}

/// So it does for a publish whose request went away half way: no activation
/// runs any more, and nothing says how far that one got.
#[tokio::test]
async fn a_publish_that_went_away_is_put_back_by_the_next_edit() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let target = publish(&ctx, TARGET, None).await;
    publish(&ctx, LIVE, Some(TARGET)).await;

    let second_file = ctx.hold_next_storage_get("impresspress/dev", "blobs", &sha_of("b1"));
    let mut request = Box::pin(roll_back(&ctx, &ctx, &target));
    drive_until(&mut request, || second_file.was_reached()).await;
    drop(request);
    assert_eq!(served_all(&ctx, &SITE).await, ["a1", "b2", "v2"]);

    let edited = write_file(&ctx, "site/new.txt", "new", None).await;
    assert_eq!(edited["generation"]["status"], "active", "{edited}");
    let paths = ["a.css", "b.css", "index.html", "new.txt"];
    let contents = ["a2", "b2", "v2", "new"];
    assert_eq!(served_all(&ctx, &paths).await, contents);
    assert_eq!(workspace_site(&ctx).await, as_site(paths, contents));
}

/// Before the first generation there is nothing to put back, so what a first
/// publish left behind goes.
#[tokio::test]
async fn a_start_removes_what_a_failed_first_publish_left() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let files: Vec<serde_json::Value> = SITE
        .iter()
        .zip(TARGET)
        .map(|(path, content)| {
            json!({"path": format!("site/{path}"), "content": content, "expected_sha256": null})
        })
        .collect();
    ctx.fail_next_storage_put_to("wafer-run/web", "site", "index.html", "disk is full");
    ctx.fail_next_storage_delete_of("wafer-run/web", "site", "a.css", "disk is gone");
    let (status, message) = refusal(
        dev_post(
            &ctx,
            "/b/dev/api/files/write-batch",
            json!({ "files": files }),
        )
        .await,
    )
    .await;
    assert_eq!(status, 500, "{message}");
    assert!(message.contains("disk is gone"), "{message}");
    assert_eq!(served_all(&ctx, &SITE).await, ["a1", "b1", "no index.html"]);

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert_eq!(
        served_all(&ctx, &SITE).await,
        ["no a.css", "no b.css", "no index.html"]
    );
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"], serde_json::Value::Null);
    assert_eq!(status["activation"], serde_json::Value::Null);
}

/// Nothing in flight: convergence is a read that reports the block set the
/// host should build with.
#[tokio::test]
async fn boot_reports_the_active_block_set_when_nothing_is_owed() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("activate a generation with a block");

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].name, "site/hello");
    // Convergence with nothing owed must not rebuild: the host is about to
    // build its runtime from what this returned.
    assert_eq!(control.rebuilds().len(), 1, "only the activation rebuilt");
}

// ---------------------------------------------------------------------------
// Retention
// ---------------------------------------------------------------------------

/// A generation that was staged and never activated — the row a crash between
/// the insert and the swap leaves behind, and the row boot convergence would
/// re-run. Retention keeps it however old it gets.
async fn stage_only(ctx: &TestContext) -> String {
    let id = repo::new_id();
    let manifest = {
        let mut manifest = GenerationManifest::staged(SiteManifest::default(), Vec::new());
        manifest.identify(id.clone(), None);
        manifest
    };
    generations::insert(
        ctx,
        &NewGeneration {
            id: id.clone(),
            parent_id: None,
            cause: GenerationCause::BlockCompile,
            site_manifest_json: generation::canonical_text(&manifest.site).expect("canonical"),
            block_manifest_json: generation::canonical_text(&manifest.blocks).expect("canonical"),
            manifest_sha256: generation::manifest_sha256(&manifest).expect("hash"),
        },
    )
    .await
    .expect("stage");
    id
}

/// The status of `id`, read back through the API, or `None` once retention
/// has deleted the row — which the endpoint answers as a `404`.
///
/// Two requests: an `OutputStream` is consumed by reading it, so the status
/// code and the body cannot both come off one response.
async fn status_of_generation(ctx: &TestContext, id: &str) -> Option<String> {
    let path = format!("/b/dev/api/generations/{id}");
    if output_http_status(dev_get(ctx, &path).await).await == 404 {
        return None;
    }
    let detail = output_json(dev_get(ctx, &path).await).await;
    Some(
        detail["summary"]["status"]
            .as_str()
            .unwrap_or_else(|| panic!("no status for {id}: {detail}"))
            .to_string(),
    )
}

/// `GET /b/dev/api/generations?limit=n`, with the query where the HTTP
/// boundary puts it.
async fn list_generations(ctx: &TestContext, limit: Option<u32>) -> serde_json::Value {
    let mut msg = admin_msg("retrieve", "/b/dev/api/generations");
    if let Some(limit) = limit {
        msg.set_meta("req.query.limit", limit.to_string());
    }
    output_json(ctx.dispatch_resolved(msg).await).await
}

/// Write `site/index.html` `count` times from version `from`, chaining the
/// hashes, and return the last one.
async fn write_repeatedly(
    ctx: &TestContext,
    count: usize,
    from: usize,
    mut sha: Option<String>,
) -> Option<String> {
    for i in from..(from + count) {
        let w = write_file(ctx, "site/index.html", &format!("v{i}"), sha.as_deref()).await;
        sha = Some(w["sha256"].as_str().expect("sha256").to_string());
    }
    sha
}

/// Retention deletes the rows that fall out of the window — it does not
/// relabel them. Rewritten from the labelling version this replaces: nothing
/// rewrites a row's status because it got old, so the observable effect is a
/// row that is *gone*, and the one thing that must never go is the generation
/// that is serving.
#[tokio::test]
async fn only_the_last_twenty_generations_are_retained() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    // Ten writes, ten generations: everything is still inside the window.
    let sha = write_repeatedly(&ctx, 10, 0, None).await;
    let inside = list_generations(&ctx, Some(100)).await;
    let oldest = inside["generations"][9]["id"]
        .as_str()
        .expect("the tenth-newest id")
        .to_string();
    assert_eq!(
        status_of_generation(&ctx, &oldest).await.as_deref(),
        Some("superseded"),
        "a replaced generation is superseded by the activation that replaced it",
    );

    // 24 writes: the four oldest fall out of the window and are deleted —
    // after the replies, once the after-response work has run.
    write_repeatedly(&ctx, 14, 10, sha).await;
    ctx.drain_deferred().await;
    assert_eq!(
        status_of_generation(&ctx, &oldest).await,
        None,
        "a generation past the window is deleted, not relabelled",
    );

    let l = list_generations(&ctx, Some(100)).await;
    let statuses: Vec<&str> = l["generations"]
        .as_array()
        .expect("generations")
        .iter()
        .map(|g| g["status"].as_str().expect("status"))
        .collect();
    assert_eq!(
        statuses.len(),
        20,
        "24 published, 20 kept — the ledger is bounded: {statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|s| **s == "active").count(),
        1,
        "exactly one generation is serving: {statuses:?}"
    );
    // The default page size is the retention window, so the default listing
    // is exactly the set that can still be rolled back to.
    assert_eq!(
        list_generations(&ctx, None).await["generations"]
            .as_array()
            .expect("generations")
            .len(),
        20
    );
}

/// A site write answers once its generation is live and durable; retention
/// and collection run after the reply (design §2.3). So right after the
/// 21st write's response the generation that has just fallen out of the
/// window is still in the ledger, and it goes when the work the request left
/// behind runs.
///
/// Fails if `maintain` runs inline on the request path: the prune would have
/// deleted the row before the response came back.
#[tokio::test]
async fn a_site_write_replies_before_the_collector_runs() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    // Twenty writes, each drained, so the window is exactly full and nothing
    // is waiting to run.
    let mut sha = None;
    for i in 0..20 {
        sha = write_repeatedly(&ctx, 1, i, sha).await;
        ctx.drain_deferred().await;
    }
    let listed = list_generations(&ctx, Some(100)).await;
    let generations = listed["generations"].as_array().expect("generations");
    assert_eq!(
        generations.len(),
        20,
        "the window is full, nothing pruned yet"
    );
    let oldest = generations[19]["id"]
        .as_str()
        .expect("the oldest id")
        .to_string();

    // The 21st write pushes `oldest` out of the window.
    write_repeatedly(&ctx, 1, 20, sha).await;
    assert_eq!(
        status_of_generation(&ctx, &oldest).await.as_deref(),
        Some("superseded"),
        "the reply came before retention ran, so the prunable row is still there",
    );

    ctx.drain_deferred().await;
    assert_eq!(
        status_of_generation(&ctx, &oldest).await,
        None,
        "the after-response work pruned it",
    );
}

/// A generation that never activated is a recovery target, not an old row: the
/// journal may name it and boot convergence re-runs it (design §7.3), so
/// retention keeps it however far down the ledger it falls.
#[tokio::test]
async fn a_staged_generation_survives_past_the_retention_window() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let staged = stage_only(&ctx).await;

    // 24 activations on top of it, so it is well outside the newest twenty,
    // and the retention they left for after their replies.
    write_repeatedly(&ctx, 24, 0, None).await;
    ctx.drain_deferred().await;

    assert_eq!(
        status_of_generation(&ctx, &staged).await.as_deref(),
        Some("staged"),
        "an in-flight generation is not retention's to delete",
    );
    // It is kept *in addition to* the window, not instead of one of its rows.
    assert_eq!(
        list_generations(&ctx, Some(100)).await["generations"]
            .as_array()
            .expect("generations")
            .len(),
        21,
    );
}

/// The oldest generation the window keeps has a parent that retention has
/// deleted. Its detail view still answers — a diff against nothing, exactly as
/// the first generation's is — rather than 404-ing over a row that is
/// perfectly readable.
#[tokio::test]
async fn the_oldest_retained_generation_reads_back_without_its_parent() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    write_repeatedly(&ctx, 24, 0, None).await;
    ctx.drain_deferred().await;

    let listed = list_generations(&ctx, Some(100)).await;
    let oldest = &listed["generations"][19];
    let id = oldest["id"].as_str().expect("id");
    assert!(
        oldest["parent_id"].is_string(),
        "the fixture needs a generation whose parent is gone: {oldest}"
    );

    let detail = output_json(dev_get(&ctx, &format!("/b/dev/api/generations/{id}")).await).await;
    assert_eq!(detail["summary"]["id"], json!(id));
    assert_eq!(
        detail["diff_from_parent"]["added_paths"],
        json!(["index.html"]),
        "with no parent to diff against, the generation adds everything it holds: {detail}",
    );
}

// ---------------------------------------------------------------------------
// Coalescing
// ---------------------------------------------------------------------------

/// Requests that arrive while an activation is running collapse into one, and
/// every waiter resolves with the generation that carries its change.
///
/// Two writes to *different* paths, because the point is that both survive:
/// the queue keeps one pending slot, so a coalesced site publish has to be
/// composed from the persisted workspace rather than from whatever either
/// caller happened to be holding.
#[tokio::test]
async fn site_writes_that_arrive_during_an_activation_coalesce_and_both_publish() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let shared = ctx.dev_shared();
    let compile = compile_of(&ctx, &["hello"]).await;

    // The driver parks inside `rebuild` — the one place an activation can be
    // held open — so the two writes are admitted while it is in flight. The
    // gate opens only once BOTH writes are folded into the pending slot:
    // `join!` polls in order, but a write path that yields on any of its
    // awaits hands control back before it has enqueued, and a gate released
    // on the first poll round then lets the driver finish ahead of the writes
    // — which is exactly the interleaving this test is not about.
    let release = control.gate_next_rebuild();
    let (driver, first, second, ()) = tokio::join!(
        activation::request(
            &ctx,
            &shared,
            GenerationCause::BlockCompile,
            compile,
            activation::Maintenance::Inline
        ),
        write_file(&ctx, "site/a.css", "a{}", None),
        write_file(&ctx, "site/b.css", "b{}", None),
        async {
            while shared.activation.pending_waiters() < 2 {
                tokio::task::yield_now().await;
            }
            let _ = release.send(());
        },
    );
    let driver = driver.expect("the driver activates its own intent");

    // Both writes resolved with the same generation — the one composed from
    // the workspace after both had saved — and it is not the driver's.
    assert_eq!(first["generation"]["id"], second["generation"]["id"]);
    assert_ne!(first["generation"]["id"], json!(driver.generation.id));
    assert_eq!(first["generation"]["site_files"], 2);
    assert_eq!(
        served(&ctx, "a.css").await.as_deref(),
        Some(&b"a{}"[..]),
        "the displaced writer's file must still be published"
    );
    assert_eq!(served(&ctx, "b.css").await.as_deref(), Some(&b"b{}"[..]));

    // Two publishes for three requests, and one rebuild: the site writes
    // changed no block set.
    let l = list_generations(&ctx, Some(100)).await;
    assert_eq!(l["generations"].as_array().expect("generations").len(), 2);
    assert_eq!(control.rebuilds().len(), 1);
}

/// The regression the intent design exists for: a site write admitted while a
/// block activation is in flight must not be composed against the *previous*
/// block set. Composed at request time it would carry the pre-compile blocks
/// and, at dequeue, rebuild the runtime back to them — tearing out the block
/// that had just been published.
#[tokio::test]
async fn a_site_write_during_a_block_activation_keeps_the_block_set() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let shared = ctx.dev_shared();
    write_file(&ctx, "site/index.html", "v1", None).await;

    // One block is already live, so the in-flight activation is a change from
    // a non-empty set to a different non-empty set — a site write composed
    // from either would be wrong in a visible way.
    activation::request(
        &ctx,
        &shared,
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("activate the first block");
    assert_eq!(active_block_names(&ctx).await, vec!["site/hello"]);

    let second = compile_of(&ctx, &["hello", "goodbye"]).await;
    let v1 = sha_of("v1");
    let release = control.gate_next_rebuild();
    let (compile, write, ()) = tokio::join!(
        activation::request(
            &ctx,
            &shared,
            GenerationCause::BlockCompile,
            second,
            activation::Maintenance::Inline
        ),
        write_file(&ctx, "site/index.html", "v2", Some(&v1)),
        async {
            let _ = release.send(());
        },
    );
    compile.expect("the second compile activates");

    // The generation the write published still carries both blocks...
    assert_eq!(write["generation"]["blocks"], 2);
    assert_eq!(
        active_block_names(&ctx).await,
        vec!["site/goodbye", "site/hello"]
    );
    // ...and the write itself rebuilt nothing: two compiles, two rebuilds.
    assert_eq!(control.rebuilds().len(), 2);
    assert_eq!(control.rebuilds()[1].len(), 2);
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
}

/// Liveness: a driver that is cancelled mid-activation must release the queue
/// and fail the requests folded into it, not wedge every later request on a
/// oneshot nobody will send.
#[tokio::test]
async fn a_cancelled_driver_releases_the_queue_and_fails_its_waiters() {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context as TaskContext, Poll, Waker},
    };

    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let shared = ctx.dev_shared();
    let compile = compile_of(&ctx, &["hello"]).await;

    // The gate's sender is held for the whole test, so the driver can never
    // finish: cancelling it is the only way it ends.
    let _never_released = control.gate_next_rebuild();
    let mut cx = TaskContext::from_waker(Waker::noop());

    let mut driver = Box::pin(activation::request(
        &ctx,
        &shared,
        GenerationCause::BlockCompile,
        compile,
        activation::Maintenance::Inline,
    ));
    assert!(
        driver.as_mut().poll(&mut cx).is_pending(),
        "the driver must park inside rebuild"
    );

    let mut waiter = Box::pin(activation::request(
        &ctx,
        &shared,
        GenerationCause::SiteWrite,
        ActivationIntent::SiteOnly,
        activation::Maintenance::Inline,
    ));
    assert!(
        waiter.as_mut().poll(&mut cx).is_pending(),
        "the second request must queue behind the driver"
    );

    // Cancel the driver.
    drop(driver);

    match Pin::new(&mut waiter).poll(&mut cx) {
        Poll::Ready(Err(ActivationError::Runtime(message))) => {
            assert!(message.contains("abandoned"), "{message}");
        }
        other => panic!("the orphaned waiter must be failed: {other:?}"),
    }

    // And the queue is usable again.
    let after = write_file(&ctx, "site/index.html", "v1", None).await;
    assert_eq!(after["generation"]["status"], "active");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
}

// ---------------------------------------------------------------------------
// The generations API
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_ledger_publishes_each_generation_with_its_manifest_and_diff() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    let g2 = write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;

    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();
    let id2 = g2["generation"]["id"].as_str().expect("id").to_string();

    let l = list_generations(&ctx, Some(10)).await;
    let ids: Vec<&str> = l["generations"]
        .as_array()
        .expect("generations")
        .iter()
        .map(|g| g["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, vec![id2.as_str(), id1.as_str()], "newest first");
    assert_eq!(l["generations"][0]["status"], "active");
    assert_eq!(l["generations"][1]["status"], "superseded");
    assert_eq!(
        list_generations(&ctx, Some(1)).await["generations"]
            .as_array()
            .expect("generations")
            .len(),
        1
    );

    let first = output_json(dev_get(&ctx, &format!("/b/dev/api/generations/{id1}")).await).await;
    assert_eq!(first["summary"]["id"], json!(id1));
    assert_eq!(first["manifest"]["schema_version"], 1);
    assert_eq!(first["manifest"]["generation_id"], json!(id1));
    assert_eq!(first["manifest"]["site"]["files"][0]["path"], "index.html");
    assert_eq!(first["manifest"]["blocks"], json!([]));
    // No parent: the first generation adds everything it holds.
    assert_eq!(
        first["diff_from_parent"]["added_paths"],
        json!(["index.html"])
    );

    let second = output_json(dev_get(&ctx, &format!("/b/dev/api/generations/{id2}")).await).await;
    assert_eq!(second["summary"]["parent_id"], json!(id1));
    assert_eq!(
        second["diff_from_parent"]["changed_paths"],
        json!(["index.html"])
    );
    assert_eq!(second["diff_from_parent"]["added_paths"], json!([]));

    // The stored hash covers the manifest the API publishes.
    let manifest: GenerationManifest =
        serde_json::from_value(second["manifest"].clone()).expect("manifest round-trips");
    assert_eq!(
        generation::manifest_sha256(&manifest).expect("hash"),
        generations::get(&ctx, &id2)
            .await
            .expect("row")
            .manifest_sha256
    );

    assert_eq!(
        output_http_status(dev_get(&ctx, "/b/dev/api/generations/nope").await).await,
        404
    );
    assert_eq!(
        output_http_status(dev_post(&ctx, "/b/dev/api/generations/nope/rollback", json!({})).await)
            .await,
        404
    );
}

#[tokio::test]
async fn the_generations_api_is_admin_only() {
    let ctx = dev_with_accounts(FakeControl::new()).await;
    let member = signed_in_as(&ctx, InitialRole::User).await;
    // No identity is told to sign in; a member is refused the admin tier.
    for (msg, status) in [
        (anon_msg("retrieve", "/b/dev/api/generations"), 401),
        (
            member.bearer(anon_msg("retrieve", "/b/dev/api/generations")),
            403,
        ),
        (anon_msg("retrieve", "/b/dev/api/generations/g1"), 401),
        (
            member.bearer(anon_msg("retrieve", "/b/dev/api/generations/g1")),
            403,
        ),
        (
            anon_msg("create", "/b/dev/api/generations/g1/rollback"),
            401,
        ),
        (
            member.bearer(anon_msg("create", "/b/dev/api/generations/g1/rollback")),
            403,
        ),
    ] {
        let path = msg.path().to_string();
        assert_eq!(
            output_http_status(ctx.request(msg).await).await,
            status,
            "{path}"
        );
    }
}

#[tokio::test]
async fn every_generations_response_is_never_cached() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let sha1 = g1["sha256"].as_str().expect("sha256").to_string();
    write_file(&ctx, "site/index.html", "v2", Some(&sha1)).await;
    blobs::delete(&ctx, &sha1).await.expect("collect the blob");
    let id1 = g1["generation"]["id"].as_str().expect("id").to_string();

    // One request per assertion: reading an `OutputStream` consumes it.
    for (label, out) in [
        (
            "a 200 listing",
            dev_get(&ctx, "/b/dev/api/generations").await,
        ),
        (
            "a 200 detail",
            dev_get(&ctx, &format!("/b/dev/api/generations/{id1}")).await,
        ),
        ("a 404", dev_get(&ctx, "/b/dev/api/generations/nope").await),
        (
            "a 422 refusal",
            dev_post(
                &ctx,
                &format!("/b/dev/api/generations/{id1}/rollback"),
                json!({}),
            )
            .await,
        ),
    ] {
        assert_eq!(
            output_http_header(out, "Cache-Control").await.as_deref(),
            Some("no-store"),
            "{label}"
        );
    }
}

/// The dev block's own handler for `msg`, run by a block the deployment
/// grants nothing.
///
/// The dev block itself always reaches its ledger — the table is in its own
/// namespace — so a refused read cannot be staged by routing to it: the
/// runtime would run the handler as `impresspress/dev`. A block with no
/// grant running the same handler is what makes `wrap::check_access` refuse.
async fn as_ungranted_block(
    ctx: &TestContext,
    msg: wafer_run::Message,
    body: serde_json::Value,
) -> wafer_run::OutputStream {
    handled_over(ctx, &ctx.clone().running_as("test/ungranted"), msg, body).await
}

/// The three ledger reads the two tests below refuse.
async fn denied_ledger_reads(ctx: &TestContext) -> Vec<(&'static str, wafer_run::OutputStream)> {
    vec![
        (
            "the listing",
            as_ungranted_block(
                ctx,
                admin_msg("retrieve", "/b/dev/api/generations"),
                json!({}),
            )
            .await,
        ),
        (
            "one generation",
            as_ungranted_block(
                ctx,
                admin_msg("retrieve", "/b/dev/api/generations/g1"),
                json!({}),
            )
            .await,
        ),
        (
            "a rollback",
            as_ungranted_block(
                ctx,
                admin_msg("create", "/b/dev/api/generations/g1/rollback"),
                json!({}),
            )
            .await,
        ),
    ]
}

/// A WRAP refusal reading the ledger is a **403**, not the 500 the
/// hand-written `NotFound`/`err_internal` pair produced.
///
/// The ledger is `impresspress__dev__generations`, so a caller reaching it
/// without a grant is refused by `wrap::check_access`. Both handlers
/// answered `no_store_error(NotFound, …)` for a missing generation and
/// `err_internal` for everything else, so a refused read looked like an
/// outage.
#[tokio::test]
async fn a_denied_generations_read_is_403_not_500() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    for (label, out) in denied_ledger_reads(&ctx).await {
        assert_eq!(output_http_status(out).await, 403, "{label}");
    }
}

/// …and the refusal still carries the block-wide `Cache-Control: no-store`,
/// which is why the conversion needed a no-store form of `crud::db_error`
/// rather than the plain one. Design §12 admits exactly one exception, the
/// sanitized 500 from `err_internal`; a 403 is not it.
#[tokio::test]
async fn a_denied_generations_read_is_still_never_cached() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    for (label, out) in denied_ledger_reads(&ctx).await {
        assert_eq!(
            output_http_header(out, "Cache-Control").await.as_deref(),
            Some("no-store"),
            "{label}"
        );
    }
}

/// The one failure that has to be unwound rather than merely refused: the
/// runtime has already been swapped when the publish fails (design §7.3).
#[tokio::test]
async fn a_publish_that_fails_after_the_swap_restores_the_previous_runtime_and_site() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let active = g1["generation"]["id"].as_str().expect("id").to_string();

    // The intent names its own site, different from what is published: a
    // publish only writes what changed, so an activation whose site matched
    // the live one would reach the commit without ever calling `put`.
    let site = site_of(&ctx, "v2").await;
    let intent = ActivationIntent::BlockSet {
        site: Some(site),
        blocks: vec![block_spec(&ctx, "hello").await],
    };
    ctx.fail_next_storage_put("disk is on fire");
    let err = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a publish that fails must fail the activation");
    assert!(
        matches!(&err, ActivationError::Storage(m) if m.contains("disk is on fire")),
        "{err:?}"
    );
    assert_eq!(err.status(), 500);

    // The runtime was rebuilt with the new block set exactly once, and the
    // swap was then UNDONE — the retained runtime put back, not a second
    // runtime built from the previous block set (design §7.3 step 4).
    let rebuilds = control.rebuilds();
    assert_eq!(rebuilds.len(), 1, "the swap must not be redone");
    assert_eq!(rebuilds[0].len(), 1);
    assert_eq!(control.restores(), 1, "the swap must be unwound");
    assert_eq!(
        control.live_blocks(),
        None,
        "the runtime that was live before the rebuild is live again"
    );

    // The previous generation is still live, still serving its own content.
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], json!(active));
    assert_eq!(status["activation"], serde_json::Value::Null);
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    let l = list_generations(&ctx, Some(10)).await;
    assert_eq!(l["generations"][0]["status"], "failed");
}

/// The same unwind with a block already live, which is what separates the two
/// possible implementations: a `rebuild(previous_blocks)` would show up as a
/// second forward rebuild and would produce a *different* runtime carrying the
/// same set, while restoring the retained handle shows up as a restore and
/// carries the runtime that was actually serving (design §7.3 step 4).
#[tokio::test]
async fn a_failed_publish_restores_the_retained_runtime_instead_of_rebuilding_it() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let first = compile_of(&ctx, &["hello"]).await;
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        first,
        activation::Maintenance::Inline,
    )
    .await
    .expect("the first activation goes live");
    assert_eq!(control.rebuilds().len(), 1);

    // A second activation that adds a block and then fails while publishing.
    let site = site_of(&ctx, "v2").await;
    let intent = ActivationIntent::BlockSet {
        site: Some(site),
        blocks: vec![
            block_spec(&ctx, "hello").await,
            block_spec(&ctx, "second").await,
        ],
    };
    ctx.fail_next_storage_put("disk is on fire");
    activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a publish that fails must fail the activation");

    assert_eq!(
        control.rebuilds().len(),
        2,
        "the unwind must not be a third rebuild"
    );
    assert_eq!(control.restores(), 1, "the retained runtime went back");
    let live: Vec<String> = control
        .live_blocks()
        .expect("a block set is live")
        .iter()
        .map(|spec| spec.name.clone())
        .collect();
    assert_eq!(live, vec!["site/hello".to_string()]);
    assert_eq!(
        active_block_names(&ctx).await,
        vec!["site/hello".to_string()]
    );
}

/// A restore that itself fails is still reported — the sandbox says both what
/// went wrong and that it could not undo it, rather than claiming a clean
/// rollback it did not perform.
#[tokio::test]
async fn a_restore_that_fails_is_reported_alongside_the_publish_failure() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    let site = site_of(&ctx, "v2").await;
    let intent = ActivationIntent::BlockSet {
        site: Some(site),
        blocks: vec![block_spec(&ctx, "hello").await],
    };
    ctx.fail_next_storage_put("disk is on fire");
    control.fail_next_restore("the runtime slot is empty");
    let err = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        intent,
        activation::Maintenance::Inline,
    )
    .await
    .expect_err("a publish that fails must fail the activation");

    let message = err.to_string();
    assert!(message.contains("disk is on fire"), "{message}");
    assert!(
        message.contains("restoring the previous runtime also failed")
            && message.contains("the runtime slot is empty"),
        "{message}"
    );
    assert_eq!(control.restores(), 0, "nothing was restored");
}

/// A journal whose `desired` already names the live generation must converge
/// to a no-op, not supersede the very generation it activates.
#[tokio::test]
async fn converging_on_the_generation_that_is_already_live_leaves_it_live() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let active = g1["generation"]["id"].as_str().expect("id").to_string();

    let state = runtime_state::read(&ctx).await.expect("read journal");
    runtime_state::write(
        &ctx,
        &RuntimeState {
            desired_generation_id: Some(active.clone()),
            activation_phase: ActivationPhase::Publishing,
            ..state
        },
    )
    .await
    .expect("journal");

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");

    let after = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(after.active_generation_id.as_deref(), Some(active.as_str()));
    assert_eq!(after.desired_generation_id, None);
    assert_eq!(
        status_of_generation(&ctx, &active).await.as_deref(),
        Some("active")
    );
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );
}

// ---------------------------------------------------------------------------
// A journal that points nowhere useful
// ---------------------------------------------------------------------------

/// Point the journal at `desired`, mid-publish, leaving `active` alone.
async fn journal_desired(ctx: &TestContext, desired: &str) {
    let state = runtime_state::read(ctx).await.expect("read journal");
    runtime_state::write(
        ctx,
        &RuntimeState {
            desired_generation_id: Some(desired.to_string()),
            activation_phase: ActivationPhase::Publishing,
            ..state
        },
    )
    .await
    .expect("journal");
}

/// Stage a generation whose manifest does not parse, as one written by a build
/// this one cannot read, and point the journal at it. Returns its id.
async fn journal_an_unreadable_generation(ctx: &TestContext, parent: &str) -> String {
    let id = repo::new_id();
    generations::insert(
        ctx,
        &NewGeneration {
            id: id.clone(),
            parent_id: Some(parent.to_string()),
            cause: GenerationCause::BlockCompile,
            site_manifest_json: r#"{"files":[]}"#.to_string(),
            block_manifest_json: "not-json-at-all".to_string(),
            manifest_sha256: "cc".to_string(),
        },
    )
    .await
    .expect("stage a corrupt generation");
    journal_desired(ctx, &id).await;
    id
}

/// The journal is persistent, so a `desired` that cannot be loaded would fail
/// every boot identically and the instance would never serve again. Boot has
/// to get past it.
#[tokio::test]
async fn boot_clears_a_journal_that_names_a_generation_that_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let active = g1["generation"]["id"].as_str().expect("id").to_string();

    journal_desired(&ctx, "a-generation-that-never-existed").await;

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("a dangling journal must not fail the boot");
    assert!(blocks.is_empty());

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(state.active_generation_id.as_deref(), Some(active.as_str()));
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    // And it stays cleared: a second boot is an ordinary one.
    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("the second boot has nothing owed");
    assert_eq!(
        status_of_generation(&ctx, &active).await.as_deref(),
        Some("active")
    );
}

/// The same, for a row that exists but cannot be read: its manifest columns do
/// not parse. Here there *is* a row, so the refusal is recorded on it.
#[tokio::test]
async fn boot_clears_a_journal_that_names_an_unreadable_generation() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let g1 = write_file(&ctx, "site/index.html", "v1", None).await;
    let active = g1["generation"]["id"].as_str().expect("id").to_string();

    let corrupt = journal_an_unreadable_generation(&ctx, &active).await;

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("an unreadable generation must not fail the boot");

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(state.active_generation_id.as_deref(), Some(active.as_str()));
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v1"[..])
    );

    // The row that could not be read says so, rather than sitting `staged`
    // forever with nothing explaining why it never activated — in words for
    // the caller, not the parser's.
    let row = generations::get(&ctx, &corrupt).await.expect("row");
    assert_eq!(row.status, GenerationStatus::Failed);
    assert_eq!(row.failure_message.as_deref(), Some(UNREADABLE_AT_BOOT));

    // One unreadable generation does not take the ledger down with it: the
    // listing still answers, with that generation's counts unknown and its
    // reason published, and every other generation as it was.
    let listed = output_json(dev_get(&ctx, "/b/dev/api/generations").await).await;
    let generations = listed["generations"].as_array().expect("generations");
    let unreadable = generations
        .iter()
        .find(|g| g["id"] == corrupt.as_str())
        .unwrap_or_else(|| panic!("the unreadable generation is listed: {listed}"));
    assert_eq!(unreadable["status"], "failed", "{listed}");
    assert_eq!(
        unreadable["failure_message"], UNREADABLE_AT_BOOT,
        "{listed}"
    );
    assert_eq!(
        unreadable["site_files"],
        serde_json::Value::Null,
        "{listed}"
    );
    assert_eq!(unreadable["blocks"], serde_json::Value::Null, "{listed}");
    let live = generations
        .iter()
        .find(|g| g["id"] == active.as_str())
        .unwrap_or_else(|| panic!("the active generation is listed: {listed}"));
    assert_eq!(live["status"], "active", "{listed}");
    assert_eq!(live["site_files"], 1, "{listed}");

    // Its detail cannot show a manifest it cannot read, so it is refused —
    // with the reason, not as an internal error.
    for path in [
        format!("/b/dev/api/generations/{corrupt}"),
        format!("/b/dev/api/generations/{corrupt}/rollback"),
    ] {
        let out = if path.ends_with("/rollback") {
            dev_post(&ctx, &path, json!({})).await
        } else {
            dev_get(&ctx, &path).await
        };
        match out.collect_buffered().await {
            Err(TerminalNotResponse::Error(e)) => {
                assert_eq!(
                    e.code,
                    wafer_run::ErrorCode::FailedPrecondition,
                    "{path}: {e:?}"
                );
                assert!(
                    e.message.contains(UNREADABLE_AT_BOOT),
                    "{path}: {}",
                    e.message
                );
            }
            other => panic!("{path} is refused: {other:?}"),
        }
        let out = if path.ends_with("/rollback") {
            dev_post(&ctx, &path, json!({})).await
        } else {
            dev_get(&ctx, &path).await
        };
        assert_eq!(output_http_status(out).await, 409, "{path}");
    }
}

/// Saying so on the row is a courtesy to whoever reads the ledger later. A
/// row that cannot be marked does not keep the instance from serving what is
/// live.
#[tokio::test]
async fn a_boot_with_a_broken_journal_entry_still_serves() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let live = activation::request(
        &ctx,
        &ctx.dev_shared(),
        GenerationCause::BlockCompile,
        compile_of(&ctx, &["hello"]).await,
        activation::Maintenance::Inline,
    )
    .await
    .expect("activate a generation with a block");

    journal_an_unreadable_generation(&ctx, &live.generation.id).await;

    let unmarkable = FailingDbOpContext::new(
        ctx.clone(),
        vec![
            (ServiceOp::DATABASE_UPDATE, generations::TABLE),
            (ServiceOp::DATABASE_BATCH, generations::TABLE),
        ],
    );
    let blocks = activation::converge_on_boot(&unmarkable, &ctx.dev_shared())
        .await
        .expect("a row that cannot be marked must not fail the boot");
    let names: Vec<&str> = blocks.iter().map(|spec| spec.name.as_str()).collect();
    assert_eq!(names, ["site/hello"]);

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(
        state.active_generation_id.as_deref(),
        Some(live.generation.id.as_str())
    );
}

/// Nothing says what such a generation was publishing, so every file of the
/// live site is put back. One whose content is gone cannot be: the row names
/// it, and the journal is cleared all the same.
#[tokio::test]
async fn boot_clears_a_broken_journal_entry_although_a_live_file_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let live = publish(&ctx, LIVE, None).await;
    let corrupt = journal_an_unreadable_generation(&ctx, &live).await;
    for path in SITE {
        ctx.storage_put("wafer-run/web", "site", path, b"half way", "text/plain")
            .await
            .expect("what the process that ended had published");
    }
    blobs::delete(&ctx, &sha_of("a2")).await.expect("delete");

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("converge");

    assert_eq!(served_all(&ctx, &SITE).await, ["half way", "b2", "v2"]);
    let status = dev_status(&ctx).await;
    assert_eq!(status["active_generation"]["id"], json!(live), "{status}");
    assert_eq!(status["activation"], serde_json::Value::Null, "{status}");
    let row = generations::get(&ctx, &corrupt).await.expect("row");
    let said = row.failure_message.expect("why it was abandoned");
    let left = said
        .strip_prefix(UNREADABLE_AT_BOOT)
        .unwrap_or_else(|| panic!("it says why it was abandoned: {said}"));
    assert!(
        left.contains("site/a.css") && !left.contains("site/b.css"),
        "{said}"
    );
}

/// What a generation the journal named but boot could not read is closed
/// with — a fixed caller-facing sentence; the parser's detail is logged.
const UNREADABLE_AT_BOOT: &str = "abandoned at boot: its stored manifest could not be read back";

/// The symmetric hole. `desired` is not the only pointer the persistent
/// journal holds: an `active` that cannot be loaded would make *every* boot
/// return `Err` from here on, and the `/b/dev` page that could fix it is
/// served by the runtime that boot never builds.
#[tokio::test]
async fn boot_clears_an_active_pointer_to_a_generation_that_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    write_file(&ctx, "site/index.html", "v1", None).await;

    let state = runtime_state::read(&ctx).await.expect("read journal");
    runtime_state::write(
        &ctx,
        &RuntimeState {
            active_generation_id: Some("a-generation-that-never-existed".to_string()),
            ..state
        },
    )
    .await
    .expect("journal");

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("an unloadable active generation must not fail the boot");
    assert!(blocks.is_empty(), "nothing dynamic is served");

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.active_generation_id, None);
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);

    // The instance is usable again: the next write publishes on top of the
    // cleared journal instead of failing on the pointer.
    let next = write_file(&ctx, "site/index.html", "v2", Some(&sha_of("v1"))).await;
    assert_eq!(next["generation"]["status"], "active");
    assert_eq!(
        served(&ctx, "index.html").await.as_deref(),
        Some(&b"v2"[..])
    );
}

/// The same, for an `active` row that exists but whose manifest columns do not
/// parse. Here there is a row, so the refusal is recorded on it.
#[tokio::test]
async fn boot_clears_an_active_pointer_to_an_unreadable_generation() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;

    let corrupt = repo::new_id();
    generations::insert(
        &ctx,
        &NewGeneration {
            id: corrupt.clone(),
            parent_id: None,
            cause: GenerationCause::Seed,
            // Written by a build this one cannot read.
            site_manifest_json: "not-json-at-all".to_string(),
            block_manifest_json: "[]".to_string(),
            manifest_sha256: "cc".to_string(),
        },
    )
    .await
    .expect("stage a corrupt generation");
    let state = runtime_state::read(&ctx).await.expect("read journal");
    runtime_state::write(
        &ctx,
        &RuntimeState {
            active_generation_id: Some(corrupt.clone()),
            ..state
        },
    )
    .await
    .expect("journal");

    activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("an unreadable active generation must not fail the boot");

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(state.active_generation_id, None);

    let row = generations::get(&ctx, &corrupt).await.expect("row");
    assert_eq!(row.status, GenerationStatus::Failed);
    assert_eq!(row.failure_message.as_deref(), Some(UNREADABLE_AT_BOOT));
}

/// Clearing an unreadable `active` must not throw away a `desired` that loads
/// perfectly well. The interrupted activation is the best answer available to
/// "what should this instance serve?", and converging on it is what leaves the
/// ledger and the published folder describing the same thing again.
#[tokio::test]
async fn an_unreadable_active_pointer_still_converges_on_a_loadable_desired() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;

    // A real, loadable generation, staged but never activated.
    let desired = repo::new_id();
    let site = serde_json::json!({"files": []}).to_string();
    generations::insert(
        &ctx,
        &NewGeneration {
            id: desired.clone(),
            parent_id: None,
            cause: GenerationCause::Seed,
            site_manifest_json: site,
            block_manifest_json: "[]".to_string(),
            manifest_sha256: "dd".to_string(),
        },
    )
    .await
    .expect("stage the desired generation");

    // ...behind an `active` pointer nothing can load.
    let state = runtime_state::read(&ctx).await.expect("read journal");
    runtime_state::write(
        &ctx,
        &RuntimeState {
            active_generation_id: Some("a-generation-that-never-existed".to_string()),
            desired_generation_id: Some(desired.clone()),
            activation_phase: ActivationPhase::Publishing,
            ..state
        },
    )
    .await
    .expect("journal");

    let blocks = activation::converge_on_boot(&ctx, &ctx.dev_shared())
        .await
        .expect("boot must not fail");
    assert!(blocks.is_empty());

    let state = runtime_state::read(&ctx).await.expect("read journal");
    assert_eq!(
        state.active_generation_id.as_deref(),
        Some(desired.as_str()),
        "the loadable desired generation is what the instance ends up serving"
    );
    assert_eq!(state.desired_generation_id, None);
    assert_eq!(state.activation_phase, ActivationPhase::Idle);
    assert_eq!(
        status_of_generation(&ctx, &desired).await.as_deref(),
        Some("active")
    );
}
