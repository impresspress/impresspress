//! What a sandbox stored is compared with its name when it is read.
//!
//! The site a person builds is in their browser and nowhere else. Each file's
//! content is stored under its SHA-256, so what comes back can be checked, and
//! the tests here put something else in its place by hand: whoever needs that
//! content is told which file it was, nothing else changes, and saving the
//! same content again repairs it.
//!
//! What a start does when the list of the files cannot be read is in
//! `dev_list_at_boot.rs`.
//!
//! Gated on `block-dev` for the same reason `dev_files.rs` is: these tests
//! drive the workspace half of the block, which no build without that
//! feature compiles.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::dev::{
        blobs, paths,
        repo::generations::GenerationCause,
        test_support::{dev_get, dev_post, dev_status, FakeControl},
        workspace, Offer,
    },
    test_support::TestContext,
};
use serde_json::{json, Value};
use wafer_block::http_codec::{collect_http_response, HttpResponseParts};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// What can be where a file's content was: its name for a failed assertion,
/// and what it makes of the content.
type Damage = (&'static str, fn(&[u8]) -> Vec<u8>);

const DAMAGES: [Damage; 4] = [
    ("emptied", |_| Vec::new()),
    ("longer", |content| [content, b" and more"].concat()),
    ("as large as a program's memory", |content| {
        [content, &vec![0; 4 * paths::MAX_FILE_BYTES]].concat()
    }),
    ("other bytes, as many", |content| {
        content.iter().map(|byte| byte ^ 1).collect()
    }),
];

fn sha_of(content: &str) -> String {
    blobs::sha256_hex(content.as_bytes())
}

/// Put `damage`'s bytes where the store has `content`.
async fn damage(ctx: &TestContext, content: &str, (_, damaged): Damage) {
    ctx.storage_put(
        "impresspress/dev",
        blobs::FOLDER,
        &sha_of(content),
        &damaged(content.as_bytes()),
        "application/octet-stream",
    )
    .await
    .expect("replace what is stored");
}

/// Put `damage`'s bytes where the published site has `content`.
async fn damage_published(ctx: &TestContext, path: &str, content: &str, (_, damaged): Damage) {
    ctx.storage_put(
        "wafer-run/web",
        "site",
        path,
        &damaged(content.as_bytes()),
        "text/plain",
    )
    .await
    .expect("replace what is published");
}

async fn get(ctx: &TestContext, path: &str) -> HttpResponseParts {
    collect_http_response(dev_get(ctx, path).await).await
}

async fn post(ctx: &TestContext, path: &str, request: Value) -> HttpResponseParts {
    collect_http_response(dev_post(ctx, path, request).await).await
}

fn body(answer: &HttpResponseParts) -> Value {
    serde_json::from_slice(&answer.body)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&answer.body)))
}

/// The status, the error and the message of a refused request.
fn refused(answer: &HttpResponseParts) -> (u16, String, String) {
    let body = body(answer);
    let text = |key: &str| {
        body[key]
            .as_str()
            .unwrap_or_else(|| panic!("a refusal has {key:?}: {body}"))
            .to_string()
    };
    (answer.status, text("error"), text("message"))
}

/// Write `content` at `path`, which holds `replaced`, or nothing.
async fn write(
    ctx: &TestContext,
    path: &str,
    content: &str,
    replaced: Option<&str>,
) -> HttpResponseParts {
    post(
        ctx,
        "/b/dev/api/files/write",
        json!({"path": path, "content": content, "expected_sha256": replaced.map(sha_of)}),
    )
    .await
}

/// [`write`], and the id of the generation that went live with it.
async fn publish(ctx: &TestContext, path: &str, content: &str, replaced: Option<&str>) -> String {
    let written = write(ctx, path, content, replaced).await;
    let answer = body(&written);
    assert_eq!(answer["generation"]["status"], "active", "{answer}");
    answer["generation"]["id"].as_str().expect("id").to_string()
}

async fn read(ctx: &TestContext, path: &str) -> HttpResponseParts {
    post(ctx, "/b/dev/api/files/read", json!({ "path": path })).await
}

async fn roll_back(ctx: &TestContext, generation: &str) -> HttpResponseParts {
    post(
        ctx,
        &format!("/b/dev/api/generations/{generation}/rollback"),
        json!({}),
    )
    .await
}

/// Everything about the site that a refused request must leave as it was.
#[derive(Debug, PartialEq)]
struct Site {
    live: Value,
    /// The files of the workspace, as path and SHA-256.
    listed: Vec<(String, String)>,
    /// The published files that `paths` names, `None` where there is none.
    served: Vec<Option<Vec<u8>>>,
}

async fn site(ctx: &TestContext, paths: &[&str]) -> Site {
    let mut served = Vec::new();
    for path in paths {
        served.push(ctx.storage_get("wafer-run/web", "site", path).await.ok());
    }
    let listed = workspace::load(ctx).await.expect("read the list");
    Site {
        live: dev_status(ctx).await["active_generation"]["id"].clone(),
        listed: workspace::site_manifest(&listed)
            .into_iter()
            .map(|file| (file.path, file.sha256))
            .collect(),
        served,
    }
}

const PAGE: &str = "<h1>Kiln Street</h1>";
const STYLE: &str = "h1 { color: teal }";

// ---------------------------------------------------------------------------
// Whoever needs damaged content is told which file it was
// ---------------------------------------------------------------------------

/// A file that holds something else than it was given is not answered with
/// that. The answer names it and says what helps, and the files beside it
/// read as before.
#[tokio::test]
async fn a_read_names_the_file_whose_content_is_damaged() {
    for kind in DAMAGES {
        let ctx = TestContext::with_dev(FakeControl::new()).await;
        publish(&ctx, "site/index.html", PAGE, None).await;
        publish(&ctx, "site/style.css", STYLE, None).await;
        damage(&ctx, PAGE, kind).await;

        assert_eq!(
            refused(&read(&ctx, "site/index.html").await),
            (
                500,
                "DataLoss".to_string(),
                "the stored content of site/index.html is damaged. Write the file again, or \
                 delete it."
                    .to_string()
            ),
            "{}",
            kind.0
        );
        assert_eq!(
            body(&read(&ctx, "site/style.css").await)["content"],
            STYLE,
            "{}",
            kind.0
        );
    }
}

/// So is one whose content is not there at all.
#[tokio::test]
async fn a_read_names_the_file_whose_content_is_gone() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    blobs::delete(&ctx, &sha_of(PAGE)).await.expect("delete");

    let (status, _, message) = refused(&read(&ctx, "site/index.html").await);
    assert_eq!(
        (status, message.as_str()),
        (
            500,
            "the content of site/index.html is no longer stored. Write the file again, or \
             delete it."
        )
    );
}

/// An export holds what was written or it is not made: the download stops
/// with the name of the first file that does not read back, both the whole
/// app a sandbox with a shop exports and the plain pages of one without.
#[tokio::test]
async fn an_export_names_the_file_whose_content_is_damaged() {
    for offer in [Offer::Everything, Offer::Pages] {
        for kind in DAMAGES {
            // With the tables a whole app is exported with.
            let ctx = TestContext::with_products()
                .await
                .with_auth_added()
                .await
                .with_dev_added_offering(FakeControl::new(), offer)
                .await;
            publish(&ctx, "site/index.html", PAGE, None).await;
            publish(&ctx, "site/style.css", STYLE, None).await;
            for path in EXPORTS {
                let exported = get(&ctx, path).await;
                assert_eq!(exported.status, 200, "{path}, {offer:?}, undamaged");
            }
            let before = site(&ctx, &["index.html", "style.css"]).await;
            damage(&ctx, STYLE, kind).await;

            for path in EXPORTS {
                assert_eq!(
                    refused(&get(&ctx, path).await),
                    (
                        500,
                        "DataLoss".to_string(),
                        "this site cannot be exported: the stored content of site/style.css is \
                         damaged. Write the file again, or delete it, then export again."
                            .to_string()
                    ),
                    "{path}, {offer:?}, {}",
                    kind.0
                );
            }
            assert_eq!(
                site(&ctx, &["index.html", "style.css"]).await,
                before,
                "{offer:?}, {}",
                kind.0
            );
        }
    }
}

/// The two addresses of an export: the download, and what would be in it.
const EXPORTS: [&str; 2] = ["/b/dev/api/export", "/b/dev/api/export/manifest"];

/// A rollback puts a whole site back, so all of its content is checked first.
/// Every file that does not read back is named, under each of its paths, and
/// the site stays as it is.
#[tokio::test]
async fn a_rollback_names_every_file_whose_content_is_damaged_and_changes_nothing() {
    for kind in DAMAGES {
        let ctx = TestContext::with_dev(FakeControl::new()).await;
        publish(&ctx, "site/index.html", PAGE, None).await;
        publish(&ctx, "site/style.css", STYLE, None).await;
        publish(&ctx, "site/copy.css", STYLE, None).await;
        let target = publish(&ctx, "site/ok.txt", "ok", None).await;
        publish(&ctx, "site/index.html", "v2", Some(PAGE)).await;
        publish(&ctx, "site/style.css", "a{}", Some(STYLE)).await;
        let paths = ["copy.css", "index.html", "ok.txt", "style.css"];
        let before = site(&ctx, &paths).await;
        damage(&ctx, PAGE, kind).await;
        damage(&ctx, STYLE, kind).await;

        let (status, _, message) = refused(&roll_back(&ctx, &target).await);
        assert_eq!(status, 422, "{}: {message}", kind.0);
        for path in ["site/copy.css", "site/index.html", "site/style.css"] {
            assert!(
                message.contains(&format!("the stored content of {path} is damaged")),
                "{}, {path}: {message}",
                kind.0
            );
        }
        assert!(!message.contains("site/ok.txt"), "{}: {message}", kind.0);
        assert_eq!(site(&ctx, &paths).await, before, "{}", kind.0);
    }
}

/// A file that was saved and is not live yet goes online with the next write.
/// If its content is damaged by then, that publish is refused with its name.
/// The other file is saved, and goes online with it once it reads back.
#[tokio::test]
async fn a_publish_names_the_file_whose_content_is_damaged_and_changes_nothing() {
    for kind in DAMAGES {
        let ctx = TestContext::with_dev(FakeControl::new()).await;
        publish(&ctx, "site/index.html", PAGE, None).await;
        ctx.fail_next_storage_put_to("wafer-run/web", "site", "style.css", "no room");
        let unpublished = write(&ctx, "site/style.css", STYLE, None).await;
        assert_eq!(unpublished.status, 500, "{}", body(&unpublished));
        let paths = ["index.html", "new.txt", "style.css"];
        let before = site(&ctx, &paths).await;
        damage(&ctx, STYLE, kind).await;

        let (status, _, message) = refused(&write(&ctx, "site/new.txt", "new", None).await);
        assert_eq!(status, 422, "{}: {message}", kind.0);
        assert!(
            message.contains("the stored content of site/style.css is damaged"),
            "{}: {message}",
            kind.0
        );
        let after = site(&ctx, &paths).await;
        assert_eq!(after.live, before.live, "{}", kind.0);
        assert_eq!(after.served, before.served, "{}", kind.0);

        publish(&ctx, "site/style.css", STYLE, Some(STYLE)).await;
        assert_eq!(
            site(&ctx, &paths).await.served,
            [PAGE, "new", STYLE].map(|content| Some(content.as_bytes().to_vec())),
            "{}",
            kind.0
        );
    }
}

/// What is far too long to be a file's content is refused by its size: its
/// bytes are not fetched to find that out.
#[tokio::test]
async fn content_that_is_too_long_is_not_read() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    ctx.storage_put(
        "impresspress/dev",
        blobs::FOLDER,
        &sha_of(PAGE),
        &vec![0; 32 * 1024 * 1024],
        "application/octet-stream",
    )
    .await
    .expect("replace what is stored");

    let before = ctx.storage_bytes_read();
    assert_eq!(read(&ctx, "site/index.html").await.status, 500);
    let read = ctx.storage_bytes_read() - before;
    assert!(read < 4 * 1024 * 1024, "{read} bytes of 32 MiB were read");
}

// ---------------------------------------------------------------------------
// Saving the same content again repairs it
// ---------------------------------------------------------------------------

/// Whoever saves a file has its content, so what is stored and what is
/// published are that content afterwards, also when the list and the live
/// site named it before.
#[tokio::test]
async fn saving_the_same_content_again_repairs_the_file() {
    for kind in DAMAGES {
        for batch in [false, true] {
            let what = format!("{}, in a batch: {batch}", kind.0);
            let ctx = TestContext::with_dev(FakeControl::new()).await;
            publish(&ctx, "site/index.html", PAGE, None).await;
            publish(&ctx, "site/style.css", STYLE, None).await;
            let stored = dev_status(&ctx).await["storage"].clone();
            damage(&ctx, PAGE, kind).await;
            damage_published(&ctx, "index.html", PAGE, kind).await;

            let again = json!({
                "path": "site/index.html", "content": PAGE, "expected_sha256": sha_of(PAGE),
            });
            let saved = if batch {
                post(
                    &ctx,
                    "/b/dev/api/files/write-batch",
                    json!({ "files": [again] }),
                )
                .await
            } else {
                post(&ctx, "/b/dev/api/files/write", again).await
            };
            assert_eq!(saved.status, 200, "{what}: {}", body(&saved));

            assert_eq!(
                body(&read(&ctx, "site/index.html").await)["content"],
                PAGE,
                "{what}"
            );
            assert_eq!(
                site(&ctx, &["index.html"]).await.served,
                [Some(PAGE.as_bytes().to_vec())],
                "{what}"
            );
            // The store holds as many files as before, and as many bytes.
            let now = dev_status(&ctx).await["storage"].clone();
            assert_eq!(now["blobs"], stored["blobs"], "{what}: {now}");
            assert_eq!(now["blobs_bytes"], stored["blobs_bytes"], "{what}: {now}");
        }
    }
}

/// The published copy of a file is repaired although nothing else is wrong
/// with it, and the page is told which file it was.
#[tokio::test]
async fn saving_a_file_again_puts_its_published_copy_right() {
    let control = FakeControl::new();
    let ctx = TestContext::with_dev(control.clone()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    publish(&ctx, "site/style.css", STYLE, None).await;
    for content in [b"".as_slice(), b"something else"] {
        ctx.storage_put("wafer-run/web", "site", "style.css", content, "text/css")
            .await
            .expect("replace what is published");
        let live = publish(&ctx, "site/style.css", STYLE, Some(STYLE)).await;
        assert_eq!(
            site(&ctx, &["style.css"]).await.served,
            [Some(STYLE.as_bytes().to_vec())]
        );
        let announced = control.announcements().pop().expect("an announcement");
        assert_eq!(announced.id, live);
        assert_eq!(announced.cause, GenerationCause::SiteWrite);
        assert_eq!(announced.changed_paths, ["site/style.css"]);
    }

    // One that is as it should be is not written again.
    let before = ctx.storage_ops().len();
    publish(&ctx, "site/style.css", STYLE, Some(STYLE)).await;
    let written: Vec<String> = ctx.storage_ops()[before..]
        .iter()
        .filter(|op| op.starts_with("put wafer-run/web/"))
        .cloned()
        .collect();
    assert!(written.is_empty(), "{written:#?}");
}

/// Agents save a file they have not changed all the time. That costs a look at
/// this file, stored and published, and none at the others.
#[tokio::test]
async fn saving_a_file_again_reads_no_other_file() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    for i in 0..5 {
        publish(&ctx, &format!("site/{i}.txt"), &format!("file {i}"), None).await;
    }

    let before = ctx.storage_reads().len();
    publish(&ctx, "site/3.txt", "file 3", Some("file 3")).await;
    let content: Vec<String> = ctx.storage_reads()[before..]
        .iter()
        .filter_map(|read| {
            let object = read.split_once(' ').expect("an operation and an object").1;
            let is_content =
                object.contains("/dev/blobs/") || object.starts_with("wafer-run/web/site/");
            is_content.then(|| object.to_string())
        })
        .collect();
    assert_eq!(
        content,
        [
            format!("impresspress/dev/blobs/{}", sha_of("file 3")),
            "wafer-run/web/site/3.txt".to_string(),
        ]
    );
}

// ---------------------------------------------------------------------------
// The store has room again
// ---------------------------------------------------------------------------

/// An object that is longer than a file can be is no file's content, and it
/// takes the room of many. It goes with the next collection although the live
/// site names it, so it does not stand in the way of a write.
#[tokio::test]
async fn an_object_longer_than_a_file_does_not_use_up_the_room() {
    let ctx = TestContext::with_dev(FakeControl::new()).await;
    publish(&ctx, "site/index.html", PAGE, None).await;
    publish(&ctx, "site/style.css", STYLE, None).await;
    ctx.storage_put(
        "impresspress/dev",
        blobs::FOLDER,
        &sha_of(PAGE),
        &vec![0; paths::MAX_WORKSPACE_BYTES as usize + 1],
        "application/octet-stream",
    )
    .await
    .expect("replace what is stored");

    publish(&ctx, "site/one.txt", "one", None).await;
    ctx.drain_deferred().await;
    let status = dev_status(&ctx).await;
    assert_eq!(status["storage"]["blobs"], 2, "{status}");
    assert_eq!(
        status["storage"]["blobs_bytes"],
        STYLE.len() + "one".len(),
        "{status}"
    );
    publish(&ctx, "site/two.txt", "two", None).await;

    let (_, _, message) = refused(&read(&ctx, "site/index.html").await);
    assert!(message.contains("site/index.html"), "{message}");
    publish(&ctx, "site/index.html", PAGE, Some(PAGE)).await;
    assert_eq!(
        body(&read(&ctx, "site/index.html").await)["content"],
        PAGE,
        "written again, it is stored again"
    );
}
