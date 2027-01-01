//! What a sandbox offers: everything the workspace has, or the pages of a
//! site and nothing else (`[sandbox] offer` in `impresspress.toml`,
//! `blocks::dev::Offer`).
//!
//! Every test asks the block over its own routes, on a sandbox of the kind it
//! is about. What a sandbox that offers everything DOES is the subject of the
//! other `dev_*.rs` files, all of which run on one; here it only shows that
//! each call a sandbox of pages refuses is a call that works.
//!
//! Gated on `block-dev` for the same reason `dev_status.rs` is: these tests
//! drive the workspace half of the block, which no build without that
//! feature compiles.
#![cfg(feature = "block-dev")]

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read as _,
};

use base64ct::{Base64, Encoding as _};
use impresspress_core::{
    blocks::{
        all_block_infos,
        auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        dev::{
            activation, assets, blobs,
            control::{DynamicBlockSpec, DynamicRoute, RouteAccessKind},
            offer::SITE,
            repo, scaffold, seed,
            test_support::{
                dev_get, dev_post, dev_status, fake_shared, hello_info, seed_file, FakeControl,
                MapFetch,
            },
            tools::SELECTIONS,
            DevBlock, Offer, BLOCK_NAME, ROUTES,
        },
    },
    endpoint_match::action_for_method,
    pages_site,
    test_support::{admin_msg, output_html, output_json, TestContext},
};
use serde_json::{json, Value};
use wafer_block::http_codec::{collect_http_response, HttpResponseParts};
use wafer_run::{context::Context as _, AuthLevel, Block as _, HttpMethod};

// ---------------------------------------------------------------------------
// What a sandbox of pages says
// ---------------------------------------------------------------------------

/// What refuses a file that cannot be part of a site of pages.
fn not_kept(path: &str) -> String {
    format!(
        "A site of pages is made of pages, styles, pictures, fonts and PDF files. {path} is not \
         one of those. `dev_read_reference` says what is kept, and what to do instead."
    )
}

/// What refuses a file that is not the site's.
const OUTSIDE_THE_SITE: &str =
    "Every file of the site is in the folder `site/`. Give its name with it, such as \
     `site/index.html`.";

/// What refuses the source of a backend block.
const NO_BLOCKS: &str = "Backend blocks are not made here. For a shop or backend blocks, use \
                         https://build-bootstrap.impresspress.org. Made there, they cannot go \
                         online yet.";

/// What refuses the 101st file, however many are there and come at once.
const AT_MOST_100_FILES: &str =
    "A site holds at most 100 files. Leave out or delete those it does not need.";

/// What refuses a change, of one file or of several, after which the site
/// would hold `bytes`.
fn site_too_large(bytes: u64) -> String {
    format!(
        "With this change the site would hold {bytes} bytes. The limit is 10 MB. Make its pictures \
         smaller, or leave out files it does not need."
    )
}

/// What refuses a file of more than 512 KB.
fn file_too_large(path: &str) -> String {
    format!(
        "{path} is too large: a file can have at most 512 KB. Make it smaller first, such as a \
         picture with fewer pixels."
    )
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The largest file either kind of sandbox takes, and the largest site a
/// sandbox of pages keeps: twenty of those files, to the byte.
const LARGEST_FILE: usize = 512 * 1024;
const FILES_IN_A_FULL_SITE: usize = 20;

/// A sandbox that offers `offer`, with nothing in it yet.
async fn sandbox(offer: Offer) -> TestContext {
    TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), offer)
        .await
}

fn body(answer: &HttpResponseParts) -> Value {
    serde_json::from_slice(&answer.body)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&answer.body)))
}

fn message(answer: &HttpResponseParts) -> String {
    body(answer)["message"]
        .as_str()
        .unwrap_or_else(|| panic!("no message: {}", body(answer)))
        .to_string()
}

fn header<'a>(answer: &'a HttpResponseParts, name: &str) -> Option<&'a str> {
    answer
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

async fn get(ctx: &TestContext, path: &str) -> HttpResponseParts {
    collect_http_response(dev_get(ctx, path).await).await
}

async fn post(ctx: &TestContext, path: &str, request: Value) -> HttpResponseParts {
    collect_http_response(dev_post(ctx, path, request).await).await
}

/// `path` as a new file holding `content`, as a write names it.
fn new_file(path: &str, content: &str) -> Value {
    json!({"path": path, "content": content, "expected_sha256": null})
}

async fn write(ctx: &TestContext, path: &str, content: &str) -> HttpResponseParts {
    post(ctx, "/b/dev/api/files/write", new_file(path, content)).await
}

async fn write_batch(ctx: &TestContext, files: Vec<Value>) -> HttpResponseParts {
    post(
        ctx,
        "/b/dev/api/files/write-batch",
        json!({ "files": files }),
    )
    .await
}

/// Every file in the workspace: its path and its SHA-256.
async fn files(ctx: &TestContext) -> BTreeMap<String, String> {
    body(&get(ctx, "/b/dev/api/files").await)["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|file| {
            let text = |key: &str| file[key].as_str().expect("text").to_string();
            (text("path"), text("sha256"))
        })
        .collect()
}

/// `path` with `content` in place of what it holds, as a write names it.
async fn replacement(ctx: &TestContext, path: &str, content: &str) -> Value {
    let sha256 = files(ctx).await[path].clone();
    json!({"path": path, "content": content, "expected_sha256": sha256})
}

async fn replace(ctx: &TestContext, path: &str, content: &str) -> HttpResponseParts {
    let request = replacement(ctx, path, content).await;
    post(ctx, "/b/dev/api/files/write", request).await
}

/// Writes a site of exactly the size a sandbox of pages keeps. Every file has
/// the same content: a site is measured by what it serves, which is each file
/// at its own address, not by how often the store had to keep the bytes.
async fn fill_to_the_byte(ctx: &TestContext) {
    let content = "x".repeat(LARGEST_FILE);
    let site = (0..FILES_IN_A_FULL_SITE)
        .map(|i| new_file(&format!("site/{i:02}.txt"), &content))
        .collect();
    let written = write_batch(ctx, site).await;
    assert_eq!(written.status, 200, "{}", body(&written));
}

/// `count` files of the largest size, no two alike and none like those of
/// another `fill`.
fn large_files(count: usize, fill: char) -> Vec<(String, String)> {
    (0..count)
        .map(|i| {
            let mut content = format!("{fill}{i:02}");
            content.extend(std::iter::repeat_n(fill, LARGEST_FILE - content.len()));
            (format!("site/{i:02}.txt"), content)
        })
        .collect()
}

/// Writes [`large_files`] over what is there, as one change.
async fn write_large_files(ctx: &TestContext, count: usize, fill: char) -> HttpResponseParts {
    let there = files(ctx).await;
    let changed = large_files(count, fill)
        .iter()
        .map(|(path, content)| {
            json!({"path": path, "content": content, "expected_sha256": there.get(path)})
        })
        .collect();
    write_batch(ctx, changed).await
}

/// The ids of the versions that are kept, newest first.
async fn versions(ctx: &TestContext) -> Vec<String> {
    body(&get(ctx, "/b/dev/api/generations").await)["generations"]
        .as_array()
        .expect("generations")
        .iter()
        .map(|version| version["id"].as_str().expect("an id").to_string())
        .collect()
}

async fn roll_back(ctx: &TestContext, id: &str) -> HttpResponseParts {
    post(
        ctx,
        &format!("/b/dev/api/generations/{id}/rollback"),
        json!({}),
    )
    .await
}

/// A full site can be changed as a whole again and again. The room for it is
/// that of the oldest versions, and who asks for one of those is told so.
#[tokio::test]
async fn a_change_within_the_sites_limits_is_never_refused_for_earlier_versions() {
    let ctx = sandbox(Offer::Pages).await;
    let mut first = None;
    let mut dropped = 0;
    for fill in 'a'..='j' {
        let written = write_large_files(&ctx, FILES_IN_A_FULL_SITE, fill).await;
        assert_eq!(written.status, 200, "{fill}: {}", body(&written));
        first.get_or_insert(body(&written)["generation"]["id"].clone());
        match body(&written).get("dropped_generations") {
            Some(count) => dropped += count.as_u64().expect("a number, never null"),
            None => assert!(fill <= 'f', "{fill}: the store was full"),
        }
        ctx.drain_deferred().await;
    }
    let stored = body(&get(&ctx, "/b/dev/api/status").await)["storage"]["blobs_bytes"].clone();
    assert!(stored.as_u64().expect("bytes") <= 64 * 1024 * 1024);

    let kept = versions(&ctx).await;
    assert_eq!(kept.len(), 6, "of 10 MiB each, in 64 MiB");
    assert_eq!(dropped, 4, "each answer says what went for it");
    let first = first.expect("a version");
    let gone = roll_back(&ctx, first.as_str().expect("an id")).await;
    assert_eq!(gone.status, 404);
    assert_eq!(
        message(&gone),
        format!(
            "generation {first} is not kept. Up to 20 are, and the oldest go first, sooner when \
             a change needs their room. `dev_list_generations` lists the newest 20, and with \
             `limit` 200 every one that is there."
        )
    );

    // The one before is there.
    let back = roll_back(&ctx, &kept[1]).await;
    assert_eq!(back.status, 200, "{}", body(&back));
    let before = large_files(1, 'i').remove(0).1;
    assert_eq!(
        files(&ctx).await["site/00.txt"],
        impresspress_core::blocks::dev::blobs::sha256_hex(before.as_bytes())
    );
}

/// Where nothing limits the site alone, the live version, the one before it
/// and the change can be too much. Then nothing is dropped or written, and
/// what the refusal says to do works.
#[tokio::test]
async fn a_change_that_cannot_fit_leaves_every_version_and_says_what_to_do() {
    let ctx = sandbox(Offer::Everything).await;
    let half = 64;
    let small = write(&ctx, "site/small.txt", "small").await;
    assert_eq!(small.status, 200);
    for fill in ['a', 'b'] {
        let written = write_large_files(&ctx, half - 1, fill).await;
        assert_eq!(written.status, 200, "{}", body(&written));
        ctx.drain_deferred().await;
    }
    let (kept, there) = (versions(&ctx).await, files(&ctx).await);
    assert_eq!(kept.len(), 3);

    let refused = write_large_files(&ctx, 3, 'c').await;
    assert_eq!(refused.status, 413);
    let needed = (2 * (half - 1) + 3) * LARGEST_FILE + "small".len();
    assert_eq!(
        message(&refused),
        format!(
            "There is no room for this change. With it, what has to be kept takes {needed} bytes: \
             the files, the version that is live, the one before it, and any version in use right \
             now. At most 67108864 bytes are kept. Nothing was written, and no earlier version \
             was dropped. Write less at once, or delete files that are not needed: their room is \
             free after one more change to the site."
        )
    );
    assert_eq!(versions(&ctx).await, kept);
    assert_eq!(files(&ctx).await, there);

    // One file less, and then the change.
    let deleted = post(
        &ctx,
        "/b/dev/api/files/delete",
        json!({"path": "site/62.txt", "expected_sha256": there["site/62.txt"]}),
    )
    .await;
    assert_eq!(deleted.status, 200, "{}", body(&deleted));
    let written = write_large_files(&ctx, 3, 'c').await;
    assert_eq!(written.status, 200, "{}", body(&written));
}

/// Writes `count` small files, in as few calls as the batch size allows.
async fn write_small_files(ctx: &TestContext, count: usize) {
    let paths: Vec<String> = (0..count).map(|i| format!("site/{i:03}.txt")).collect();
    for batch in paths.chunks(64) {
        let written =
            write_batch(ctx, batch.iter().map(|path| new_file(path, "x")).collect()).await;
        assert_eq!(written.status, 200, "{}", body(&written));
    }
}

/// The names in a downloaded archive with their content, in archive order.
fn archive(bytes: Vec<u8>) -> Vec<(String, Vec<u8>)> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("the download is a readable zip");
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).expect("entry");
            let name = file.name().expect("a decodable entry name").into_owned();
            let mut content = Vec::new();
            file.read_to_end(&mut content).expect("read entry");
            (name, content)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

/// What a site of pages is made of. Written out rather than read from
/// [`pages_site::EXTENSIONS`], so that a type added to that list, or dropped
/// from it, is a decision this file asks for too.
const KEPT: [&str; 16] = [
    "html", "htm", "css", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff",
    "woff2", "txt", "xml", "pdf",
];

/// Files under `site/` that are not part of a site of pages: scripts, data, a
/// program, and files whose name does not say what they are.
const NOT_KEPT: [&str; 8] = [
    "site/app.js",
    "site/x.mjs",
    "site/data.json",
    "site/a.wasm",
    "site/noextension",
    "site/trailing.",
    "site/.html",
    "site/index.html.js",
];

/// Files that are not the site's, and what refuses them: a backend block's
/// source, also under a name no block can have, and what someone writes who
/// leaves the `site/` out.
const NOT_THE_SITES: [(&str, &str); 11] = [
    ("blocks/hello/src/lib.rs", NO_BLOCKS),
    ("blocks/x/src/lib.rs", NO_BLOCKS),
    ("blocks/hello", NO_BLOCKS),
    ("index.html", OUTSIDE_THE_SITE),
    ("images/hut.png", OUTSIDE_THE_SITE),
    ("/index.html", OUTSIDE_THE_SITE),
    ("./index.html", OUTSIDE_THE_SITE),
    ("", OUTSIDE_THE_SITE),
    // A folder, and no file in it.
    ("site/", OUTSIDE_THE_SITE),
    ("site/images/", OUTSIDE_THE_SITE),
    ("blocks/", NO_BLOCKS),
];

#[tokio::test]
async fn pages_keeps_pages_styles_pictures_fonts_and_pdfs() {
    assert_eq!(pages_site::EXTENSIONS, KEPT);

    let ctx = sandbox(Offer::Pages).await;
    let mut kept = BTreeSet::new();
    for extension in KEPT {
        for path in [
            format!("site/files/lower.{extension}"),
            format!("site/files/UPPER.{}", extension.to_uppercase()),
        ] {
            let written = write(&ctx, &path, extension).await;
            assert_eq!(written.status, 200, "{path}: {}", body(&written));
            assert_eq!(body(&written)["generation"]["status"], "active", "{path}");
            kept.insert(path);
        }
    }

    for path in NOT_KEPT {
        let refused = write(&ctx, path, "x").await;
        assert_eq!(refused.status, 400, "{path}: {}", body(&refused));
        assert_eq!(message(&refused), not_kept(path));
    }
    for (path, sentence) in NOT_THE_SITES {
        let refused = write(&ctx, path, "x").await;
        assert_eq!(refused.status, 400, "{path}: {}", body(&refused));
        assert_eq!(message(&refused), sentence, "{path}");
    }

    let held: BTreeSet<String> = files(&ctx).await.into_keys().collect();
    assert_eq!(held, kept, "nothing that was refused is there");
}

#[tokio::test]
async fn a_batch_with_one_file_that_is_not_kept_writes_nothing() {
    let ctx = sandbox(Offer::Pages).await;
    for (path, sentence) in [
        ("site/app.js", not_kept("site/app.js")),
        ("blocks/hello/src/lib.rs", NO_BLOCKS.to_string()),
        ("index.html", OUTSIDE_THE_SITE.to_string()),
    ] {
        let refused = write_batch(
            &ctx,
            vec![
                new_file("site/index.html", "<h1>hi</h1>"),
                new_file(path, "x"),
                new_file("site/about.html", "<h1>about</h1>"),
            ],
        )
        .await;
        assert_eq!(refused.status, 400, "{path}: {}", body(&refused));
        // A batch names the file it stopped at, then says what a write of
        // that file alone would have been told.
        assert_eq!(message(&refused), format!("{path:?}: {sentence}"));

        assert_eq!(files(&ctx).await, BTreeMap::new(), "{path}");
        let status = dev_status(&ctx).await;
        assert_eq!(status["storage"]["blobs"], 0, "{path}: {status}");
        assert_eq!(status["active_generation"], Value::Null, "{path}: {status}");
    }
}

/// A sandbox does not go through what it holds: a file that came with it and
/// that it would not take from anyone now is read and deleted like any other.
#[tokio::test]
async fn a_file_that_came_with_the_sandbox_is_read_and_deleted_but_not_written() {
    let ctx = sandbox(Offer::Pages).await;
    came_with(&ctx, &[("index.html", b"<h1>hi</h1>"), ("app.js", b"1;")]).await;

    let read = post(
        &ctx,
        "/b/dev/api/files/read",
        json!({"path": "site/app.js"}),
    )
    .await;
    assert_eq!(read.status, 200, "{}", body(&read));
    assert_eq!(body(&read)["content"], "1;");

    let refused = replace(&ctx, "site/app.js", "2;").await;
    assert_eq!(refused.status, 400, "{}", body(&refused));
    assert_eq!(message(&refused), not_kept("site/app.js"));

    let sha256 = files(&ctx).await["site/app.js"].clone();
    let deleted = post(
        &ctx,
        "/b/dev/api/files/delete",
        json!({"path": "site/app.js", "expected_sha256": sha256}),
    )
    .await;
    assert_eq!(deleted.status, 200, "{}", body(&deleted));
    assert_eq!(
        files(&ctx).await.into_keys().collect::<Vec<_>>(),
        ["site/index.html"]
    );
}

/// Every call that takes a path answers one outside the site in the same
/// words, not only a write.
#[tokio::test]
async fn a_path_outside_the_site_is_told_so_by_every_call() {
    let ctx = sandbox(Offer::Pages).await;
    for (call, request) in [
        ("read", json!({"path": "index.html"})),
        (
            "delete",
            json!({"path": "index.html", "expected_sha256": "0".repeat(64)}),
        ),
    ] {
        let refused = post(&ctx, &format!("/b/dev/api/files/{call}"), request).await;
        assert_eq!(refused.status, 400, "{call}: {}", body(&refused));
        assert_eq!(message(&refused), OUTSIDE_THE_SITE, "{call}");
    }
}

/// Publishes a site that was in the sandbox's own bundle, on its first start.
async fn came_with(ctx: &TestContext, site: &[(&str, &[u8])]) {
    let manifest = seed::SeedManifest {
        schema_version: seed::SCHEMA_VERSION,
        source_generation: None,
        site: site
            .iter()
            .map(|(path, bytes)| seed_file(path, bytes))
            .collect(),
        blocks: vec![],
        data: None,
        sandbox: None,
    };
    let bundle = site.iter().fold(
        MapFetch::default().with(
            seed::MANIFEST_URL,
            &serde_json::to_vec(&manifest).expect("serialize the manifest"),
        ),
        |bundle, (path, bytes)| bundle.with(&seed::site_url(path), bytes),
    );
    seed::on_boot(ctx, &ctx.dev_shared(), &bundle)
        .await
        .expect("boot")
        .expect("a fresh sandbox takes the site of its bundle");
    activation::converge_on_boot(ctx, &ctx.dev_shared())
        .await
        .expect("the site goes live");
}

/// Whoever brings a site here to change it is not warned about the example that a
/// workspace begins with, but about the first change of it.
#[tokio::test]
async fn the_example_is_nobodys_work() {
    let ctx = sandbox(Offer::Pages).await;
    came_with(&ctx, &[("index.html", b"<h1>Example</h1>")]).await;
    let warns = || async {
        output_html(dev_get(&ctx, "/b/dev/change").await)
            .await
            .contains("data-unpublished=\"true\"")
    };
    assert!(!warns().await);
    // It is saved, and the version with it does not go live.
    ctx.fail_next_storage_put_to("wafer-run/web", "site", "mine.html", "broken");
    let written = write(&ctx, "site/mine.html", "<h1>Mine</h1>").await;
    assert_ne!(written.status, 200, "{}", body(&written));
    assert!(files(&ctx).await.contains_key("site/mine.html"));
    assert!(warns().await);
    let written = write(&ctx, "site/more.html", "<h1>More</h1>").await;
    assert_eq!(written.status, 200, "{}", body(&written));
    assert!(warns().await);
}

// ---------------------------------------------------------------------------
// How much is kept
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pages_stops_at_100_files_and_at_10_mib() {
    // 100 files. Two at once where one has room: neither is written.
    let ctx = sandbox(Offer::Pages).await;
    write_small_files(&ctx, 99).await;
    let refused = write_batch(
        &ctx,
        vec![new_file("site/099.txt", "x"), new_file("site/100.txt", "x")],
    )
    .await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), AT_MOST_100_FILES);
    assert_eq!(files(&ctx).await.len(), 99);
    let written = write(&ctx, "site/099.txt", "x").await;
    assert_eq!(written.status, 200, "{}", body(&written));
    // And with all 100 there, one more.
    let refused = write(&ctx, "site/one-more.txt", "x").await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), AT_MOST_100_FILES);
    let refused = write_batch(
        &ctx,
        vec![
            replacement(&ctx, "site/000.txt", "y").await,
            new_file("site/one-more.txt", "x"),
        ],
    )
    .await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), AT_MOST_100_FILES);
    assert_eq!(files(&ctx).await.len(), 100);
    // A file that is there may still be changed, and one that goes makes room.
    let replaced = replace(&ctx, "site/000.txt", "y").await;
    assert_eq!(replaced.status, 200, "{}", body(&replaced));
    let sha256 = files(&ctx).await["site/001.txt"].clone();
    let deleted = post(
        &ctx,
        "/b/dev/api/files/delete",
        json!({"path": "site/001.txt", "expected_sha256": sha256}),
    )
    .await;
    assert_eq!(deleted.status, 200, "{}", body(&deleted));
    let written = write(&ctx, "site/one-more.txt", "x").await;
    assert_eq!(written.status, 200, "{}", body(&written));

    // 10 MiB, to the byte.
    let ctx = sandbox(Offer::Pages).await;
    fill_to_the_byte(&ctx).await;
    let refused = write(&ctx, "site/one-more.txt", "x").await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), site_too_large(10 * 1024 * 1024 + 1));
    let refused = write_batch(
        &ctx,
        vec![new_file("site/a.txt", "aa"), new_file("site/b.txt", "bbb")],
    )
    .await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), site_too_large(10 * 1024 * 1024 + 5));
    assert_eq!(files(&ctx).await.len(), FILES_IN_A_FULL_SITE);

    // 512 KiB a file, in both kinds of write.
    let too_large = "x".repeat(LARGEST_FILE + 1);
    let ctx = sandbox(Offer::Pages).await;
    let refused = write(&ctx, "site/large.txt", &too_large).await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), file_too_large("site/large.txt"));
    let refused = write_batch(&ctx, vec![new_file("site/large.txt", &too_large)]).await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), file_too_large("site/large.txt"));
    // What is only just too large is measured once it is decoded.
    let picture = json!({
        "path": "site/large.png",
        "content": Base64::encode_string(too_large.as_bytes()),
        "encoding": "base64",
        "expected_sha256": null,
    });
    let refused = post(&ctx, "/b/dev/api/files/write", picture).await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), file_too_large("site/large.png"));
}

#[tokio::test]
async fn a_smaller_file_over_a_full_site_still_fits() {
    let ctx = sandbox(Offer::Pages).await;
    fill_to_the_byte(&ctx).await;

    // As large as what it replaces, and then smaller.
    let same = replace(&ctx, "site/00.txt", &"y".repeat(LARGEST_FILE)).await;
    assert_eq!(same.status, 200, "{}", body(&same));
    let smaller = replace(&ctx, "site/00.txt", &"z".repeat(LARGEST_FILE - 100)).await;
    assert_eq!(smaller.status, 200, "{}", body(&smaller));
    // Which left room for a hundred bytes, whatever was written before.
    let written = write(&ctx, "site/one-more.txt", &"x".repeat(100)).await;
    assert_eq!(written.status, 200, "{}", body(&written));

    // A batch is one change, and is measured by what it leaves: the file that
    // makes room may come after the one that needs it.
    let written = write_batch(
        &ctx,
        vec![
            new_file("site/another.txt", &"x".repeat(1000)),
            replacement(&ctx, "site/01.txt", "y").await,
        ],
    )
    .await;
    assert_eq!(written.status, 200, "{}", body(&written));
}

/// A bundle is read under the general limits, so a sandbox can start with a
/// site larger than what it would let anyone write. Such a site can be made
/// smaller, one file at a time, and in no other way.
#[tokio::test]
async fn a_site_that_came_too_large_can_only_get_smaller() {
    let ctx = sandbox(Offer::Pages).await;
    let large = vec![b'x'; LARGEST_FILE];
    let paths: Vec<String> = (0..FILES_IN_A_FULL_SITE + 2)
        .map(|i| format!("large-{i:02}.txt"))
        .chain((0..100).map(|i| format!("small-{i:03}.txt")))
        .collect();
    let site: Vec<(&str, &[u8])> = paths
        .iter()
        .map(|path| match path.starts_with("large") {
            true => (path.as_str(), large.as_slice()),
            false => (path.as_str(), b"x".as_slice()),
        })
        .collect();
    came_with(&ctx, &site).await;
    let held = (LARGEST_FILE * (FILES_IN_A_FULL_SITE + 2) + 100) as u64;

    let refused = write(&ctx, "site/one-more.txt", "x").await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), AT_MOST_100_FILES);
    let refused = replace(&ctx, "site/small-000.txt", "xy").await;
    assert_eq!(refused.status, 413, "{}", body(&refused));
    assert_eq!(message(&refused), site_too_large(held + 1));

    let smaller = replace(&ctx, "site/large-00.txt", "x").await;
    assert_eq!(smaller.status, 200, "{}", body(&smaller));
    let same = replace(&ctx, "site/small-000.txt", "y").await;
    assert_eq!(same.status, 200, "{}", body(&same));
}

/// A sandbox takes as many blocks from its own bundle as it offers, and a
/// sandbox of pages offers none: it has nothing to change or remove one with.
/// A bundle with one more is refused before anything it names is fetched, so
/// this origin serves the manifest alone.
#[tokio::test]
async fn a_bundle_with_more_blocks_than_the_sandbox_offers_is_refused() {
    for (offer, blocks, refusal) in [
        (
            Offer::Pages,
            1,
            "the seed bundle carries 1 block; the limit is 0",
        ),
        (
            Offer::Everything,
            17,
            "the seed bundle carries 17 blocks; the limit is 16",
        ),
    ] {
        let ctx = sandbox(offer).await;
        let manifest = seed::SeedManifest {
            schema_version: seed::SCHEMA_VERSION,
            source_generation: None,
            site: vec![],
            blocks: (0..blocks)
                .map(|n| bundled_block(&format!("block{n}")))
                .collect(),
            data: None,
            sandbox: None,
        };
        let origin = MapFetch::default().with(
            seed::MANIFEST_URL,
            &serde_json::to_vec(&manifest).expect("serialize the manifest"),
        );

        let refused = seed::on_boot(&ctx, &ctx.dev_shared(), &origin)
            .await
            .expect_err("one block too many");
        assert_eq!(refused, refusal);
        // And it is said where the sandbox is looked at.
        assert_eq!(dev_status(&ctx).await["seed_error"], refusal);
    }
}

/// A block as a bundle names it.
fn bundled_block(name: &str) -> seed::SeedBlock {
    seed::SeedBlock {
        spec: DynamicBlockSpec {
            name: format!("site/{name}"),
            artifact_sha256: blobs::sha256_hex(name.as_bytes()),
            routes: vec![DynamicRoute {
                prefix: format!("/b/{name}/"),
                access: RouteAccessKind::Public,
            }],
            capabilities: wafer_block::BlockCapabilities::none(),
            wafer_guest_version: 0,
        },
        sources: vec![],
    }
}

// ---------------------------------------------------------------------------
// What is served
// ---------------------------------------------------------------------------

/// The calls that make, build and remove a backend block, in the order an
/// agent makes them, and the two files only a compile fetches.
async fn calls_about_blocks(ctx: &TestContext) -> Vec<(&'static str, HttpResponseParts)> {
    let create = json!({"name": "hello", "template": "hello"});
    let stage = json!({
        "block_name": "hello",
        "artifact_base64": Base64::encode_string(b"\0asm\x01\0\0\0"),
        "compiler_version": "test",
        "diagnostics": [],
    });
    vec![
        ("create", post(ctx, "/b/dev/api/blocks", create).await),
        ("stage", post(ctx, "/b/dev/api/builds/stage", stage).await),
        (
            "remove",
            post(ctx, "/b/dev/api/blocks/hello/remove", json!({})).await,
        ),
        ("guest SDK", get(ctx, "/b/dev/api/guest").await),
        (
            "compiler adapter",
            get(ctx, "/b/dev/static/compiler-adapter.js").await,
        ),
    ]
}

/// To someone who asks a sandbox of pages for them, the routes about blocks
/// do not exist: the answer is the one to an address nobody ever served.
#[tokio::test]
async fn pages_serves_no_block_route() {
    let ctx = sandbox(Offer::Pages).await;
    let unknown = get(&ctx, "/b/dev/api/no-such-endpoint").await;
    assert_eq!(unknown.status, 404);
    assert_eq!(message(&unknown), "endpoint not found");

    for (call, answer) in calls_about_blocks(&ctx).await {
        assert_eq!(answer.status, 404, "{call}: {}", body(&answer));
        assert_eq!(body(&answer), body(&unknown), "{call}");
        assert_eq!(answer.headers, unknown.headers, "{call}");
    }
    assert_eq!(files(&ctx).await, BTreeMap::new());
}

/// Every call a sandbox of pages refuses, on a sandbox that offers everything.
#[tokio::test]
async fn everything_serves_and_keeps_what_it_did() {
    let control = FakeControl::new();
    control.set_validated_info(hello_info("site/hello"));
    let ctx = TestContext::with_admin()
        .await
        .with_dev_added_offering(control, Offer::Everything)
        .await;

    for (call, answer) in calls_about_blocks(&ctx).await {
        assert_eq!(answer.status, 200, "{call}: {}", body(&answer));
        if call == "stage" {
            assert_eq!(body(&answer)["success"], true, "{}", body(&answer));
        }
    }

    for path in NOT_KEPT {
        let written = write(&ctx, path, "x").await;
        assert_eq!(written.status, 200, "{path}: {}", body(&written));
    }
    let written = write(&ctx, "blocks/other/src/lib.rs", "// other").await;
    assert_eq!(written.status, 200, "{}", body(&written));
    // A path in neither area is told of both.
    let refused = write(&ctx, "index.html", "x").await;
    assert_eq!(refused.status, 400, "{}", body(&refused));
    assert_eq!(
        message(&refused),
        "path must name a file under `site/` or `blocks/<name>/`"
    );

    write_small_files(&ctx, 101).await;
    let content = "x".repeat(LARGEST_FILE);
    let larger_than_pages = (0..=FILES_IN_A_FULL_SITE)
        .map(|i| new_file(&format!("site/large/{i:02}.txt"), &content))
        .collect();
    let written = write_batch(&ctx, larger_than_pages).await;
    assert_eq!(written.status, 200, "{}", body(&written));
}

/// `info().endpoints` is what `/openapi.json` lists and what the router reads
/// a route's access from. What a sandbox declares there and what it answers
/// are one set, whatever it offers.
#[tokio::test]
async fn a_sandbox_declares_the_endpoints_that_answer_and_no_other() {
    for (offer, not_served) in [(Offer::Everything, 21), (Offer::Pages, 5)] {
        let ctx = sandbox(offer).await;
        let declared: Vec<(&str, String)> = ctx
            .registered_blocks()
            .iter()
            .find(|block| block.name == BLOCK_NAME)
            .expect("the block is registered")
            .endpoints
            .iter()
            .map(|endpoint| (action_for_method(endpoint.method), endpoint.path.clone()))
            .collect();

        let mut answered = Vec::new();
        for route in ROUTES {
            let action = action_for_method(route.method);
            let path = route
                .template
                .replace("{id}", "no-such-id")
                .replace("{name}", "no-such-name");
            let answer = collect_http_response(
                ctx.dispatch_resolved_json(admin_msg(action, &path), &json!({}))
                    .await,
            )
            .await;
            let unknown = answer.status == 404 && message(&answer) == "endpoint not found";
            if !unknown {
                answered.push((action, route.template.to_string()));
            }
        }

        assert_eq!(declared, answered, "{offer:?}");
        assert_eq!(declared.len(), ROUTES.len() - not_served, "{offer:?}");
    }
}

// ---------------------------------------------------------------------------
// The tools
// ---------------------------------------------------------------------------

/// What an agent is offered in a sandbox of pages, from `tools.json`.
const PAGES_TOOLS: [&str; 13] = [
    "dev_delete_file",
    "dev_export_manifest",
    "dev_get_generation",
    "dev_list_files",
    "dev_list_generations",
    "dev_read_file",
    "dev_read_reference",
    "dev_rollback",
    "dev_status",
    "dev_write_file",
    "dev_write_files",
    "site_places",
    "site_read_messages",
];

/// `tools.json` of a sandbox that offers `offer`, with the shop's block and
/// the contact form's registered beside it as every sandbox has them.
async fn tools(offer: Offer) -> Value {
    let ctx = TestContext::with_products()
        .await
        .with_contact_added()
        .await
        .with_dev_added_offering(FakeControl::new(), offer)
        .await;
    output_json(dev_get(&ctx, "/b/dev/api/tools.json").await).await
}

/// The `name` of every entry of a list, sorted.
fn names(list: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = list
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|entry| entry["name"].as_str().expect("name"))
        .collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn the_tools_follow_the_offer() {
    let everything = tools(Offer::Everything).await;
    // The places are about a site of pages.
    let mut selected: Vec<&str> = SELECTIONS
        .iter()
        .map(|(.., name, _)| *name)
        .filter(|name| *name != "site_places")
        .collect();
    selected.sort_unstable();
    assert_eq!(names(&everything["tools"]), selected);
    // Those the page carries out itself. It has words of its own for them.
    assert_eq!(
        everything["page_tools"],
        json!([{"name": "dev_compile_block"}, {"name": "dev_export"}])
    );

    let pages = tools(Offer::Pages).await;
    assert_eq!(names(&pages["tools"]), PAGES_TOOLS);
    assert_eq!(names(&pages["page_tools"]), ["dev_export"]);

    // `tests/dev_tools_manifest.rs` pins the other document whole.
    let rendered = serde_json::to_string_pretty(&pages).unwrap() + "\n";
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/snapshots/dev.tools.pages.json"
    );
    if std::env::var_os("UPDATE_DEV_TOOLS_SNAPSHOT").is_some() {
        std::fs::write(path, &rendered).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!("missing snapshot {path}: {e} — run with UPDATE_DEV_TOOLS_SNAPSHOT=1 once, then read it")
    });
    assert_eq!(
        rendered, expected,
        "tools.json of a sandbox of pages changed — every changed line is a decision; regenerate \
         deliberately with UPDATE_DEV_TOOLS_SNAPSHOT=1"
    );
}

/// What an answer has as a field or as the cause of a generation, and is no
/// tool.
const NO_TOOLS: [&str; 5] = [
    "site_bytes",
    "site_delete",
    "site_files",
    "site_markdown",
    "site_write",
];

/// Every word in `text` that is the name of a tool, or looks like one.
fn tool_names_in(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| {
            ["dev_", "shop_", "site_"]
                .iter()
                .any(|prefix| word.starts_with(prefix))
        })
        .filter(|word| !NO_TOOLS.contains(word))
        .map(str::to_string)
        .collect()
}

/// An agent does what it reads. Nothing a sandbox of pages tells it — the
/// tools, every field of what they take and answer, the guide, the page it
/// works on — may send it to a tool that is not there, and what a tool says of
/// itself is about a site and not about blocks, a compiler or a shop.
#[tokio::test]
async fn nothing_a_sandbox_of_pages_says_leads_to_what_it_does_not_offer() {
    let doc = tools(Offer::Pages).await;
    let offered: BTreeSet<String> = names(&doc["tools"])
        .into_iter()
        .chain(names(&doc["page_tools"]))
        .map(str::to_string)
        .collect();

    let reference = reference(Offer::Pages).await;
    let guide = reference["markdown"].as_str().expect("markdown");
    let page = page(Offer::Pages).await;
    for text in [&doc.to_string(), guide, &page] {
        let named = tool_names_in(text);
        assert!(!named.is_empty());
        assert_eq!(named.difference(&offered).collect::<Vec<_>>(), [""; 0]);
    }

    // The page says it to a person first, who knows none of these words. The
    // sandbox's own name is in an address.
    let words = regex::Regex::new("<[^>]*>")
        .expect("a pattern")
        .replace_all(&page, " ")
        .to_lowercase();
    for elsewhere in [
        "block",
        "compile",
        "rust",
        "shop",
        "webmcp.js",
        "generation",
    ] {
        assert!(!words.contains(elsewhere), "{elsewhere}: {words}");
    }

    let entries = [&doc["tools"], &doc["page_tools"]]
        .into_iter()
        .flat_map(|list| list.as_array().expect("a list"));
    for tool in entries {
        let words = tool["description"].as_str().expect("description");
        for elsewhere in [
            "block", "compile", "rust", "wasm", "shop", "product", "password",
        ] {
            assert!(
                !words.to_lowercase().contains(elsewhere),
                "{}: {words}",
                tool["name"]
            );
        }
    }
}

/// The workspace page of a sandbox that came with a site and a suggestion.
async fn page(offer: Offer) -> String {
    let ctx = sandbox(offer).await;
    repo::seed_info::write(
        &ctx,
        &repo::seed_info::SeedInfo {
            template: "bakery".into(),
            suggested_prompt: "Make it mine.".into(),
            guide_markdown: "# Your example site".into(),
            llms_text: None,
        },
    )
    .await
    .expect("write what the seed says");
    String::from_utf8(get(&ctx, "/b/dev").await.body).expect("text")
}

/// `html` as somebody sees it: without tags and styles, and without addresses
/// and the names of tools, which stay what they are.
fn seen(html: &str) -> String {
    [
        r"(?s)<(script|style)\b.*?</(script|style)>",
        "<[^>]*>",
        r"https?://\S+",
        r"/b/\S*",
    ]
    .iter()
    .fold(html.to_string(), |text, pattern| {
        regex::Regex::new(pattern)
            .expect("a pattern")
            .replace_all(&text, " ")
            .into_owned()
    })
}

/// Whoever builds a site of pages is on a page where they build their site.
/// What that is called in the code and in addresses is nothing to them.
#[tokio::test]
async fn nothing_a_person_reads_says_sandbox_or_dev() {
    const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/pages-sandbox/");
    let example = |file: &str| {
        std::fs::read_to_string(format!("{EXAMPLE}{file}"))
            .unwrap_or_else(|e| panic!("{file}: {e}"))
    };
    let told: Value = serde_json::from_str(&example("seeds/bakery/sandbox.json")).expect("JSON");

    let mut ctx = with_a_form().await;
    let mut texts = vec![("the workspace".to_string(), page(Offer::Pages).await)];
    for path in [
        "/b/dev/online",
        "/b/dev/open",
        "/b/dev/change",
        "/b/dev/messages",
        "/b/dev/enter",
    ] {
        texts.push((
            path.to_string(),
            output_html(dev_get(&ctx, path).await).await,
        ));
    }
    for (key, value) in [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, "owner@example.com"),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, "a-password"),
    ] {
        ctx.set_config(key, value);
    }
    let entry = output_html(dev_get(&ctx, "/b/dev/enter").await).await;
    // What its script says when that password opens nothing any more.
    let refused = entry
        .split_once("data-refused=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(sentence, _)| sentence.to_string())
        .expect("the sentence is on the page");
    texts.push(("the refused password".into(), refused));
    texts.push(("the entry that signs in".into(), entry));
    let zip: BTreeMap<_, _> = archive(get(&ctx, "/b/dev/api/export").await.body)
        .into_iter()
        .collect();
    let readme = String::from_utf8(zip["README.txt"].clone()).expect("text");
    texts.push(("README.txt".into(), readme));
    for file in ["boot-about.html", "boot-notice.html"] {
        texts.push((file.to_string(), example(file)));
    }
    for key in ["title", "suggested_prompt"] {
        texts.push((key.to_string(), told[key].as_str().expect(key).to_string()));
    }
    // The words that the scripts of these pages write are in their code.
    let bar = assets::bar_js();
    let markup = bar
        .split_once("root.innerHTML = `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .expect("the bar's markup")
        .0;
    texts.push(("the bar".into(), markup.to_string()));
    let named = regex::Regex::new(r"(?i)sandbox|\bdev\b").expect("a pattern");
    for (what, text) in texts {
        let text = seen(&text);
        assert!(!text.trim().is_empty(), "{what}");
        assert!(!named.is_match(&text), "{what}: {text}");
    }

    let online = [
        "online.js",
        "address.js",
        "handover.js",
        "change.js",
        "replace.js",
    ]
    .map(|script| {
        let (source, _) = assets::module(&format!("/b/dev/static/{script}")).expect(script);
        source
    });
    for script in online
        .into_iter()
        .chain([assets::messages_js(), assets::open_js()])
    {
        let words = without_comments(script).to_lowercase();
        assert!(!words.contains("sandbox"), "{words}");
    }
}

/// The lines of `script` that are not comments.
fn without_comments(script: &str) -> String {
    script
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            !["//", "/*", "*"]
                .iter()
                .any(|start| line.starts_with(start))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An assistant repeats the words it reads. Those of the fields of a request
/// or an answer are for every offer.
#[tokio::test]
async fn nothing_an_assistant_is_told_calls_the_workspace_a_sandbox() {
    let doc = tools(Offer::Pages).await;
    let descriptions = [&doc["tools"], &doc["page_tools"]]
        .into_iter()
        .flat_map(|list| list.as_array().expect("a list"))
        .map(|tool| tool["description"].as_str().expect("description"));
    let seeds = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/pages-sandbox/seeds/"
    );
    let [preamble, guide] = ["llms-preamble.md", "bakery/guide.md"]
        .map(|file| std::fs::read_to_string(format!("{seeds}{file}")).expect(file));
    let texts = descriptions.chain([scaffold::PAGES_REFERENCE, &preamble, &guide]);
    for text in texts {
        assert!(!seen(text).to_lowercase().contains("sandbox"), "{text}");
        // Nobody but this browser sees the site: that is not live.
        assert!(!text.contains("live at"), "{text}");
    }
}

/// Whoever is refused something reads what helps, in the same answer.
#[tokio::test]
async fn every_refusal_names_a_way_on() {
    let ctx = sandbox(Offer::Pages).await;
    fill_to_the_byte(&ctx).await;
    let mut refusals = Vec::new();
    for path in NOT_KEPT
        .into_iter()
        .chain(NOT_THE_SITES.map(|(path, _)| path))
        .chain(["site/one-more.txt"])
    {
        refusals.push(write(&ctx, path, "x").await);
    }
    refusals.push(write(&ctx, "site/large.txt", &"x".repeat(LARGEST_FILE + 1)).await);
    let ctx = sandbox(Offer::Pages).await;
    write_small_files(&ctx, 100).await;
    refusals.push(write(&ctx, "site/one-more.txt", "x").await);

    const WAYS: [&str; 6] = [
        "`dev_read_reference` says",
        "Give its name with it",
        "https://build-bootstrap.impresspress.org",
        "Leave out or delete",
        "Make its pictures smaller",
        "Make it smaller first",
    ];
    let offered: BTreeSet<String> = PAGES_TOOLS.map(str::to_string).into();
    for refused in refusals {
        assert!([400, 413].contains(&refused.status), "{}", body(&refused));
        let said = message(&refused);
        assert!(WAYS.iter().any(|way| said.contains(way)), "{said}");
        assert!(tool_names_in(&said).is_subset(&offered), "{said}");
    }
}

// ---------------------------------------------------------------------------
// Status and guide
// ---------------------------------------------------------------------------

#[tokio::test]
async fn status_names_the_offer_and_its_limits() {
    let status = dev_status(&sandbox(Offer::Pages).await).await;
    assert_eq!(status["offer"], "pages");
    assert_eq!(
        status["limits"],
        json!({"files": 100, "file_bytes": 524_288, "site_bytes": 10_485_760})
    );

    let status = dev_status(&sandbox(Offer::Everything).await).await;
    assert_eq!(status["offer"], "everything");
    assert_eq!(
        status["limits"],
        json!({"files": 2000, "file_bytes": 524_288, "site_bytes": null})
    );
}

async fn reference(offer: Offer) -> Value {
    body(&get(&sandbox(offer).await, "/b/dev/api/reference").await)
}

#[tokio::test]
async fn the_reference_of_a_pages_sandbox_is_about_pages() {
    let reference_of_pages = reference(Offer::Pages).await;
    let guide = reference_of_pages["markdown"].as_str().expect("markdown");

    // What is kept, as the rules themselves have it.
    for extension in pages_site::EXTENSIONS {
        assert!(guide.contains(&format!("`.{extension}`")), ".{extension}");
    }
    for limit in [
        format!("{} files", SITE.max_files),
        format!("{} MB", SITE.max_site_bytes / (1024 * 1024)),
        format!("{} KB", SITE.max_file_bytes / 1024),
    ] {
        assert!(guide.contains(&limit), "{limit}");
    }

    // The contact form: the two lines a page needs, whole, and the names a
    // stylesheet can reach its parts by.
    for line in [
        "<impresspress-contact-form><a href=\"/b/contact/form\">Send us a message</a></impresspress-contact-form>",
        "<script src=\"/b/contact/form.js\" defer></script>",
    ] {
        assert!(guide.lines().any(|l| l.trim() == line), "{line}");
    }
    for part in ["form", "label", "field", "button", "status"] {
        assert!(guide.contains(&format!("`{part}`")), "{part}");
    }

    for said in [
        // The one script there is, and what is data and not a script.
        "scripts of your own",
        "application/ld+json",
        // What is not here at all.
        "Backend blocks",
        "shop",
        // Where everything a page shows has to come from.
        "from the site itself",
        // Where a write is to be seen, and what it has to come with.
        "shows at `/` at once",
        "`expected_sha256`",
        // Said before a shop is begun.
        "Made there, they cannot go online yet",
    ] {
        assert!(guide.contains(said), "{said}");
    }
    // And nothing of the other guide.
    for block_word in ["wafer_guest", "cargo", "Cargo.toml", "lib.rs", "wasm32"] {
        assert!(!guide.contains(block_word), "{block_word}");
    }

    let everything = reference(Offer::Everything).await;
    assert_eq!(everything["markdown"], scaffold::reference_markdown());
}

/// The address of the download says of a shop's what the download's own
/// read-me says.
#[test]
fn the_export_address_says_that_nothing_a_visitor_sends_arrives() {
    let dev = DevBlock::new(fake_shared(FakeControl::new(), Offer::Everything)).info();
    let export = dev
        .endpoints
        .iter()
        .find(|e| e.path == "/b/dev/api/export")
        .expect("the export's address");
    assert!(
        export
            .description
            .contains("no order or message reaches the owner"),
        "{}",
        export.description
    );
}

/// The guide sends a page to addresses outside the site: those of the contact
/// form. Each has to be one that a built-in block has for every visitor.
#[tokio::test]
async fn every_address_the_guide_names_is_one_for_visitors() {
    let reference = reference(Offer::Pages).await;
    let guide = reference["markdown"].as_str().expect("markdown");
    let named: BTreeSet<&str> = guide
        .split(|c: char| c.is_whitespace() || "\"'`()<>".contains(c))
        .filter(|word| word.starts_with("/b/"))
        .collect();
    assert!(!named.is_empty(), "the guide names the contact form's");

    let blocks = all_block_infos();
    for address in named {
        let for_visitors = blocks.iter().flat_map(|block| &block.endpoints).any(|e| {
            e.path == address && e.method == HttpMethod::Get && e.auth == AuthLevel::Public
        });
        assert!(for_visitors, "no built-in block has {address} for visitors");
    }
}

// ---------------------------------------------------------------------------
// The download
// ---------------------------------------------------------------------------

/// What the read-me of a downloaded site of pages says.
const README: &str = "\
Your site's pages

These are the files of your site as they were when you downloaded them. Open index.html in a browser to look at them.

To put it online at a web host: open the host's file manager or an FTP program, and upload everything in this folder into the folder for your website. It is often called public_html, htdocs or www. Leave out README.txt and impresspress-site.json; they are for you.
";

/// What a downloaded site of pages says about itself, with a read-me of ours
/// or without.
fn about(readme: bool) -> Vec<u8> {
    format!(
        "{{\n  \"format\": 1,\n  \"pages\": \"\",\n  \"readme\": {readme},\n  \"address\": \
         null,\n  \"version\": null,\n  \"published_at\": null\n}}"
    )
    .into_bytes()
}

#[tokio::test]
async fn a_pages_download_is_the_sites_own_files() {
    let ctx = sandbox(Offer::Pages).await;
    let nothing = get(&ctx, "/b/dev/api/export").await;
    assert_eq!(nothing.status, 400, "{}", body(&nothing));

    let written = write_batch(
        &ctx,
        vec![
            new_file("site/index.html", "<h1>hi</h1>"),
            new_file("site/css/style.css", "h1{}"),
            json!({
                "path": "site/images/hut.png",
                "content": Base64::encode_string(&[0x89, b'P', b'N', b'G', 0xff]),
                "encoding": "base64",
                "expected_sha256": null,
            }),
        ],
    )
    .await;
    let generation = body(&written)["generation"]["id"]
        .as_str()
        .expect("a site write publishes")
        .to_string();

    let download = get(&ctx, "/b/dev/api/export").await;
    assert_eq!(download.status, 200);
    assert_eq!(header(&download, "Content-Type"), Some("application/zip"));
    assert_eq!(
        header(&download, "Content-Disposition"),
        Some(
            format!(
                "attachment; filename=\"impresspress-site-{}.zip\"",
                &generation[..8]
            )
            .as_str()
        )
    );
    let mut files = archive(download.body);
    files.sort();
    let expected: Vec<(String, Vec<u8>)> = [
        ("README.txt", README.as_bytes()),
        ("css/style.css", b"h1{}"),
        ("images/hut.png", &[0x89, b'P', b'N', b'G', 0xff]),
        ("impresspress-site.json", &about(true)),
        ("index.html", b"<h1>hi</h1>"),
    ]
    .map(|(name, content)| (name.to_string(), content.to_vec()))
    .to_vec();
    assert_eq!(files, expected);

    // The preview lists exactly that, and claims nothing else.
    let mut manifest = body(&get(&ctx, "/b/dev/api/export/manifest").await);
    manifest["files"]
        .as_array_mut()
        .expect("files")
        .sort_by_key(|file| file["path"].as_str().map(str::to_string));
    let sizes: Vec<Value> = expected
        .iter()
        .map(|(path, content)| json!({"path": path, "bytes": content.len()}))
        .collect();
    let total: usize = expected.iter().map(|(_, content)| content.len()).sum();
    assert_eq!(
        manifest,
        json!({
            "generation_id": generation,
            "files": sizes,
            "total_bytes": total,
            "shell_files": 0,
            "site_files": 3,
            "blocks": 0,
            "tables": {},
        })
    );
}

/// The read-me is ours, the rest of the folder is not: where the site has
/// something of that name, that is what is downloaded. Compared without
/// regard to case, because `Readme.txt` and `README.txt` are one file on most
/// people's computers.
#[tokio::test]
async fn a_read_me_of_the_sites_own_is_the_one_that_is_downloaded() {
    for own in ["README.txt", "readme.TXT", "Readme.txt/notes.html"] {
        let ctx = sandbox(Offer::Pages).await;
        let written = write(&ctx, &format!("site/{own}"), "mine").await;
        assert_eq!(written.status, 200, "{own}: {}", body(&written));
        let files = archive(get(&ctx, "/b/dev/api/export").await.body);
        let expected = [
            ("impresspress-site.json", about(false)),
            (own, b"mine".to_vec()),
        ];
        assert_eq!(
            files,
            expected.map(|(name, content)| (name.to_string(), content))
        );
    }
    // One further down is another file.
    let ctx = sandbox(Offer::Pages).await;
    let written = write(&ctx, "site/notes/README.txt", "mine").await;
    assert_eq!(written.status, 200, "{}", body(&written));
    let names: BTreeSet<String> = archive(get(&ctx, "/b/dev/api/export").await.body)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(
            ["README.txt", "impresspress-site.json", "notes/README.txt"].map(str::to_string)
        )
    );
}

/// The pages of a site with the contact form on one of them.
const FORM: &str = "<impresspress-contact-form><a href=\"/b/contact/form\">Write to \
                    us</a></impresspress-contact-form>";
const FORM_SCRIPT: &str = "<script src=\"/b/contact/form.js\" defer></script>";

fn site_with_a_form() -> Vec<(&'static str, String)> {
    vec![
        (
            "contact.html",
            format!("<h1>\u{e9}</h1>\r\n{FORM}\n{FORM_SCRIPT}\n"),
        ),
        (
            "index.html",
            "<a href=\"contact.html\">Contact</a>".to_string(),
        ),
        ("notes.txt", FORM.to_string()),
    ]
}

async fn with_a_form() -> TestContext {
    let ctx = sandbox(Offer::Pages).await;
    let files = site_with_a_form();
    let files = files
        .iter()
        .map(|(path, content)| new_file(&format!("site/{path}"), content));
    let written = write_batch(&ctx, files.collect()).await;
    assert_eq!(written.status, 200, "{}", body(&written));
    ctx
}

#[tokio::test]
async fn the_download_has_the_choice_for_the_form() {
    const MAIL: &str = "<a href=\"mailto:hello@bakery.example\">Write to us: \
                        hello@bakery.example</a>";
    let ctx = with_a_form().await;
    for (choice, form, script, said) in [
        (
            json!({"form": "keep"}),
            FORM,
            FORM_SCRIPT,
            "The contact form works only with ImpressPress behind the site.",
        ),
        (
            json!({"form": "leave_out"}),
            "",
            "",
            "The contact form was left out.",
        ),
        (
            json!({"form": "mail", "mail": " hello@bakery.example "}),
            MAIL,
            "",
            "The contact form was replaced by a link for e-mail.",
        ),
    ] {
        let download = post(&ctx, "/b/dev/api/export", choice.clone()).await;
        assert_eq!(download.status, 200, "{choice}: {}", body(&download));
        assert_eq!(header(&download, "Content-Type"), Some("application/zip"));
        assert_eq!(header(&download, "Cache-Control"), Some("no-store"));

        let mut expected = vec![
            ("README.txt", format!("{README}\n{said}\n").into_bytes()),
            ("impresspress-site.json", about(true)),
        ];
        // The other files stay, also one that only looks like a page.
        expected.extend(site_with_a_form().into_iter().map(|(path, content)| {
            let changed = match path {
                "contact.html" => content.replace(FORM, form).replace(FORM_SCRIPT, script),
                _ => content,
            };
            (path, changed.into_bytes())
        }));
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(name, content)| (name.to_string(), content))
            .collect();
        assert_eq!(archive(download.body), expected, "{choice}");
    }

    // Nothing is chosen for somebody who chose nothing.
    let kept = archive(get(&ctx, "/b/dev/api/export").await.body);
    let chosen = post(&ctx, "/b/dev/api/export", json!({"form": "keep"})).await;
    assert_eq!(kept, archive(chosen.body));
    for wrong in [json!({}), json!({"form": "other"})] {
        let refused = post(&ctx, "/b/dev/api/export", wrong).await;
        assert_eq!(refused.status, 400, "{}", body(&refused));
    }
    // No address, and one that would be more than an address.
    const NONE: &str = "This is not an e-mail address.";
    const NO_LINK: &str = "This address cannot be used in a link. Check it, or use another one.";
    for (mail, message) in [
        (json!(null), NONE),
        (json!("hello"), NONE),
        (json!("a@b.c?bcc=x"), NO_LINK),
    ] {
        let wrong = json!({"form": "mail", "mail": mail});
        let refused = post(&ctx, "/b/dev/api/export", wrong).await;
        assert_eq!(refused.status, 400, "{}", body(&refused));
        assert_eq!(
            body(&refused),
            json!({"error": "InvalidArgument", "message": message})
        );
    }
}

/// The site it came from is not online, so the zip claims no version. A site
/// that opens it asks before it replaces anything.
#[tokio::test]
async fn a_download_says_what_it_is() {
    let files = archive(get(&with_a_form().await, "/b/dev/api/export").await.body);
    let (_, content) = files
        .iter()
        .find(|(name, _)| name == "impresspress-site.json")
        .expect("it is there");
    assert_eq!(
        serde_json::from_slice::<Value>(content).expect("JSON"),
        json!({
            "format": 1, "pages": "", "readme": true, "address": null, "version": null,
            "published_at": null,
        })
    );
}

/// No site that is online holds a file of that name. A sandbox can have come
/// with one, and what the zip says about itself is ours.
#[tokio::test]
async fn a_file_of_the_sites_own_name_is_handled_as_the_live_sites_download_does() {
    let ctx = sandbox(Offer::Pages).await;
    let site: [(&str, &[u8]); 2] = [
        ("impresspress-site.json", b"{\"format\":7}"),
        ("README.txt", b"mine"),
    ];
    came_with(&ctx, &site).await;
    let files = archive(get(&ctx, "/b/dev/api/export").await.body);
    let expected = [
        ("impresspress-site.json", about(false)),
        ("README.txt", b"mine".to_vec()),
    ];
    assert_eq!(
        files,
        expected.map(|(name, content)| (name.to_string(), content))
    );
}

#[tokio::test]
async fn the_pages_with_the_form_are_named() {
    let ctx = sandbox(Offer::Pages).await;
    let link = "<a href=\"/b/contact/form\">Write to us</a>";
    let site = [
        (
            "site/about.HTM",
            format!("{link}{FORM}{FORM_SCRIPT}").into_bytes(),
        ),
        (
            "site/contact.html",
            format!("{FORM}{FORM_SCRIPT}").into_bytes(),
        ),
        ("site/index.html", b"<h1>hi</h1>".to_vec()),
        // Not UTF-8, so they are left as they are.
        ("site/old.html", [link.as_bytes(), b"\xe9"].concat()),
        ("site/older.html", [FORM.as_bytes(), b"\xe9"].concat()),
        ("site/text.txt", FORM.as_bytes().to_vec()),
    ]
    .map(|(path, bytes)| {
        json!({
            "path": path,
            "content": Base64::encode_string(&bytes),
            "encoding": "base64",
            "expected_sha256": null,
        })
    });
    let nothing = get(&ctx, "/b/dev/api/export/form").await;
    assert_eq!(nothing.status, 400, "{}", body(&nothing));
    let written = write_batch(&ctx, site.to_vec()).await;
    assert_eq!(written.status, 200, "{}", body(&written));

    let form = get(&ctx, "/b/dev/api/export/form").await;
    assert_eq!(
        body(&form),
        json!({
            "pages": ["about.HTM", "contact.html"],
            "stays": ["older.html"],
            "look_at": ["about.HTM", "old.html"],
        })
    );
    let left_out = post(&ctx, "/b/dev/api/export", json!({"form": "leave_out"})).await;
    let files: BTreeMap<_, _> = archive(left_out.body).into_iter().collect();
    assert_eq!(files["about.HTM"], link.as_bytes());
    assert_eq!(files["old.html"], [link.as_bytes(), b"\xe9"].concat());
    assert_eq!(files["older.html"], [FORM.as_bytes(), b"\xe9"].concat());
    let readme = String::from_utf8(files["README.txt"].clone()).expect("text");
    assert!(
        readme.contains("The contact form is still in older.html, because its end is missing"),
        "{readme}"
    );
}

/// A form whose end is missing cannot be replaced, and nobody is told it was.
#[tokio::test]
async fn a_form_that_stays_is_named() {
    let ctx = with_a_form().await;
    let open = "<impresspress-contact-form><a href=\"/b/contact/form\">Write</a>";
    let written = write_batch(&ctx, vec![new_file("site/open.html", open)]).await;
    assert_eq!(written.status, 200, "{}", body(&written));
    let form = get(&ctx, "/b/dev/api/export/form").await;
    assert_eq!(
        body(&form),
        json!({"pages": ["contact.html"], "stays": ["open.html"], "look_at": []})
    );

    let readme_of = |zip: Vec<u8>| -> String {
        let files: BTreeMap<_, _> = archive(zip).into_iter().collect();
        assert_eq!(files["open.html"], open.as_bytes());
        String::from_utf8(files["README.txt"].clone()).expect("text")
    };
    let stays = "The contact form is still in open.html, because its end is missing \
                 there or the page is not saved as UTF-8.\n\nThe contact form works only with ImpressPress behind the site.\n";
    let left_out = post(&ctx, "/b/dev/api/export", json!({"form": "leave_out"})).await;
    assert_eq!(
        readme_of(left_out.body),
        format!("{README}\nThe contact form was left out.\n\n{stays}")
    );

    // With no other form, none was replaced.
    let without = write_batch(
        &ctx,
        vec![json!({
            "path": "site/contact.html",
            "content": "<h1>hi</h1>",
            "expected_sha256": blobs::sha256_hex(site_with_a_form()[0].1.as_bytes()),
        })],
    )
    .await;
    assert_eq!(without.status, 200, "{}", body(&without));
    let mail = json!({"form": "mail", "mail": "a@b.example"});
    let mail = post(&ctx, "/b/dev/api/export", mail).await;
    assert_eq!(readme_of(mail.body), format!("{README}\n{stays}"));
}

/// A download that runs has the contact form's program with it. Its zip and
/// its tools are pinned in `dev_export.rs` and `dev_tools_manifest.rs`.
#[tokio::test]
async fn the_whole_program_has_no_choice() {
    let ctx = sandbox(Offer::Everything).await;
    let unknown = get(&ctx, "/b/dev/api/no-such-endpoint").await;
    for answer in [
        get(&ctx, "/b/dev/api/export/form").await,
        post(&ctx, "/b/dev/api/export", json!({"form": "leave_out"})).await,
    ] {
        assert_eq!(answer.status, 404);
        assert_eq!(body(&answer), body(&unknown));
    }
    let page = page(Offer::Everything).await;
    assert!(!page.contains("dev-form-choice"), "{page}");
}

/// Where a site goes online is about a site of pages. A sandbox of those has
/// the page, its script and the answer for an agent; the whole program none of
/// them, nor the tool or their settings.
#[tokio::test]
async fn the_whole_program_offers_no_places() {
    let everything = sandbox(Offer::Everything).await;
    let pages = sandbox(Offer::Pages).await;
    let unknown = get(&everything, "/b/dev/api/no-such-endpoint").await;
    for path in [
        "/b/dev/online",
        "/b/dev/static/online.js",
        "/b/dev/static/address.js",
        "/b/dev/static/handover.js",
        "/b/dev/static/unzip.js",
        "/b/dev/open",
        "/b/dev/static/open.js",
        "/b/dev/change",
        "/b/dev/static/change.js",
        "/b/dev/static/replace.js",
        "/b/dev/static/incoming.js",
        "/b/dev/api/places",
        "/b/dev/api/project",
    ] {
        let answer = get(&everything, path).await;
        assert_eq!(answer.status, 404, "{path}");
        assert_eq!(body(&answer), body(&unknown), "{path}");
        assert_eq!(get(&pages, path).await.status, 200, "{path}");
    }
    let doc = tools(Offer::Everything).await;
    assert!(!doc.to_string().contains("site_places"), "{doc}");

    let settings = |ctx: &TestContext| {
        let blocks = ctx.registered_blocks();
        let dev = blocks.iter().find(|block| block.name == BLOCK_NAME);
        dev.expect("the block").config_keys.len()
    };
    assert_eq!((settings(&everything), settings(&pages)), (0, 2));
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

/// The compiler is what the workspace page is cross-origin isolated for, and
/// isolation costs the site's pages every frame from elsewhere. Without the
/// one there is not the other.
#[tokio::test]
async fn the_page_is_isolated_only_where_blocks_compile() {
    for (offer, opener, embedder) in [
        (
            Offer::Everything,
            Some("same-origin"),
            Some("credentialless"),
        ),
        (Offer::Pages, None, None),
    ] {
        let page = get(&sandbox(offer).await, "/b/dev").await;
        assert_eq!(page.status, 200, "{offer:?}");
        assert_eq!(
            header(&page, "Cross-Origin-Opener-Policy"),
            opener,
            "{offer:?}"
        );
        assert_eq!(
            header(&page, "Cross-Origin-Embedder-Policy"),
            embedder,
            "{offer:?}"
        );
        assert_eq!(header(&page, "Cache-Control"), Some("no-store"));
    }
}

/// The page that hands a site over stays connected to the tab it opens, and the
/// one that takes a site to the tab that opened it. So does the one that a visitor
/// without a session is led through.
#[tokio::test]
async fn the_page_that_opens_a_site_keeps_its_tab() {
    let ctx = sandbox(Offer::Pages).await;
    for path in ["/b/dev/online", "/b/dev/change", "/b/dev/enter"] {
        let page = get(&ctx, path).await;
        assert_eq!(page.status, 200, "{path}");
        for name in ["Cross-Origin-Opener-Policy", "Cross-Origin-Embedder-Policy"] {
            assert_eq!(header(&page, name), None, "{path}");
        }
    }
}

/// A module whose import is a 404 does not run at all.
#[tokio::test]
async fn every_module_of_the_pages_is_served() {
    let ctx = sandbox(Offer::Pages).await;
    let mut to_look_at = ["online.js", "open.js", "change.js"]
        .map(String::from)
        .to_vec();
    let mut served = Vec::new();
    let imports = regex::Regex::new(r"(?m)^import .* from '\./(.*)';$").expect("a pattern");
    while let Some(name) = to_look_at.pop() {
        if served.contains(&name) {
            continue;
        }
        let script = get(&ctx, &format!("/b/dev/static/{name}")).await;
        assert_eq!(script.status, 200, "{name}");
        assert_eq!(
            header(&script, "Content-Type"),
            Some("application/javascript; charset=utf-8"),
            "{name}"
        );
        let text = String::from_utf8(script.body).expect("text");
        to_look_at.extend(
            imports
                .captures_iter(&text)
                .map(|found| found[1].to_string()),
        );
        served.push(name);
    }
    served.sort();
    assert_eq!(
        served,
        [
            "address.js",
            "change.js",
            "handover.js",
            "incoming.js",
            "online.js",
            "open.js",
            "replace.js",
            "unzip.js"
        ]
    );
}

/// Where a site is, only a person says: no tool takes an address or hands a
/// site over.
#[tokio::test]
async fn no_tool_hands_a_site_over() {
    let doc = tools(Offer::Pages).await.to_string().to_lowercase();
    for absent in ["handover", "hand_over", "site_address", "window.open"] {
        assert!(!doc.contains(absent), "{absent}: {doc}");
    }
}

/// `dev.js` is a module that begins by importing the compiler adapter. A
/// module whose import is a 404 does not run at all, so a sandbox that does
/// not serve the adapter serves a script that does not ask for it — and says
/// so in the `ETag`, by which a browser tells the two apart on the way from
/// one sandbox to the other at the same address.
#[tokio::test]
async fn the_page_script_imports_only_what_the_sandbox_serves() {
    const ADAPTER: &str = "/b/dev/static/compiler-adapter.js";
    let mut tags = Vec::new();
    for offer in [Offer::Everything, Offer::Pages] {
        let ctx = sandbox(offer).await;
        let script = get(&ctx, "/b/dev/static/dev.js").await;
        assert_eq!(script.status, 200, "{offer:?}");
        let text = String::from_utf8(script.body.clone()).expect("text");
        assert_eq!(text, assets::dev_js(offer), "{offer:?}");

        let imports: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("import "))
            .collect();
        let served = get(&ctx, ADAPTER).await.status == 200;
        assert_eq!(served, offer == Offer::Everything);
        match served {
            true => assert_eq!(
                imports,
                [format!(
                    "import {{ BrowserRustCompiler }} from '{ADAPTER}';"
                )]
            ),
            false => assert_eq!(imports, [""; 0]),
        }

        let tag = header(&script, "ETag").expect("an ETag").to_string();
        let mut again = admin_msg("retrieve", "/b/dev/static/dev.js");
        again.set_meta("http.header.if-none-match", &tag);
        let unchanged = collect_http_response(ctx.dispatch_resolved(again).await).await;
        assert_eq!(unchanged.status, 304, "{offer:?}");
        tags.push(tag);
    }
    assert_ne!(tags[0], tags[1]);
}
