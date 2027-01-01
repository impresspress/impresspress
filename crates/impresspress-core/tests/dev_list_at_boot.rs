//! A start that finds the list of the site's files unreadable.
//!
//! `workspace.json` names every file a person has in their sandbox, and no
//! request that needs a file can be answered without it. The tests here put
//! something else in its place by hand and start: the list is written again
//! from the site that is live, or the start says that there is nothing to
//! write it from. Damage to the files alone is in `dev_checked_content.rs`.
//!
//! What a browser shows when a start stops is in
//! `impresspress-bundle/tests/sw`, and that it stops, for real, in
//! `impresspress-web`'s own tests. A site that was exported, which has no
//! workspace, is in `site_runtime.rs`.
//!
//! Gated on `block-dev` for the same reason `dev_files.rs` is: these tests
//! drive the workspace half of the block, which no build without that
//! feature compiles.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::dev::{
        activation::{self, ActivationIntent},
        artifacts, blobs,
        control::{DynamicBlockSpec, DynamicRoute, RouteAccessKind},
        gc,
        generation::{self, GenerationManifest},
        lost_list::{self, Found, Relisted},
        repo::{
            self,
            generations::{self, GenerationCause, NewGeneration},
            runtime_state::{self, ActivationPhase, RuntimeState},
        },
        seed::{self, SandboxSeed, SeedFetch, SeedManifest},
        test_support::{dev_post, dev_status, seed_file, FakeControl, MapFetch},
        workspace, Offer,
    },
    test_support::{output_http_json, output_http_status, FailingServiceOpContext, TestContext},
};
use serde_json::{json, Value};
use wafer_block::ServiceOp;
use wafer_core::interfaces::storage::service::ListOptions;
use wafer_run::{context::Context, ErrorCode, WaferError};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// What can be where the list was: its name for a failed assertion, and what
/// it makes of the list.
type Damage = (&'static str, fn(&[u8]) -> Vec<u8>);

const NO_LISTS: [Damage; 4] = [
    ("emptied", |_| Vec::new()),
    ("cut off", |list| list[..list.len() / 2].to_vec()),
    ("other bytes, as many", |list| {
        list.iter().map(|byte| byte ^ 1).collect()
    }),
    ("as large as a program's memory", |list| {
        [list, &vec![0; 16 * 1024 * 1024]].concat()
    }),
];

const PAGE: &str = "<h1>Kiln Street</h1>";
const STYLE: &str = "h1 { color: teal }";
const ABOUT: &str = "<h1>About us</h1>";

fn sha_of(content: &str) -> String {
    blobs::sha256_hex(content.as_bytes())
}

/// Put `damaged` of what is stored as the list in its place.
async fn damage_list(ctx: &TestContext, (_, damaged): Damage) {
    let list = ctx
        .storage_get("impresspress/dev", workspace::FOLDER, workspace::KEY)
        .await
        .expect("a list is stored");
    replace(
        ctx,
        "impresspress/dev",
        workspace::FOLDER,
        workspace::KEY,
        &damaged(&list),
    )
    .await;
}

async fn replace(ctx: &TestContext, block: &str, folder: &str, key: &str, content: &[u8]) {
    ctx.storage_put(block, folder, key, content, "application/octet-stream")
        .await
        .expect("replace what is stored");
}

/// Something else where `content` is stored.
async fn damage_blob(ctx: &TestContext, content: &str) {
    replace(
        ctx,
        "impresspress/dev",
        blobs::FOLDER,
        &sha_of(content),
        b"something else",
    )
    .await;
}

/// Something else where the site is served from `path`.
async fn damage_published(ctx: &TestContext, path: &str) {
    replace(ctx, "wafer-run/web", "site", path, b"something else").await;
}

/// Something else in every object the sandbox has stored, and returns how
/// many that were.
async fn damage_everything(ctx: &TestContext) -> usize {
    let store = ctx.storage_service();
    let mut damaged = 0;
    for folder in [
        "impresspress/dev",
        "impresspress/dev/blobs",
        "impresspress/dev/artifacts",
        "wafer-run/web/site",
    ] {
        let listed = store
            .list(folder, &ListOptions::default())
            .await
            .expect("list what is stored");
        for object in listed.objects {
            store
                .put(folder, &object.key, b"something else", "text/plain")
                .await
                .expect("replace what is stored");
            damaged += 1;
        }
    }
    damaged
}

/// An origin that serves no seed.
fn no_seed() -> MapFetch {
    MapFetch::default()
}

/// An origin that does not answer.
struct UnreachableOrigin;

impl SeedFetch for UnreachableOrigin {
    fn try_get<'a>(&'a self, _url: &'a str) -> seed::FetchFuture<'a, Option<Vec<u8>>> {
        Box::pin(async { Err("offline".to_string()) })
    }
}

/// What a start does before anything is served, as far as it gets: look at
/// the list, and when it can go on, look for a seed and finish what an earlier
/// start left.
async fn start(ctx: &TestContext, origin: &dyn SeedFetch) -> Found {
    let shared = ctx.dev_shared();
    let found = lost_list::on_boot(ctx, &shared, origin)
        .await
        .expect("nothing failed while the start looked");
    if found != Found::Nothing {
        seed::on_boot(ctx, &shared, origin)
            .await
            .expect("no seed is refused");
        activation::converge_on_boot(ctx, &shared)
            .await
            .expect("the start goes on");
    }
    found
}

/// A list of `files` that was written again, with nothing else to report.
fn relisted(files: usize) -> Relisted {
    Relisted {
        files,
        stored_again: 0,
        lost: Vec::new(),
        blocks: Vec::new(),
        lost_blocks: Vec::new(),
        recovered: 0,
        unreadable: 0,
    }
}

async fn post(ctx: &TestContext, path: &str, request: Value) -> Value {
    output_http_json(dev_post(ctx, path, request).await).await
}

/// Write `content` at `path`, which holds `replaced`, or nothing, and see it
/// go live.
async fn publish(ctx: &TestContext, path: &str, content: &str, replaced: Option<&str>) {
    let written = post(
        ctx,
        "/b/dev/api/files/write",
        json!({"path": path, "content": content, "expected_sha256": replaced.map(sha_of)}),
    )
    .await;
    assert_eq!(written["generation"]["status"], "active", "{written}");
}

async fn read(ctx: &TestContext, path: &str) -> Value {
    post(ctx, "/b/dev/api/files/read", json!({ "path": path })).await
}

async fn served(ctx: &TestContext, path: &str) -> Option<String> {
    let bytes = ctx.storage_get("wafer-run/web", "site", path).await.ok()?;
    Some(String::from_utf8(bytes).expect("text"))
}

/// Everything a person has: what is live, the files they work with, and what
/// their store holds.
#[derive(Debug, PartialEq)]
struct Sandbox {
    live: Value,
    storage: Value,
    files: workspace::Workspace,
    served: Vec<Option<String>>,
}

const PATHS: [&str; 4] = ["about/index.html", "index.html", "llms.txt", "style.css"];

async fn sandbox(ctx: &TestContext) -> Sandbox {
    let mut now_served = Vec::new();
    for path in PATHS {
        now_served.push(served(ctx, path).await);
    }
    let status = dev_status(ctx).await;
    Sandbox {
        live: status["active_generation"]["id"].clone(),
        storage: status["storage"].clone(),
        files: workspace::load(ctx).await.expect("read the list"),
        served: now_served,
    }
}

/// A sandbox with a site of three files, one of which was changed.
async fn built() -> TestContext {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", "<h1>v1</h1>", None).await;
    publish(&ctx, "site/style.css", STYLE, None).await;
    publish(&ctx, "site/about/index.html", ABOUT, None).await;
    publish(&ctx, "site/index.html", PAGE, Some("<h1>v1</h1>")).await;
    ctx.drain_deferred().await;
    ctx
}

const LLMS: &str = "# The sandbox\n\nBuild a website here.\n";
const GUIDE: &str = "# Building the site\n";

/// An origin that serves a seed of `site`, for a sandbox.
fn origin(site: &[(&str, &str)]) -> MapFetch {
    let file = |(path, content): &(&str, &str)| seed_file(path, content.as_bytes());
    let manifest = SeedManifest {
        schema_version: seed::SCHEMA_VERSION,
        source_generation: None,
        site: site.iter().map(file).collect(),
        blocks: Vec::new(),
        data: None,
        sandbox: Some(SandboxSeed {
            template: "blank".to_string(),
            suggested_prompt: "Build me a shop.".to_string(),
            guide: file(&(seed::GUIDE_PATH, GUIDE)),
            llms: file(&(seed::LLMS_PATH, LLMS)),
        }),
    };
    let files = MapFetch::default()
        .with(
            seed::MANIFEST_URL,
            &serde_json::to_vec(&manifest).expect("serialize the manifest"),
        )
        .with(&seed::guide_url(seed::GUIDE_PATH), GUIDE.as_bytes())
        .with(&seed::llms_url(seed::LLMS_PATH), LLMS.as_bytes());
    site.iter().fold(files, |files, (path, content)| {
        files.with(&seed::site_url(path), content.as_bytes())
    })
}

const SEED: [(&str, &str); 2] = [("index.html", PAGE), ("style.css", STYLE)];

/// A sandbox nobody has worked in: what it has is the seed's.
async fn seeded() -> TestContext {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    assert_eq!(start(&ctx, &origin(&SEED)).await, Found::List);
    ctx
}

// ---------------------------------------------------------------------------
// A list that is one
// ---------------------------------------------------------------------------

/// Every start looks, so the look costs one read of the list, on a new
/// instance as on one that is used, and changes nothing.
#[tokio::test]
async fn a_start_with_a_list_only_reads_it() {
    for ctx in [
        TestContext::with_dev(FakeControl::new()).await,
        built().await,
    ] {
        let (reads, ops) = (ctx.storage_reads().len(), ctx.storage_ops().len());
        let found = lost_list::on_boot(&ctx, &ctx.dev_shared(), &UnreachableOrigin)
            .await
            .expect("look at the list");
        assert_eq!(found, Found::List);
        assert_eq!(
            ctx.storage_reads()[reads..],
            ["get_streaming impresspress/dev/workspace.json"]
        );
        assert_eq!(ctx.storage_ops().len(), ops);
    }
}

/// A later version may write more into a list than this one knows. Nothing is
/// wrong with such a list: this version cannot use it, and leaves everything
/// as it is.
#[tokio::test]
async fn a_list_of_a_later_version_is_kept() {
    let ctx = built().await;
    let list = ctx
        .storage_get("impresspress/dev", workspace::FOLDER, workspace::KEY)
        .await
        .expect("a list is stored");
    let mut list: Value = serde_json::from_slice(&list).expect("JSON");
    list["files"]["site/index.html"]["later"] = json!(true);
    let list = serde_json::to_vec(&list).expect("JSON");
    replace(
        &ctx,
        "impresspress/dev",
        workspace::FOLDER,
        workspace::KEY,
        &list,
    )
    .await;
    workspace::load(&ctx)
        .await
        .expect_err("this version cannot use it");

    let stored = everything_stored(&ctx).await;
    let found = lost_list::on_boot(&ctx, &ctx.dev_shared(), &no_seed()).await;
    assert_eq!(found.expect("look"), Found::List);
    gc::collect(&ctx, &ctx.dev_shared())
        .await
        .expect_err("nothing is collected without a list");
    ctx.drain_deferred().await;
    assert_eq!(everything_stored(&ctx).await, stored);
}

// ---------------------------------------------------------------------------
// A list that is none, and a site
// ---------------------------------------------------------------------------

/// The live site names its files too. So after the start the person has the
/// same files as before, and a write works.
#[tokio::test]
async fn a_list_that_cannot_be_read_is_written_again_from_the_live_site() {
    for damage in NO_LISTS {
        let ctx = built().await;
        let before = sandbox(&ctx).await;
        damage_list(&ctx, damage).await;
        let request = json!({"path": "site/index.html"});
        let refused = dev_post(&ctx, "/b/dev/api/files/read", request).await;
        assert_eq!(output_http_status(refused).await, 500, "{}", damage.0);

        let found = start(&ctx, &no_seed()).await;
        assert_eq!(found, Found::Relisted(relisted(3)), "{}", damage.0);
        assert_eq!(sandbox(&ctx).await, before, "{}", damage.0);

        publish(&ctx, "site/llms.txt", "Hello", None).await;
        assert_eq!(
            sandbox(&ctx).await.served,
            [ABOUT, PAGE, "Hello", STYLE].map(|content| Some(content.to_string())),
            "{}",
            damage.0
        );
        assert_eq!(start(&ctx, &no_seed()).await, Found::List, "{}", damage.0);
    }
}

/// What is far too long to be a list is refused by its size: its bytes are not
/// fetched to find that out.
#[tokio::test]
async fn a_list_that_is_too_long_is_not_read() {
    let ctx = built().await;
    let list = vec![b' '; 32 * 1024 * 1024];
    replace(
        &ctx,
        "impresspress/dev",
        workspace::FOLDER,
        workspace::KEY,
        &list,
    )
    .await;
    let before = ctx.storage_bytes_read();
    assert_eq!(start(&ctx, &no_seed()).await, Found::Relisted(relisted(3)));
    let read = ctx.storage_bytes_read() - before;
    assert!(read < 4 * 1024 * 1024, "{read} bytes of 32 MiB were read");
}

/// Content that is damaged is taken from the published copy of the file, and
/// a published copy that is damaged is written again from the content.
#[tokio::test]
async fn the_store_and_the_published_folder_repair_each_other() {
    let ctx = built().await;
    let before = sandbox(&ctx).await;
    damage_list(&ctx, NO_LISTS[0]).await;
    damage_blob(&ctx, STYLE).await;
    damage_published(&ctx, "index.html").await;
    damage_published(&ctx, "about/index.html").await;

    let found = start(&ctx, &no_seed()).await;
    assert_eq!(
        found,
        Found::Relisted(Relisted {
            stored_again: 1,
            ..relisted(3)
        })
    );
    assert_eq!(sandbox(&ctx).await, before);
    assert_eq!(read(&ctx, "site/style.css").await["content"], STYLE);
}

/// In a sandbox nobody has worked in, everything can be fetched again from
/// where it came from: the list, the files, the published site, and the
/// sandbox's own `llms.txt` beside it.
#[tokio::test]
async fn a_sandbox_of_which_nothing_reads_back_is_put_right_from_the_seed() {
    let ctx = seeded().await;
    let before = sandbox(&ctx).await;
    assert_eq!(
        before.served,
        [None, Some(PAGE), Some(LLMS), Some(STYLE)].map(|content| content.map(str::to_string))
    );
    // The list, two files, their published copies, and llms.txt.
    assert_eq!(damage_everything(&ctx).await, 6);

    let found = start(&ctx, &origin(&SEED)).await;
    assert_eq!(
        found,
        Found::Relisted(Relisted {
            stored_again: 2,
            ..relisted(2)
        })
    );
    let now = sandbox(&ctx).await;
    assert_eq!(now.served, before.served);
    assert_eq!(now.live, before.live);
    assert_eq!(now.storage, before.storage);
    assert_eq!(now.files.files, before.files.files);
    publish(&ctx, "site/index.html", ABOUT, Some(PAGE)).await;
}

/// One file that has its content is enough to go on. The others stay in the
/// list, so whoever needs one is told which it is, and are not published: what
/// was there under their names is not theirs. Written again, a file is what
/// it was.
#[tokio::test]
async fn a_file_whose_content_is_nowhere_is_named() {
    let ctx = built().await;
    let before = sandbox(&ctx).await;
    damage_list(&ctx, NO_LISTS[2]).await;
    for (path, content) in [("index.html", PAGE), ("style.css", STYLE)] {
        damage_blob(&ctx, content).await;
        damage_published(&ctx, path).await;
    }

    let found = start(&ctx, &no_seed()).await;
    let relisted = Relisted {
        lost: vec!["site/index.html".to_string(), "site/style.css".to_string()],
        ..relisted(3)
    };
    assert_eq!(
        relisted.to_string(),
        "the list of this site's files could not be read and was written again from the live \
         site: 3 file(s), 0 of them stored again; the content of these is lost, write them again \
         or delete them: site/index.html, site/style.css"
    );
    assert_eq!(found, Found::Relisted(relisted));
    let now = sandbox(&ctx).await;
    assert_eq!(now.files.files, before.files.files);
    assert_eq!(now.served, [Some(ABOUT.to_string()), None, None, None]);
    assert_eq!(
        read(&ctx, "site/style.css").await["message"],
        "the stored content of site/style.css is damaged. Write the file again, or delete it."
    );

    // Neither stands in the way of a file beside it.
    publish(&ctx, "site/llms.txt", "Hello", None).await;
    publish(&ctx, "site/index.html", PAGE, Some(PAGE)).await;
    let deleted = post(
        &ctx,
        "/b/dev/api/files/delete",
        json!({"path": "site/style.css", "expected_sha256": sha_of(STYLE)}),
    )
    .await;
    assert_eq!(deleted["generation"]["status"], "active", "{deleted}");
    assert_eq!(
        sandbox(&ctx).await.served,
        [Some(ABOUT), Some(PAGE), Some("Hello"), None].map(|content| content.map(str::to_string))
    );
}

/// A site with no file in it has nothing to look for, and somebody works on
/// it all the same.
#[tokio::test]
async fn the_list_of_a_site_without_files_is_written_again_empty() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    let deleted = post(
        &ctx,
        "/b/dev/api/files/delete",
        json!({"path": "site/index.html", "expected_sha256": sha_of(PAGE)}),
    )
    .await;
    assert_eq!(deleted["generation"]["status"], "active", "{deleted}");
    damage_list(&ctx, NO_LISTS[2]).await;

    assert_eq!(start(&ctx, &no_seed()).await, Found::Relisted(relisted(0)));
    publish(&ctx, "site/index.html", STYLE, None).await;
}

/// The list is the only thing that names a block's sources, so they are gone
/// with it. The block is not: it runs on, and the log says which it was.
#[tokio::test]
async fn a_block_runs_on_without_its_sources() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    let shared = ctx.dev_shared();
    let blocks = vec![hello(&ctx).await];
    activation::request(
        &ctx,
        &shared,
        GenerationCause::BlockCompile,
        ActivationIntent::BlockSet { site: None, blocks },
        activation::Maintenance::Inline,
    )
    .await
    .expect("the block activates");
    damage_list(&ctx, NO_LISTS[0]).await;

    let Found::Relisted(relisted) = start(&ctx, &no_seed()).await else {
        panic!("the list is written again");
    };
    assert_eq!(relisted.blocks, ["site/hello"]);
    assert!(
        relisted.to_string().ends_with(
            "; these blocks run on, but their sources are not under their names any more: \
                 site/hello"
        ),
        "{relisted}"
    );
    let running = activation::converge_on_boot(&ctx, &shared)
        .await
        .expect("the start goes on");
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].name, "site/hello");
    artifacts::get(&ctx, &running[0].artifact_sha256)
        .await
        .expect("its artifact is kept");
    publish(&ctx, "site/index.html", ABOUT, Some(PAGE)).await;
}

/// A block whose artifact is lost as well does not run on. That stops no start
/// where somebody has worked, and the log names the block as lost.
#[tokio::test]
async fn a_block_without_its_artifact_is_named_as_lost() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    let blocks = vec![hello(&ctx).await];
    let artifact = artifacts::key_for(&blocks[0].artifact_sha256);
    // On a site with files, and on one that is the block alone.
    for files in [0, 1] {
        if files > 0 {
            publish(&ctx, "site/index.html", PAGE, None).await;
        }
        activation::request(
            &ctx,
            &ctx.dev_shared(),
            GenerationCause::BlockCompile,
            ActivationIntent::BlockSet {
                site: None,
                blocks: blocks.clone(),
            },
            activation::Maintenance::Inline,
        )
        .await
        .expect("the block activates");
        replace(
            &ctx,
            "impresspress/dev",
            workspace::FOLDER,
            workspace::KEY,
            b"something else",
        )
        .await;
        replace(
            &ctx,
            "impresspress/dev",
            artifacts::FOLDER,
            &artifact,
            b"something else",
        )
        .await;

        let found = lost_list::on_boot(&ctx, &ctx.dev_shared(), &no_seed()).await;
        let relisted = Relisted {
            lost_blocks: vec!["site/hello".to_string()],
            ..relisted(files)
        };
        assert!(
            relisted
                .to_string()
                .ends_with("; these blocks are lost, write them again or remove them: site/hello"),
            "{relisted}"
        );
        assert_eq!(
            found.expect("look"),
            Found::Relisted(relisted),
            "{files} files"
        );
        artifacts::put(&ctx, HELLO).await.expect("compiled again");
    }
}

/// What [`hello`]'s artifact is.
const HELLO: &[u8] = b"\0asm\x01\0\0\0";

/// What somebody wrote and never compiled is in no generation. The store has
/// it all the same, so the new list has it, under names of its own, and it is
/// kept for as long as the person wants it.
#[tokio::test]
async fn sources_that_only_the_list_named_are_listed_again() {
    const SOURCES: [&str; 2] = ["[package]\n", "// a guest\n"];
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    for (path, content) in ["Cargo.toml", "src/lib.rs"].into_iter().zip(SOURCES) {
        let path = format!("blocks/hello/{path}");
        let request = json!({"path": path, "content": content, "expected_sha256": null});
        post(&ctx, "/b/dev/api/files/write", request).await;
    }
    // One of what the store has is not what it should be.
    blobs::put(&ctx, b"gone").await.expect("store");
    damage_blob(&ctx, "gone").await;
    damage_list(&ctx, NO_LISTS[0]).await;

    let relisted = Relisted {
        recovered: 2,
        unreadable: 1,
        ..relisted(1)
    };
    assert!(
        relisted.to_string().ends_with(
            "; of what else was stored here, such as the sources of blocks, 2 file(s) are in \
             blocks/recovered/ now, and 1 could not be read"
        ),
        "{relisted}"
    );
    assert_eq!(start(&ctx, &no_seed()).await, Found::Relisted(relisted));
    publish(&ctx, "site/index.html", ABOUT, Some(PAGE)).await;
    ctx.drain_deferred().await;
    for content in SOURCES {
        let path = format!("{}{}.txt", lost_list::RECOVERED, &sha_of(content)[..12]);
        assert_eq!(read(&ctx, &path).await["content"], content, "{path}");
        let request = json!({"path": path, "expected_sha256": sha_of(content)});
        let deleted = post(&ctx, "/b/dev/api/files/delete", request).await;
        assert_eq!(deleted["path"], path.as_str(), "{deleted}");
    }
}

/// Where no blocks are offered there are no sources to list, and nothing is
/// listed that nobody there could do anything with.
#[tokio::test]
async fn a_sandbox_of_pages_lists_its_pages_alone() {
    let ctx = TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), Offer::Pages)
        .await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    blobs::put(&ctx, b"an earlier page").await.expect("store");
    damage_list(&ctx, NO_LISTS[0]).await;
    assert_eq!(start(&ctx, &no_seed()).await, Found::Relisted(relisted(1)));
}

/// One block, stored the way staging stores one: a build row, then the
/// artifact.
async fn hello(ctx: &TestContext) -> DynamicBlockSpec {
    let bytes = HELLO;
    repo::builds::insert(
        ctx,
        &repo::builds::NewBuild {
            block_name: "site/hello".to_string(),
            source_manifest_sha256: "src".to_string(),
            artifact_sha256: blobs::sha256_hex(bytes),
            block_info_json: "null".to_string(),
            diagnostics_json: "[]".to_string(),
            compiler_version: "rubrc@pinned".to_string(),
            artifact_bytes: bytes.len() as u64,
        },
    )
    .await
    .expect("record the build");
    DynamicBlockSpec {
        name: "site/hello".to_string(),
        artifact_sha256: artifacts::put(ctx, bytes).await.expect("store it"),
        routes: vec![DynamicRoute {
            prefix: "/b/hello/".to_string(),
            access: RouteAccessKind::Public,
        }],
        capabilities: wafer_block::BlockCapabilities::none(),
        wafer_guest_version: 0,
    }
}

// ---------------------------------------------------------------------------
// While an activation was cut off
// ---------------------------------------------------------------------------

/// Journal an activation of `site` that was cut off in `phase`, the way a
/// process that ended there leaves it.
async fn cut_off(ctx: &TestContext, site: &[(&str, &str)], phase: ActivationPhase) {
    let mut ws = workspace::Workspace::default();
    for (path, content) in site {
        blobs::put(ctx, content.as_bytes()).await.expect("store");
        ws.insert(
            &format!("site/{path}"),
            sha_of(content),
            content.len() as u64,
        );
    }
    let state = runtime_state::read(ctx).await.expect("read the journal");
    let id = repo::new_id();
    let site = generation::SiteManifest {
        files: workspace::site_manifest(&ws),
    };
    let mut manifest = GenerationManifest::staged(site, Vec::new());
    manifest.identify(id.clone(), state.active_generation_id.clone());
    generations::insert(
        ctx,
        &NewGeneration {
            id: id.clone(),
            parent_id: manifest.parent_id.clone(),
            cause: GenerationCause::SiteWrite,
            brought_by: None,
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
            desired_generation_id: Some(id),
            activation_phase: phase,
            ..state
        },
    )
    .await
    .expect("journal the activation");
}

/// The last thing the person saved is in an activation that was cut off. The
/// start finishes it, so the list is that one's.
#[tokio::test]
async fn a_save_that_was_cut_off_is_in_the_list() {
    for phase in [ActivationPhase::Validating, ActivationPhase::Publishing] {
        let ctx = built().await;
        let next = [
            ("about/index.html", ABOUT),
            ("index.html", "<h1>v3</h1>"),
            ("llms.txt", "Hello"),
            ("style.css", STYLE),
        ];
        cut_off(&ctx, &next, phase).await;
        damage_list(&ctx, NO_LISTS[0]).await;

        let found = start(&ctx, &no_seed()).await;
        assert_eq!(found, Found::Relisted(relisted(4)), "{phase:?}");
        assert_eq!(
            sandbox(&ctx).await.served,
            next.map(|(_, content)| Some(content.to_string())),
            "{phase:?}"
        );
        publish(&ctx, "site/index.html", PAGE, Some("<h1>v3</h1>")).await;
        assert_eq!(served(&ctx, "llms.txt").await.as_deref(), Some("Hello"));
    }
}

/// An activation that was cut off cannot be finished without all of its
/// content. What is served is then the site that was live, and the list still
/// has what was saved last.
#[tokio::test]
async fn a_save_that_was_cut_off_and_cannot_be_finished_is_only_in_the_list() {
    for phase in [ActivationPhase::Validating, ActivationPhase::Publishing] {
        let ctx = built().await;
        let next = [("index.html", "<h1>v3</h1>"), ("style.css", STYLE)];
        cut_off(&ctx, &next, phase).await;
        damage_list(&ctx, NO_LISTS[0]).await;
        damage_blob(&ctx, STYLE).await;
        damage_published(&ctx, "style.css").await;

        let Found::Relisted(relisted) = start(&ctx, &no_seed()).await else {
            panic!("the list is written again, {phase:?}");
        };
        assert_eq!(relisted.files, 2, "{phase:?}");
        assert_eq!(relisted.lost, ["site/style.css"], "{phase:?}");
        assert_eq!(
            sandbox(&ctx).await.served,
            [Some(ABOUT), Some(PAGE), None, None].map(|content| content.map(str::to_string)),
            "{phase:?}"
        );
        assert_eq!(
            read(&ctx, "site/index.html").await["content"],
            "<h1>v3</h1>",
            "{phase:?}"
        );
        // Once the file is there again, all of it goes live.
        publish(&ctx, "site/style.css", STYLE, Some(STYLE)).await;
        assert_eq!(
            sandbox(&ctx).await.served,
            [None, Some("<h1>v3</h1>"), None, Some(STYLE)]
                .map(|content| content.map(str::to_string)),
            "{phase:?}"
        );
    }
}

/// A start that ends before the list is saved has not written it, and the next
/// one does all of it over.
#[tokio::test]
async fn a_start_that_was_cut_short_is_made_up_for() {
    let ctx = built().await;
    let before = sandbox(&ctx).await;
    damage_list(&ctx, NO_LISTS[0]).await;
    damage_blob(&ctx, STYLE).await;
    damage_published(&ctx, "index.html").await;
    ctx.fail_next_storage_put_to("impresspress/dev", "", workspace::KEY, "no room");
    let error = lost_list::on_boot(&ctx, &ctx.dev_shared(), &no_seed())
        .await
        .expect_err("the list cannot be saved");
    assert!(
        error.message.contains("the storage is full"),
        "{}",
        error.message
    );

    assert_eq!(start(&ctx, &no_seed()).await, Found::Relisted(relisted(3)));
    assert_eq!(sandbox(&ctx).await, before);
}

// ---------------------------------------------------------------------------
// A list that is none, and nothing to write it from
// ---------------------------------------------------------------------------

/// Every object the sandbox has stored.
async fn everything_stored(ctx: &TestContext) -> Vec<(String, Vec<u8>)> {
    let store = ctx.storage_service();
    let mut stored = Vec::new();
    for folder in [
        "impresspress/dev",
        "impresspress/dev/blobs",
        "wafer-run/web/site",
    ] {
        let listed = store
            .list(folder, &ListOptions::default())
            .await
            .expect("list what is stored");
        for object in listed.objects {
            let (bytes, _) = store.get(folder, &object.key).await.expect("read it");
            stored.push((format!("{folder}/{}", object.key), bytes));
        }
    }
    stored
}

/// Without a list, and with no file of the site that reads back, there is
/// nothing to start. The start says so, and nothing is changed: it is for the
/// person to say what becomes of it.
#[tokio::test]
async fn a_start_with_nothing_to_go_on_stops_and_keeps_what_is_stored() {
    let ctx = built().await;
    damage_everything(&ctx).await;
    let (stored, live) = (
        everything_stored(&ctx).await,
        runtime_state::read(&ctx).await.expect("read the journal"),
    );

    // Asked again, as after "Try again", it says the same; and the seed of
    // another site is no help.
    for origin in [
        no_seed(),
        no_seed(),
        origin(&[("index.html", "<h1>Another site</h1>")]),
    ] {
        assert_eq!(start(&ctx, &origin).await, Found::Nothing);
        assert_eq!(everything_stored(&ctx).await, stored);
        let now = runtime_state::read(&ctx).await.expect("read the journal");
        assert_eq!(now.active_generation_id, live.active_generation_id);
    }
}

/// What a seed has of a site is not what somebody made of it. So when this
/// origin serves another one by now, and that has only some of the files, a
/// start stops where the others are nowhere: on a site as it was imported,
/// because nobody would know what is missing, and on one somebody has worked
/// on, when nothing of it reads back here. With one file of it left, that
/// person goes on with it and with those the seed has.
#[tokio::test]
async fn the_files_of_a_seed_are_no_site_by_themselves() {
    let newer = [("index.html", "<h1>A newer start page</h1>"), SEED[1]];
    let as_imported = seeded().await;
    let worked_on = seeded().await;
    publish(&worked_on, "site/index.html", "<h1>v2</h1>", Some(PAGE)).await;
    for ctx in [&as_imported, &worked_on] {
        damage_everything(ctx).await;
        assert_eq!(start(ctx, &origin(&newer)).await, Found::Nothing);
    }

    let ctx = seeded().await;
    publish(&ctx, "site/index.html", "<h1>v2</h1>", Some(PAGE)).await;
    publish(&ctx, "site/about/index.html", ABOUT, None).await;
    damage_everything(&ctx).await;
    replace(
        &ctx,
        "wafer-run/web",
        "site",
        "about/index.html",
        ABOUT.as_bytes(),
    )
    .await;
    assert_eq!(
        start(&ctx, &origin(&newer)).await,
        Found::Relisted(Relisted {
            files: 3,
            stored_again: 2,
            lost: vec!["site/index.html".to_string()],
            blocks: Vec::new(),
            lost_blocks: Vec::new(),
            recovered: 0,
            unreadable: 0,
        })
    );
}

/// The same where no site was ever live.
#[tokio::test]
async fn a_start_with_no_site_to_go_on_stops() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    post(
        &ctx,
        "/b/dev/api/files/write",
        json!({"path": "blocks/hello/src/lib.rs", "content": "// a guest\n", "expected_sha256": null}),
    )
    .await;
    damage_list(&ctx, NO_LISTS[2]).await;
    let stored = everything_stored(&ctx).await;
    assert_eq!(start(&ctx, &no_seed()).await, Found::Nothing);
    assert_eq!(everything_stored(&ctx).await, stored);
}

// ---------------------------------------------------------------------------
// What cannot be learned
// ---------------------------------------------------------------------------

/// A read that fails says nothing about what is stored, whichever read it is.
/// It stops no start and writes no list, and the next start looks again.
#[tokio::test]
async fn a_read_that_fails_stops_nothing() {
    // The list, then the first file's content, then its published copy.
    for passing in 0..3 {
        let ctx = built().await;
        let before = sandbox(&ctx).await;
        damage_list(&ctx, NO_LISTS[2]).await;
        damage_blob(&ctx, ABOUT).await;
        let stored = everything_stored(&ctx).await;
        let failing = FailingServiceOpContext::failing_with(
            ctx.clone(),
            "wafer-run/storage",
            vec![ServiceOp::STORAGE_GET_STREAMING],
            WaferError::new(ErrorCode::Internal, "the disk did not answer"),
        )
        .after_passing(passing);
        assert_eq!(
            looked_at(&ctx, &failing, &no_seed()).await,
            "the disk did not answer",
            "after {passing}"
        );
        assert_eq!(everything_stored(&ctx).await, stored, "after {passing}");

        assert!(matches!(
            start(&ctx, &no_seed()).await,
            Found::Relisted(Relisted { lost, .. }) if lost.is_empty()
        ));
        assert_eq!(sandbox(&ctx).await, before, "after {passing}");
    }
}

/// Nor does an origin that does not answer: it may have the content.
#[tokio::test]
async fn an_origin_that_does_not_answer_stops_nothing() {
    let ctx = seeded().await;
    let before = sandbox(&ctx).await;
    damage_everything(&ctx).await;
    let stored = everything_stored(&ctx).await;
    assert_eq!(looked_at(&ctx, &ctx, &UnreachableOrigin).await, "offline");
    assert_eq!(everything_stored(&ctx).await, stored);

    start(&ctx, &origin(&SEED)).await;
    assert_eq!(sandbox(&ctx).await.served, before.served);
}

/// Why a start over `over` could not look.
async fn looked_at(ctx: &TestContext, over: &dyn Context, origin: &dyn SeedFetch) -> String {
    lost_list::on_boot(over, &ctx.dev_shared(), origin)
        .await
        .expect_err("a read failed")
        .message
}
