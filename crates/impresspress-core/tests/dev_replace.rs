//! Another site takes the place of the one in a workspace of pages:
//! `POST /b/dev/api/site/files/{sha256}` and `POST /b/dev/api/site/replace`, and
//! what the workspace then remembers of where its site went online.
#![cfg(feature = "block-dev")]

use std::{future::Future, sync::Arc};

use impresspress_core::{
    blocks::dev::{
        activation, blobs,
        offer::SITE,
        repo::{generations, runtime_state, seed_info},
        test_support::{dev_get, dev_post, FakeControl},
        tools::SELECTIONS,
        Offer,
    },
    test_support::{admin_msg, anon_msg, output_html, output_json, HeldGet, TestContext},
};
use serde_json::{json, Value};
use wafer_block::http_codec::collect_http_response;
use wafer_run::{InputStream, Message};

const FILES: &str = "/b/dev/api/site/files/";
const REPLACE: &str = "/b/dev/api/site/replace";
const PROJECT: &str = "/b/dev/api/project";
const PAGE: &str = "/b/dev/open";
const CHANGE: &str = "/b/dev/change";

const BAKERY: &str = "https://bakery.example";
const MONDAY: &str = "2026-12-28T10:00:00+00:00";

type Site<'a> = &'a [(&'a str, &'a str)];
const BREAD: Site = &[("index.html", "<h1>Bread</h1>"), ("style.css", "b{}")];
const SHOES: Site = &[("css/all.css", "s{}"), ("index.html", "<h1>Shoes</h1>")];

fn sha_of(content: impl AsRef<[u8]>) -> String {
    blobs::sha256_hex(content.as_ref())
}

async fn offering(offer: Offer) -> TestContext {
    TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), offer)
        .await
}

/// A workspace of pages that holds [`BREAD`], written there by hand.
async fn workspace() -> TestContext {
    let ctx = offering(Offer::Pages).await;
    for (path, content) in BREAD {
        write(&ctx, path, content, None).await;
    }
    ctx
}

/// Write `content` to `path`, which had `before`.
async fn write(ctx: &TestContext, path: &str, content: &str, before: Option<&str>) -> Value {
    let file = json!({
        "path": format!("site/{path}"),
        "content": content,
        "expected_sha256": before.map(sha_of),
    });
    output_json(dev_post(ctx, "/b/dev/api/files/write", file).await).await
}

async fn answer(out: wafer_run::OutputStream) -> (u16, Value) {
    let answer = collect_http_response(out).await;
    let body = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    (answer.status, body)
}

async fn put(ctx: &TestContext, sha256: &str, bytes: &[u8]) -> (u16, Value) {
    let msg = admin_msg("create", &format!("{FILES}{sha256}"));
    let input = InputStream::from_bytes(bytes.to_vec());
    answer(ctx.dispatch_resolved_with_input(msg, input).await).await
}

async fn put_all(ctx: &TestContext, site: Site<'_>) {
    for (_, content) in site {
        let sent = put(ctx, &sha_of(content), content.as_bytes()).await;
        assert_eq!(sent, (204, Value::Null), "{content}");
    }
}

/// The attribute `name` of the page that opens a zip.
async fn on_the_page(ctx: &TestContext, name: &str) -> String {
    let html = output_html(dev_get(ctx, PAGE).await).await;
    html.split_once(&format!("{name}=\""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(value, _)| value.replace("&quot;", "\""))
        .unwrap_or_else(|| panic!("{name}: {html}"))
}

/// What the page says is here.
async fn here(ctx: &TestContext) -> String {
    on_the_page(ctx, "data-here").await
}

fn listed(site: Site<'_>) -> Value {
    site.iter()
        .map(|(path, content)| json!({"path": path, "sha256": sha_of(content), "size": content.len()}))
        .collect()
}

async fn replace(ctx: &TestContext, expected: &str, files: Value) -> (u16, Value) {
    replace_from(ctx, expected, files, Value::Null).await
}

/// The same with a site that is online as `from`.
async fn replace_from(
    ctx: &TestContext,
    expected: &str,
    files: Value,
    from: Value,
) -> (u16, Value) {
    let body = json!({"expected_site_sha256": expected, "files": files, "from": from});
    answer(dev_post(ctx, REPLACE, body).await).await
}

/// Open `site` in `ctx` as the page does.
async fn open(ctx: &TestContext, site: Site<'_>) -> Value {
    put_all(ctx, site).await;
    let (status, project) = replace(ctx, &here(ctx).await, listed(site)).await;
    assert_eq!(status, 200, "{project}");
    project
}

async fn project(ctx: &TestContext) -> Value {
    output_json(dev_get(ctx, PROJECT).await).await
}

fn online(address: &str, version: i64) -> Value {
    json!({"address": address, "version": version, "published_at": MONDAY})
}

/// Tell the workspace that its site is online at `address`.
async fn went_online(ctx: &TestContext, address: &str, version: i64) -> Value {
    let started_at = project(ctx).await["started_at"].clone();
    let online = online(address, version);
    let site_sha256 = here(ctx).await;
    let body = json!({"started_at": started_at, "online": online, "site_sha256": site_sha256});
    let said = ctx.dispatch_resolved_json(admin_msg("update", PROJECT), &body);
    let (status, said) = answer(said.await).await;
    assert_eq!(status, 200, "{said}");
    said
}

/// The versions of the site, the newest first.
async fn versions(ctx: &TestContext) -> Vec<Value> {
    let list = output_json(dev_get(ctx, "/b/dev/api/generations").await).await;
    list["generations"].as_array().expect("a list").clone()
}

fn id_of(version: &Value) -> String {
    version["id"].as_str().expect("an id").to_string()
}

async fn newest(ctx: &TestContext) -> String {
    id_of(&versions(ctx).await[0])
}

async fn go_back(ctx: &TestContext, id: &str) -> u16 {
    let path = format!("/b/dev/api/generations/{id}/rollback");
    answer(dev_post(ctx, &path, json!({})).await).await.0
}

/// Assert that `site` is in the workspace and online, and nothing else is.
async fn assert_holds(ctx: &TestContext, site: Site<'_>) {
    let files = output_json(dev_get(ctx, "/b/dev/api/files").await).await;
    let kept: Vec<_> = files["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|file| (file["path"].clone(), file["sha256"].clone()))
        .collect();
    let wanted: Vec<_> = site
        .iter()
        .map(|(path, content)| (json!(format!("site/{path}")), json!(sha_of(content))))
        .collect();
    assert_eq!(kept, wanted);
    for (path, content) in BREAD.iter().chain(SHOES) {
        let published = ctx.storage_get("wafer-run/web", "site", path).await.ok();
        let wanted = site.iter().find(|(its, _)| its == path).map(|(_, its)| its);
        match wanted {
            Some(its) => assert_eq!(published.as_deref(), Some(its.as_bytes()), "{path}"),
            None => assert_eq!(published, None, "{path}: {content}"),
        }
    }
}

/// Everything that a refused request leaves as it is.
async fn all_of(ctx: &TestContext) -> Value {
    let files = output_json(dev_get(ctx, "/b/dev/api/files").await).await;
    json!([files, versions(ctx).await, project(ctx).await])
}

#[tokio::test]
async fn a_site_is_replaced_whole_and_as_one_version() {
    let ctx = workspace().await;
    let before = versions(&ctx).await;
    let project = open(&ctx, SHOES).await;

    assert_holds(&ctx, SHOES).await;
    let after = versions(&ctx).await;
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after[0]["status"], "active");
    assert_eq!(after[0]["parent_id"], before[0]["id"]);
    assert_eq!(project["started_at"], after[0]["created_at"]);
    assert_eq!(project["online"], Value::Null);

    // The next change is one of the new site.
    write(&ctx, "new.html", "new", None).await;
    let files = output_json(dev_get(&ctx, "/b/dev/api/files").await).await;
    assert_eq!(files["files"].as_array().map(Vec::len), Some(3), "{files}");
}

/// The first site of a workspace can be one from a zip.
#[tokio::test]
async fn a_site_opens_in_an_empty_workspace() {
    let ctx = offering(Offer::Pages).await;
    open(&ctx, SHOES).await;
    assert_holds(&ctx, SHOES).await;
}

#[tokio::test]
async fn one_file_that_is_not_kept_replaces_nothing() {
    let ctx = workspace().await;
    put_all(&ctx, SHOES).await;
    let here = here(&ctx).await;
    let before = all_of(&ctx).await;
    for wrong in [
        "run.js",
        "../index.html",
        "/index.html",
        "a//b.html",
        "b/form.html",
        ".hidden.html",
        "con.html",
        "index.html",
        "INDEX.html",
        // The worker leaves that folder to the host, so nobody would see it.
        "seed/page.html",
    ] {
        let mut files = listed(SHOES);
        let file = json!({"path": wrong, "sha256": sha_of("s{}"), "size": 3});
        files.as_array_mut().expect("a list").push(file);
        let (status, said) = replace(&ctx, &here, files).await;
        assert_eq!(
            (status, &said["error"]),
            (400, &json!("refused")),
            "{wrong}: {said}"
        );
        let named = said["refused"].as_array().expect("sentences");
        assert!(
            named
                .iter()
                .any(|it| it.as_str().is_some_and(|it| !it.is_empty())),
            "{said}"
        );
        assert_eq!(all_of(&ctx).await, before, "{wrong}");
    }
    assert_eq!(replace(&ctx, &here, json!([])).await.0, 400);
    assert_eq!(all_of(&ctx).await, before);
}

#[tokio::test]
async fn a_site_that_is_too_large_replaces_nothing() {
    let ctx = workspace().await;
    let here = here(&ctx).await;
    let before = all_of(&ctx).await;
    let file = |n: usize, size: usize| json!({"path": format!("{n}.html"), "sha256": sha_of("x"), "size": size});
    let many: Value = (0..=SITE.max_files).map(|n| file(n, 1)).collect();
    let large: Value = (0..=SITE.max_site_bytes as usize / SITE.max_file_bytes)
        .map(|n| file(n, SITE.max_file_bytes))
        .collect();
    let one = json!([file(1, SITE.max_file_bytes + 1)]);
    for files in [many, large, one] {
        let (status, said) = replace(&ctx, &here, files).await;
        assert_eq!((status, &said["error"]), (400, &json!("refused")), "{said}");
        assert_eq!(all_of(&ctx).await, before);
    }
}

#[tokio::test]
async fn a_full_site_of_10_mb_fits() {
    let ctx = workspace().await;
    let full = |letter: u8| -> Vec<Vec<u8>> {
        let whole = SITE.max_site_bytes as usize / SITE.max_file_bytes;
        (0..whole)
            .map(|n| {
                let mut bytes = vec![letter; SITE.max_file_bytes];
                bytes[0] = u8::try_from(n).expect("small");
                bytes
            })
            .collect()
    };
    // More of them than all that is kept has room for, so the oldest go.
    for letter in b'a'..=b'h' {
        let contents = full(letter);
        let files: Value = contents
            .iter()
            .enumerate()
            .map(|(n, it)| json!({"path": format!("{n}.html"), "sha256": sha_of(it), "size": it.len()}))
            .collect();
        let here = here(&ctx).await;
        let (status, said) = replace(&ctx, &here, files.clone()).await;
        assert_eq!((status, &said["error"]), (409, &json!("missing")), "{said}");
        for bytes in &contents {
            assert_eq!(put(&ctx, &sha_of(bytes), bytes).await.0, 204);
        }
        let (status, said) = replace(&ctx, &here, files).await;
        assert_eq!(status, 200, "{said}");
    }
}

/// What was saved after the question was asked is not in the site that the
/// person agreed to lose.
#[tokio::test]
async fn a_change_meanwhile_is_not_lost() {
    let ctx = workspace().await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    write(&ctx, "new.html", "new", None).await;
    let before = all_of(&ctx).await;

    let (status, said) = replace(&ctx, &asked, listed(SHOES)).await;
    assert_eq!((status, &said["error"]), (409, &json!("changed")), "{said}");
    assert_eq!(all_of(&ctx).await, before);

    // The answer says what is here now, for whoever agrees to that.
    let now = said["here"].as_str().expect("a fingerprint");
    assert_eq!(now, here(&ctx).await);
    assert_eq!(replace(&ctx, now, listed(SHOES)).await.0, 200);
    assert_holds(&ctx, SHOES).await;
}

/// Hold what reads `content` after `passing` others did.
fn hold(ctx: &TestContext, passing: usize, content: &str) -> Arc<HeldGet> {
    ctx.hold_storage_get_after(passing, "impresspress/dev", "blobs", &sha_of(content))
}

/// Poll `work` until `done`.
async fn drive_until<T>(work: &mut (impl Future<Output = T> + Unpin), done: impl Fn() -> bool) {
    for _ in 0..10_000 {
        assert!(
            futures::poll!(&mut *work).is_pending(),
            "it ended before that"
        );
        if done() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("that never came");
}

/// A change that is saved while the replacement waits for its turn goes online,
/// and whoever asked for the replacement is told.
#[tokio::test]
async fn a_change_while_the_replacement_waits_is_not_lost() {
    let ctx = workspace().await;
    put_all(&ctx, SHOES).await;
    let shared = ctx.dev_shared();
    let waiting = |count| {
        let shared = shared.clone();
        move || shared.activation.pending_waiters() == count
    };

    // Saving it looks first whether it is stored already.
    let hold = hold(&ctx, 1, "one");
    let mut one = Box::pin(write(&ctx, "one.html", "one", None));
    drive_until(&mut one, || hold.was_reached()).await;
    let asked = here(&ctx).await;
    let mut replaced = Box::pin(replace(&ctx, &asked, listed(SHOES)));
    drive_until(&mut replaced, waiting(1)).await;
    let mut two = Box::pin(write(&ctx, "two.html", "two", None));
    drive_until(&mut two, waiting(2)).await;
    hold.release();
    let (one, (status, said), two) = tokio::join!(one, replaced, two);

    assert_eq!((status, &said["error"]), (409, &json!("changed")), "{said}");
    for written in [one, two] {
        assert_eq!(written["generation"]["status"], "active", "{written}");
    }
    for name in ["one", "two"] {
        let path = format!("{name}.html");
        let served = ctx.storage_get("wafer-run/web", "site", &path).await;
        assert_eq!(served.expect("published"), name.as_bytes());
    }
    let newest = &versions(&ctx).await[0];
    assert_eq!(newest["cause"], "site_write", "{newest}");
}

/// Each of two that put a whole site in place is told what became of its own.
#[tokio::test]
async fn going_back_and_a_replacement_do_not_answer_for_each_other() {
    let ctx = workspace().await;
    let first = newest(&ctx).await;
    put_all(&ctx, SHOES).await;
    let shared = ctx.dev_shared();

    let hold = hold(&ctx, 1, "one");
    let mut one = Box::pin(write(&ctx, "one.html", "one", None));
    drive_until(&mut one, || hold.was_reached()).await;
    let asked = here(&ctx).await;
    let mut back = Box::pin(go_back(&ctx, &first));
    drive_until(&mut back, || shared.activation.pending_waiters() == 1).await;
    let mut replaced = Box::pin(replace(&ctx, &asked, listed(SHOES)));
    for _ in 0..200 {
        assert!(futures::poll!(&mut replaced).is_pending());
        tokio::task::yield_now().await;
    }
    hold.release();
    let (_, back, (status, said)) = tokio::join!(one, back, replaced);
    assert_eq!(back, 200);
    assert_eq!((status, &said["error"]), (409, &json!("changed")), "{said}");
    assert_holds(&ctx, BREAD).await;
}

/// One that arrives while the site is being replaced is made to the new one, or
/// refused because the file is another by then.
#[tokio::test]
async fn a_change_during_the_replacement_waits_for_it() {
    let ctx = workspace().await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    // It is read twice before it is published: to see that it is there, and
    // that it can go live. The workspace still has the earlier site then.
    let publishing = hold(&ctx, 2, SHOES[0].1);
    let mut replaced = Box::pin(replace(&ctx, &asked, listed(SHOES)));
    drive_until(&mut replaced, || publishing.was_reached()).await;
    let mut edit = Box::pin(write(&ctx, "index.html", "mine", Some("<h1>Bread</h1>")));
    for _ in 0..200 {
        assert!(futures::poll!(&mut edit).is_pending());
        tokio::task::yield_now().await;
    }
    publishing.release();
    let (replaced, edit) = tokio::join!(replaced, edit);
    assert!(!publishing.budget_expired());
    assert_eq!(replaced.0, 200, "{}", replaced.1);
    assert!(edit["generation"].is_null(), "{edit}");
    assert_holds(&ctx, SHOES).await;
}

#[tokio::test]
async fn bytes_that_are_missing_are_named_and_nothing_is_replaced() {
    let ctx = workspace().await;
    put_all(&ctx, &SHOES[..1]).await;
    let here = here(&ctx).await;
    let before = all_of(&ctx).await;
    let missing = json!({"error": "missing", "files": [sha_of(SHOES[1].1)]});
    assert_eq!(
        replace(&ctx, &here, listed(SHOES)).await,
        (409, missing.clone())
    );
    assert_eq!(all_of(&ctx).await, before);

    // So is one whose bytes are damaged, and sending it again mends it.
    put_all(&ctx, SHOES).await;
    ctx.storage_put(
        "impresspress/dev",
        blobs::FOLDER,
        &sha_of(SHOES[1].1),
        b"other",
        "application/octet-stream",
    )
    .await
    .expect("damage it");
    assert_eq!(replace(&ctx, &here, listed(SHOES)).await, (409, missing));
    put_all(&ctx, SHOES).await;

    // And one that is listed with another size than it has.
    let mut files = listed(SHOES);
    files[0]["size"] = json!(4);
    let (status, said) = replace(&ctx, &here, files).await;
    assert_eq!(
        (status, &said["files"]),
        (409, &json!([sha_of(SHOES[0].1)]))
    );
    assert_eq!(all_of(&ctx).await, before);
    assert_eq!(replace(&ctx, &here, listed(SHOES)).await.0, 200);
}

#[tokio::test]
async fn bytes_under_a_wrong_name_are_refused() {
    let ctx = workspace().await;
    let usage =
        || async { output_json(dev_get(&ctx, "/b/dev/api/status").await).await["storage"].clone() };
    let before = usage().await;
    for name in [
        sha_of("other"),
        "index.html".into(),
        sha_of("x").to_uppercase(),
    ] {
        let refused = put(&ctx, &name, b"x").await;
        assert_eq!(refused, (400, json!({"error": "other_content"})), "{name}");
    }
    let most = vec![b'x'; SITE.max_file_bytes];
    let too_large = [&most[..], b"x"].concat();
    let refused = put(&ctx, &sha_of(&too_large), &too_large).await;
    assert_eq!(refused, (413, json!({"error": "too_large"})));
    assert_eq!(usage().await, before);

    assert_eq!(put(&ctx, &sha_of(&most), &most).await.0, 204);
    let once = usage().await;
    assert_ne!(once, before);
    // What is there already takes no more room.
    assert_eq!(put(&ctx, &sha_of(&most), &most).await.0, 204);
    assert_eq!(usage().await, once);
}

/// Files that no site ever names cannot fill the browser.
#[tokio::test]
async fn files_are_taken_only_while_there_is_room() {
    let ctx = workspace().await;
    let max = Offer::Pages.limits().max_stored_bytes as usize / SITE.max_file_bytes;
    let mut refused = None;
    for n in 0..=max {
        let mut bytes = vec![b'x'; SITE.max_file_bytes];
        bytes[..8].copy_from_slice(&(n as u64).to_le_bytes());
        let (status, said) = put(&ctx, &sha_of(&bytes), &bytes).await;
        if status != 204 {
            refused = Some((status, said));
            break;
        }
    }
    assert_eq!(refused, Some((507, json!({"error": "no_room"}))));
    // The next site that is opened takes their room.
    let here = here(&ctx).await;
    assert_eq!(replace(&ctx, &here, listed(SHOES)).await.0, 409);
    open(&ctx, SHOES).await;
    assert_holds(&ctx, SHOES).await;
}

/// An answer can get lost. Whoever asks again has the site, and keeps it.
#[tokio::test]
async fn asking_again_after_a_lost_answer_succeeds() {
    let ctx = workspace().await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    for _ in 0..2 {
        let (status, said) = replace(&ctx, &asked, listed(SHOES)).await;
        assert_eq!(status, 200, "{said}");
        assert_holds(&ctx, SHOES).await;
    }
}

// ---------------------------------------------------------------------------
// Where the site went online
// ---------------------------------------------------------------------------

#[tokio::test]
async fn another_site_does_not_inherit_address_or_version() {
    let ctx = workspace().await;
    let bread = went_online(&ctx, BAKERY, 3).await;
    let shoes = open(&ctx, SHOES).await;
    assert_eq!(project(&ctx).await, shoes);
    assert_ne!(shoes["started_at"], bread["started_at"]);
    assert_eq!(shoes["online"], Value::Null);

    // What the earlier site still has to say is no news about this one.
    let late = json!({
        "started_at": bread["started_at"],
        "online": {"address": BAKERY, "version": 4, "published_at": "2027-01-01T10:00:00+00:00"},
        "site_sha256": sha_of("x"),
    });
    let late = ctx.dispatch_resolved_json(admin_msg("update", PROJECT), &late);
    assert_eq!(answer(late.await).await.0, 409);
    assert_eq!(project(&ctx).await, shoes);
}

/// It is the earlier site again, with its bytes, and a change of it is a
/// change of it.
#[tokio::test]
async fn going_back_brings_the_earlier_site() {
    let ctx = workspace().await;
    let bread = newest(&ctx).await;
    open(&ctx, SHOES).await;
    assert_eq!(go_back(&ctx, &bread).await, 200);
    assert_holds(&ctx, BREAD).await;
}

/// Neither site ever has the address of the other, whichever way somebody goes.
#[tokio::test]
async fn going_back_to_another_site_forgets_address_and_version() {
    let ctx = workspace().await;
    let bread = newest(&ctx).await;
    went_online(&ctx, BAKERY, 3).await;
    open(&ctx, SHOES).await;
    let shoes = newest(&ctx).await;
    let of_shoes = went_online(&ctx, "https://shoes.example", 1).await;

    assert_eq!(go_back(&ctx, &bread).await, 200);
    let again = project(&ctx).await;
    assert_eq!(again["online"], Value::Null);
    assert_ne!(again["started_at"], of_shoes["started_at"]);

    went_online(&ctx, BAKERY, 4).await;
    assert_eq!(go_back(&ctx, &shoes).await, 200);
    assert_holds(&ctx, SHOES).await;
    assert_eq!(project(&ctx).await["online"], Value::Null);
}

/// Inside one site it is a change like any other, also for the first version
/// that came out of a zip.
#[tokio::test]
async fn going_back_within_the_new_site_keeps_address_and_version() {
    let ctx = workspace().await;
    open(&ctx, SHOES).await;
    let first = newest(&ctx).await;
    write(&ctx, "index.html", "changed", Some("<h1>Shoes</h1>")).await;
    let published = went_online(&ctx, "https://shoes.example", 2).await;
    assert_eq!(go_back(&ctx, &first).await, 200);
    assert_eq!(project(&ctx).await, published);
}

/// The clock of a computer can be set back. Which site a version is of is told
/// apart all the same, also where a version came after the live one and failed.
#[tokio::test]
async fn a_clock_that_is_set_back_does_not_hide_which_site_came_first() {
    let ctx = workspace().await;
    went_online(&ctx, BAKERY, 3).await;
    let live = newest(&ctx).await;
    ctx.fail_next_storage_put_to("wafer-run/web", "site", "new.html", "broken");
    let file = json!({"path": "site/new.html", "content": "new", "expected_sha256": null});
    let (status, _) = answer(dev_post(&ctx, "/b/dev/api/files/write", file).await).await;
    assert_eq!(status, 507);
    let failed = versions(&ctx).await[0].clone();
    assert_eq!(failed["status"], "failed", "{failed}");
    let failed = id_of(&failed);
    for (id, made) in [
        (&live, "2100-01-01T12:00:00Z"),
        (&failed, "2100-01-01T12:05:00Z"),
    ] {
        let row = wafer_block::wire::database::BatchWrite::Update {
            collection: generations::TABLE.to_string(),
            id: id.clone(),
            data: [("created_at".to_string(), json!(made))].into(),
        };
        wafer_core::clients::database::batch(&ctx, vec![row])
            .await
            .expect("set the clock back");
    }

    for earlier in [live, failed] {
        open(&ctx, SHOES).await;
        went_online(&ctx, "https://shoes.example", 1).await;
        assert_eq!(go_back(&ctx, &earlier).await, 200);
        assert_eq!(project(&ctx).await["online"], Value::Null, "{earlier}");
    }
}

/// Say that the site of `ctx` came as an example.
async fn example(ctx: &TestContext) {
    let seed = seed_info::SeedInfo {
        template: "bakery".into(),
        suggested_prompt: "Make it mine.".into(),
        guide_markdown: "# Your example site".into(),
        llms_text: None,
    };
    seed_info::write(ctx, &seed).await.expect("a seed");
}

/// What the answers and the page have of the example.
type Said = (Value, Value, [Value; 2], [bool; 3]);

async fn said(ctx: &TestContext) -> Said {
    let reference = output_json(dev_get(ctx, "/b/dev/api/reference").await).await;
    let status = output_json(dev_get(ctx, "/b/dev/api/status").await).await;
    let page = output_html(dev_get(ctx, "/b/dev").await).await;
    (
        reference["site_markdown"].clone(),
        reference["suggested_prompt"].clone(),
        [reference["template"].clone(), status["template"].clone()],
        [
            "Make it mine.",
            "What you can tell your agent",
            "site_markdown",
        ]
        .map(|it| page.contains(it)),
    )
}

fn of_the_example() -> Said {
    (
        json!("# Your example site"),
        json!("Make it mine."),
        [json!("bakery"), json!("bakery")],
        [true; 3],
    )
}

fn of_another() -> Said {
    (
        Value::Null,
        json!(""),
        [Value::Null, Value::Null],
        [false; 3],
    )
}

/// A start at which the row of the live version cannot be read any more.
async fn start_without_the_live_row(ctx: &TestContext) {
    let live = newest(ctx).await;
    let row = wafer_block::wire::database::BatchWrite::Update {
        collection: generations::TABLE.to_string(),
        id: live,
        data: [("site_manifest_json".to_string(), json!("damaged"))].into(),
    };
    wafer_core::clients::database::batch(ctx, vec![row])
        .await
        .expect("damage the row");
    activation::converge_on_boot(ctx, &ctx.dev_shared())
        .await
        .expect("a start");
    let state = runtime_state::read(ctx).await.expect("the journal");
    assert_eq!(state.active_generation_id, None);
}

/// Nothing says then which site was here. So neither the site somebody goes
/// back to nor a change is taken for that one, and the example's texts are not
/// said of it.
#[tokio::test]
async fn a_site_that_cannot_be_read_any_more_passes_nothing_on() {
    for example_is_lost in [false, true] {
        let ctx = workspace().await;
        example(&ctx).await;
        let bread = newest(&ctx).await;
        write(&ctx, "new.html", "new", None).await;
        if !example_is_lost {
            open(&ctx, SHOES).await;
        }
        went_online(&ctx, "https://shoes.example", 1).await;
        start_without_the_live_row(&ctx).await;
        assert_eq!(said(&ctx).await, of_another());

        // Back at once, and after a change of what is here.
        for changed in [false, true] {
            if changed {
                went_online(&ctx, "https://shoes.example", 1).await;
                start_without_the_live_row(&ctx).await;
                write(&ctx, "more.html", "more", None).await;
                assert_eq!(said(&ctx).await, of_another());
                assert_eq!(project(&ctx).await["online"], Value::Null);
                went_online(&ctx, "https://shoes.example", 1).await;
            }
            assert_eq!(go_back(&ctx, &bread).await, 200);
            assert_eq!(project(&ctx).await["online"], Value::Null, "{changed}");
            assert_eq!(said(&ctx).await, of_the_example());
        }
    }
}

/// What came with the workspace is about the example in it, and not about what
/// somebody brought. It is there again with each version of the example.
#[tokio::test]
async fn what_is_said_of_the_example_is_not_said_of_another_site() {
    let ctx = workspace().await;
    example(&ctx).await;
    let said = || said(&ctx);
    let (of_the_example, of_another) = (of_the_example(), of_another());

    assert_eq!(said().await, of_the_example);
    let bread = newest(&ctx).await;
    open(&ctx, SHOES).await;
    assert_eq!(said().await, of_another);
    write(&ctx, "new.html", "new", None).await;
    assert_eq!(said().await, of_another, "after a change of it, too");
    let shoes = newest(&ctx).await;
    assert_eq!(go_back(&ctx, &bread).await, 200);
    assert_eq!(said().await, of_the_example);
    write(&ctx, "new.html", "new", None).await;
    assert_eq!(said().await, of_the_example);
    assert_eq!(go_back(&ctx, &shoes).await, 200);
    assert_eq!(said().await, of_another);
}

/// Trying again does not help there, so the answer is another than for what may
/// work the next time.
#[tokio::test]
async fn a_device_without_room_is_said_to_have_none() {
    let ctx = workspace().await;
    ctx.fill_storage_after(0, "disk is full");
    assert_eq!(put(&ctx, &sha_of("x"), b"x").await.0, 507);

    for folder in ["workspace", "site"] {
        let ctx = workspace().await;
        put_all(&ctx, SHOES).await;
        let asked = here(&ctx).await;
        match folder {
            "site" => {
                ctx.fail_next_storage_put_to("wafer-run/web", "site", "index.html", "disk is full")
            }
            _ => ctx.fail_next_storage_put_to(
                "impresspress/dev",
                "",
                "workspace.json",
                "disk is full",
            ),
        }
        assert_eq!(
            replace(&ctx, &asked, listed(SHOES)).await.0,
            507,
            "{folder}"
        );
        assert_holds(&ctx, BREAD).await;
    }
}

/// A replacement that does not go live changes nothing, and what is known of
/// the site that stays is still right.
#[tokio::test]
async fn a_replacement_that_fails_keeps_site_address_and_version() {
    let ctx = workspace().await;
    let published = went_online(&ctx, BAKERY, 3).await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    ctx.fail_next_storage_put_to("impresspress/dev", "", "workspace.json", "disk is full");
    assert_eq!(replace(&ctx, &asked, listed(SHOES)).await.0, 507);
    assert_holds(&ctx, BREAD).await;
    assert_eq!(project(&ctx).await, published);
    assert_eq!(replace(&ctx, &asked, listed(SHOES)).await.0, 200);
}

/// What failed is listed among the versions, and somebody can go to it all the
/// same. It is the other site also then.
#[tokio::test]
async fn going_to_a_replacement_that_failed_forgets_address_and_version() {
    let ctx = workspace().await;
    went_online(&ctx, BAKERY, 3).await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    ctx.fail_next_storage_put_to("impresspress/dev", "", "workspace.json", "disk is full");
    assert_eq!(replace(&ctx, &asked, listed(SHOES)).await.0, 507);
    let failed = newest(&ctx).await;
    assert_eq!(go_back(&ctx, &failed).await, 200);
    assert_holds(&ctx, SHOES).await;
    assert_eq!(project(&ctx).await["online"], Value::Null);
}

/// The next start finishes it, and the address of the other site is gone.
#[tokio::test]
async fn a_replacement_that_is_cut_off_is_finished_without_the_address() {
    for before_the_commit in [false, true] {
        let ctx = workspace().await;
        went_online(&ctx, BAKERY, 3).await;
        put_all(&ctx, SHOES).await;
        let asked = here(&ctx).await;
        let (ctx, commit) = ctx.hold_next_database_batch(generations::TABLE);
        let stop = match before_the_commit {
            true => commit,
            false => hold(&ctx, 2, SHOES[0].1),
        };
        let mut replaced = Box::pin(replace(&ctx, &asked, listed(SHOES)));
        drive_until(&mut replaced, || stop.was_reached()).await;
        drop(replaced);
        assert!(project(&ctx).await["online"].is_object());

        activation::converge_on_boot(&ctx, &ctx.dev_shared())
            .await
            .expect("a start");
        assert_holds(&ctx, SHOES).await;
        assert_eq!(project(&ctx).await["online"], Value::Null);
    }
}

// ---------------------------------------------------------------------------
// A site that is online, to change it here
// ---------------------------------------------------------------------------

/// What the page that changes a site says of `name`, with `true` and `false`
/// for what a script reads as such.
async fn on_the_page_that_changes(ctx: &TestContext, name: &str) -> String {
    let html = output_html(dev_get(ctx, CHANGE).await).await;
    html.split_once(&format!("{name}=\""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(value, _)| value.replace("&quot;", "\""))
        .unwrap_or_else(|| panic!("{name}: {html}"))
}

/// Whether the page warns that work is lost which is not online.
async fn warns(ctx: &TestContext) -> bool {
    on_the_page_that_changes(ctx, "data-unpublished").await == "true"
}

/// Bring `site`, which is online at [`BAKERY`], here to change it.
async fn change(ctx: &TestContext, site: Site<'_>, version: i64) -> Value {
    put_all(ctx, site).await;
    let here = on_the_page_that_changes(ctx, "data-here").await;
    let from = online(BAKERY, version);
    let (status, project) = replace_from(ctx, &here, listed(site), from).await;
    assert_eq!(status, 200, "{project}");
    project
}

/// So the next publish is a change of what is online, and not a second site.
#[tokio::test]
async fn a_site_that_is_online_brings_its_address_and_version() {
    let ctx = workspace().await;
    went_online(&ctx, "https://bread.example", 9).await;
    let shoes = change(&ctx, SHOES, 4).await;
    assert_holds(&ctx, SHOES).await;
    assert_eq!(shoes["online"], online(BAKERY, 4));
    assert_eq!(project(&ctx).await, shoes);

    // Asked again after an answer that did not arrive, it is the same.
    let again = change(&ctx, SHOES, 4).await;
    assert_eq!(again["online"], online(BAKERY, 4));
}

#[tokio::test]
async fn an_address_that_no_site_has_replaces_nothing() {
    let ctx = workspace().await;
    went_online(&ctx, BAKERY, 3).await;
    put_all(&ctx, SHOES).await;
    let here = here(&ctx).await;
    let before = all_of(&ctx).await;
    for from in [
        online("http://bakery.example", 1),
        online("https://bakery.example/", 1),
        online("javascript:alert(1)", 1),
        online(BAKERY, 0),
        json!({"address": BAKERY, "version": 1, "published_at": "yesterday"}),
    ] {
        let (status, _) = replace_from(&ctx, &here, listed(SHOES), from.clone()).await;
        assert_eq!(status, 400, "{from}");
        assert_eq!(all_of(&ctx).await, before, "{from}");
    }
}

/// Site, address and version are of one piece.
#[tokio::test]
async fn a_site_that_does_not_come_leaves_address_and_version() {
    let ctx = workspace().await;
    let published = went_online(&ctx, BAKERY, 3).await;
    put_all(&ctx, SHOES).await;
    let asked = here(&ctx).await;
    let other = online("https://shoes.example", 1);
    ctx.fail_next_storage_put_to("impresspress/dev", "", "workspace.json", "disk is full");
    let failed = replace_from(&ctx, &asked, listed(SHOES), other.clone()).await;
    assert_eq!(failed.0, 507);
    assert_holds(&ctx, BREAD).await;
    assert_eq!(project(&ctx).await, published);

    write(&ctx, "new.html", "new", None).await;
    let before = all_of(&ctx).await;
    let changed = replace_from(&ctx, &asked, listed(SHOES), other).await;
    assert_eq!(changed.0, 409);
    assert_eq!(changed.1["here"], json!(here(&ctx).await));
    assert_eq!(changed.1["online"], online(BAKERY, 3));
    assert_eq!(all_of(&ctx).await, before);
}

/// Whoever is asked about another site hears of work that would be lost, and
/// only when there is some.
#[tokio::test]
async fn work_that_is_not_online_is_known() {
    let ctx = offering(Offer::Pages).await;
    assert!(!warns(&ctx).await, "there is nothing");
    write(&ctx, "index.html", "<h1>Bread</h1>", None).await;
    assert!(warns(&ctx).await, "it was never online");

    went_online(&ctx, BAKERY, 1).await;
    assert!(!warns(&ctx).await, "it is online");
    write(&ctx, "index.html", "changed", Some("<h1>Bread</h1>")).await;
    assert!(warns(&ctx).await, "the change is not");
    write(&ctx, "index.html", "<h1>Bread</h1>", Some("changed")).await;
    assert!(!warns(&ctx).await, "the change is taken back");

    change(&ctx, SHOES, 4).await;
    assert!(!warns(&ctx).await, "it came from where it is online");
    write(&ctx, "new.html", "new", None).await;
    assert!(warns(&ctx).await);
    open(&ctx, BREAD).await;
    assert!(warns(&ctx).await, "nothing says that a zip is online");
}

/// What was handed over is online, and not what was written since.
#[tokio::test]
async fn a_change_after_the_hand_over_is_not_online() {
    let ctx = workspace().await;
    let export = collect_http_response(dev_get(&ctx, "/b/dev/api/export").await).await;
    let handed = export
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("x-site-sha256"))
        .map(|(_, value)| value.clone())
        .expect("the site that the zip has");
    assert_eq!(handed, here(&ctx).await);
    write(&ctx, "new.html", "new", None).await;
    let body = json!({
        "started_at": project(&ctx).await["started_at"],
        "online": online(BAKERY, 1),
        "site_sha256": handed,
    });
    let said = ctx.dispatch_resolved_json(admin_msg("update", PROJECT), &body);
    assert_eq!(answer(said.await).await.0, 200);
    assert!(warns(&ctx).await);
}

/// The page knows what is here, and where that is online.
#[tokio::test]
async fn the_page_that_changes_a_site_has_what_its_script_needs() {
    let ctx = workspace().await;
    assert_eq!(
        on_the_page_that_changes(&ctx, "data-published").await,
        "null"
    );
    went_online(&ctx, BAKERY, 1).await;
    let known: Value =
        serde_json::from_str(&on_the_page_that_changes(&ctx, "data-published").await)
            .expect("JSON");
    assert_eq!(known, online(BAKERY, 1));
    assert_eq!(
        on_the_page_that_changes(&ctx, "data-here").await,
        here(&ctx).await
    );
    let files: Value =
        serde_json::from_str(&on_the_page_that_changes(&ctx, "data-files").await).expect("JSON");
    let wanted: Value = BREAD
        .iter()
        .map(|(path, content)| (path.to_string(), json!(sha_of(content))))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(files, wanted);
}

// ---------------------------------------------------------------------------
// Who can do it
// ---------------------------------------------------------------------------

fn addresses() -> [(&'static str, String); 6] {
    [
        ("retrieve", PAGE.into()),
        ("retrieve", CHANGE.into()),
        ("retrieve", "/b/dev/static/change.js".into()),
        ("retrieve", "/b/dev/static/open.js".into()),
        ("create", format!("{FILES}{}", sha_of("x"))),
        ("create", REPLACE.into()),
    ]
}

#[tokio::test]
async fn the_whole_program_has_no_such_address() {
    let ctx = offering(Offer::Everything).await;
    for (action, path) in addresses() {
        let (status, _) = answer(ctx.dispatch_resolved(admin_msg(action, &path)).await).await;
        assert_eq!(status, 404, "{path}");
    }
}

#[tokio::test]
async fn nobody_else_opens_a_site_here() {
    let ctx = workspace().await;
    let before = all_of(&ctx).await;
    for (action, path) in addresses() {
        let msg: Message = anon_msg(action, &path);
        let (status, _) = answer(ctx.request(msg).await).await;
        assert!([401, 403].contains(&status), "{path}: {status}");
    }
    assert_eq!(all_of(&ctx).await, before);
}

/// Only a person replaces the whole site, with a press on that page.
#[tokio::test]
async fn it_is_no_tool() {
    let is_here = |path: &str| {
        [PAGE, CHANGE, "/b/dev/api/site"]
            .iter()
            .any(|it| path.starts_with(it))
    };
    assert!(!SELECTIONS.iter().any(|(_, _, path, ..)| is_here(path)));
    for offer in Offer::ALL {
        let ctx = offering(offer).await;
        let tools = output_json(dev_get(&ctx, "/b/dev/api/tools.json").await).await;
        let tools = tools.to_string();
        assert!(!tools.contains("/b/dev/api/site"), "{offer:?}");
    }
}

/// The page knows the limits, what is here, and where its parts are.
#[tokio::test]
async fn the_page_has_what_its_script_needs() {
    let ctx = workspace().await;
    let limits: Value =
        serde_json::from_str(&on_the_page(&ctx, "data-limits").await).expect("JSON");
    assert_eq!(
        limits,
        json!({
            "max_files": SITE.max_files,
            "max_site_bytes": SITE.max_site_bytes,
            "max_file_bytes": SITE.max_file_bytes,
        })
    );
    let html = output_html(dev_get(&ctx, PAGE).await).await;
    for said in [
        "<h1>Open a site here</h1>",
        "The site that is in this browser now is replaced. Nothing that is online changes. If you \
         want to keep a copy, download it first.",
        "accept=\".zip,application/zip\"",
        "src=\"/b/dev/static/open.js\"",
    ] {
        assert!(html.contains(said), "{said}: {html}");
    }
}
