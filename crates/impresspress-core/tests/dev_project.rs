//! What a workspace of pages remembers of where its site went online:
//! `GET` and `PATCH /b/dev/api/project`, and what the page `/b/dev/online` and the
//! tool `site_places` make of it.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::dev::{
        scaffold,
        test_support::{dev_get, dev_post, FakeControl},
        tools::SELECTIONS,
        Offer,
    },
    test_support::{admin_msg, anon_msg, output_html, output_json, TestContext},
};
use serde_json::{json, Value};
use wafer_block::http_codec::collect_http_response;

const PROJECT: &str = "/b/dev/api/project";
const BAKERY: &str = "https://bakery.example";
const MONDAY: &str = "2026-12-28T10:00:00.123456789+00:00";
const TUESDAY: &str = "2026-12-29T10:00:00+00:00";

async fn offering(offer: Offer) -> TestContext {
    TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), offer)
        .await
}

/// Write `content` to the start page, whose hash was `before`, and answer the
/// id of the version that makes, and the new hash.
async fn write(ctx: &TestContext, content: &str, before: Value) -> (String, Value) {
    let file = json!({"path": "site/index.html", "content": content, "expected_sha256": before});
    let written = output_json(dev_post(ctx, "/b/dev/api/files/write", file).await).await;
    let id = written["generation"]["id"].as_str().expect("an id");
    (id.to_string(), written["sha256"].clone())
}

/// A workspace with a page.
async fn workspace() -> TestContext {
    let ctx = offering(Offer::Pages).await;
    write(&ctx, "hi", Value::Null).await;
    ctx
}

async fn project(ctx: &TestContext) -> Value {
    output_json(dev_get(ctx, PROJECT).await).await
}

fn online(address: &str, version: i64, published_at: &str) -> Value {
    json!({"address": address, "version": version, "published_at": published_at})
}

/// Tell the workspace that `online` went online for the site that began at
/// `started_at`, with pages that were handed over just now: the status and the
/// answer.
async fn patch(ctx: &TestContext, started_at: &Value, online: Value) -> (u16, Value) {
    let after = project(ctx).await["online"].clone();
    patch_after(ctx, started_at, online, after).await
}

/// The same with pages that were handed over when `after` was remembered.
async fn patch_after(
    ctx: &TestContext,
    started_at: &Value,
    online: Value,
    after: Value,
) -> (u16, Value) {
    let body = json!({
        "started_at": started_at,
        "online": online,
        "after": after,
        "site_sha256": "0".repeat(64),
    });
    let answer = ctx.dispatch_resolved_json(admin_msg("update", PROJECT), &body);
    let answer = collect_http_response(answer.await).await;
    let said = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
    (answer.status, said)
}

#[tokio::test]
async fn a_publication_is_remembered() {
    let ctx = workspace().await;
    let before = project(&ctx).await;
    let began = &before["started_at"];
    assert!(began.is_string(), "{before}");
    assert_eq!(before["online"], Value::Null);

    let first = online(BAKERY, 1, MONDAY);
    let after = json!({"started_at": began, "online": first});
    assert_eq!(
        patch(&ctx, began, first.clone()).await,
        (200, after.clone())
    );
    assert_eq!(project(&ctx).await, after);

    let second = online(BAKERY, 2, TUESDAY);
    assert_eq!(patch(&ctx, began, second.clone()).await.0, 200);
    assert_eq!(project(&ctx).await["online"], second);

    // What is told an assistant is the same.
    let places = output_json(dev_get(&ctx, "/b/dev/api/places").await).await;
    assert_eq!(places["online"], second);
    let own_server = &places["places"][1];
    assert_eq!(own_server["place"], "own_server");
    let next = own_server["next"].as_str().expect("a text");
    for said in [
        "a real one that is online at https://bakery.example, and it starts from version 2",
        "Change only what your user asks for",
        "presses \"Publish the change\"",
        "do not ask for it",
    ] {
        assert!(next.contains(said), "{said}: {next}");
    }
}

/// Whoever changes the site, by hand or as an assistant, learns first that it is a
/// real one, and how a change gets there.
#[tokio::test]
async fn the_workspace_says_that_its_site_is_online() {
    let ctx = workspace().await;
    let status = || async { output_json(dev_get(&ctx, "/b/dev/api/status").await).await };
    let page = || async { output_html(dev_get(&ctx, "/b/dev").await).await };
    assert_eq!(status().await["online"], Value::Null);
    assert!(page().await.contains("The site is a draft"));

    let began = project(&ctx).await["started_at"].clone();
    let now = online(BAKERY, 2, MONDAY);
    patch(&ctx, &began, now.clone()).await;
    assert_eq!(status().await["online"], now);
    let page = page().await;
    assert!(!page.contains("The site is a draft"), "{page}");
    for said in [
        "href=\"https://bakery.example\"",
        "nothing changes until you press",
        "Publish the change",
        "tell it what to change.",
    ] {
        assert!(page.contains(said), "{said}: {page}");
    }
}

/// The page of the workspace has the title of the button at the site: an assistant
/// reads at which of the two its user has to press.
#[test]
fn an_assistant_reads_what_helps_when_the_site_refuses_a_change() {
    let paragraph = scaffold::PAGES_REFERENCE
        .split("\n\n")
        .map(|it| it.replace('\n', " "))
        .find(|it| it.contains("site refuse the change"))
        .expect("a paragraph about it");
    for said in [
        "something newer is online",
        "\"Change this site\" at their site",
        "not here",
        "Note first what you changed",
        "takes the place of the pages here, once your user agrees",
        "make the change again",
        "\"Replace everything\" would undo",
    ] {
        assert!(paragraph.contains(said), "{said}: {paragraph}");
    }
}

/// An answer that comes twice, or after one about a later publication there.
#[tokio::test]
async fn an_answer_that_is_late_or_comes_twice_changes_nothing() {
    let ctx = workspace().await;
    let began = project(&ctx).await["started_at"].clone();
    let latest = online(BAKERY, 2, TUESDAY);
    patch(&ctx, &began, latest.clone()).await;
    for late in [
        latest.clone(),
        online(BAKERY, 1, MONDAY),
        // The same moment in other words.
        online(BAKERY, 1, "2026-12-29T11:00:00+01:00"),
    ] {
        let (status, said) = patch(&ctx, &began, late).await;
        assert_eq!((status, &said["online"]), (200, &latest));
        assert_eq!(project(&ctx).await["online"], latest);
    }
}

/// Its clock was ahead once, or it was put back from a copy and counts on from
/// there.
#[tokio::test]
async fn a_higher_version_or_a_later_time_is_news() {
    for (last, next) in [
        (
            online(BAKERY, 1, "2031-01-01T00:00:00Z"),
            online(BAKERY, 2, MONDAY),
        ),
        (online(BAKERY, 7, MONDAY), online(BAKERY, 2, TUESDAY)),
    ] {
        let ctx = workspace().await;
        let began = project(&ctx).await["started_at"].clone();
        for it in [last, next] {
            patch(&ctx, &began, it.clone()).await;
            assert_eq!(project(&ctx).await["online"], it);
        }
    }
}

/// Another site counts its versions for itself, and its clock is another one.
#[tokio::test]
async fn another_address_takes_the_place_of_the_first() {
    let ctx = workspace().await;
    let began = project(&ctx).await["started_at"].clone();
    patch(&ctx, &began, online(BAKERY, 7, TUESDAY)).await;
    let other = online("http://localhost:8090", 1, MONDAY);
    assert_eq!(patch(&ctx, &began, other.clone()).await.0, 200);
    assert_eq!(project(&ctx).await["online"], other);
}

/// Two tabs went to two sites, and the first is heard only after the second.
#[tokio::test]
async fn an_address_from_before_the_last_publication_changes_nothing() {
    let ctx = workspace().await;
    let began = project(&ctx).await["started_at"].clone();
    let other = online("http://localhost:8090", 1, MONDAY);
    patch(&ctx, &began, other.clone()).await;
    let old = online(BAKERY, 7, TUESDAY);
    for after in [Value::Null, online(BAKERY, 6, MONDAY)] {
        let (status, said) = patch_after(&ctx, &began, old.clone(), after).await;
        assert_eq!((status, &said["online"]), (200, &other));
        assert_eq!(project(&ctx).await["online"], other);
    }
}

#[tokio::test]
async fn an_answer_for_an_earlier_site_changes_nothing() {
    let ctx = workspace().await;
    let before = project(&ctx).await;
    for began in [json!("2026-01-01T00:00:00Z"), json!("")] {
        let (status, _) = patch(&ctx, &began, online(BAKERY, 1, MONDAY)).await;
        assert_eq!(status, 409);
        assert_eq!(project(&ctx).await, before);
    }
}

/// The address is what the next press opens, and where the key is typed then.
#[tokio::test]
async fn only_what_a_site_can_say_is_kept() {
    let ctx = workspace().await;
    let before = project(&ctx).await;
    let began = &before["started_at"];
    for wrong in [
        online("http://bakery.example", 1, MONDAY),
        online("https://bakery.example/", 1, MONDAY),
        online("https://bakery.example/b/site", 1, MONDAY),
        online("https://ana@bakery.example", 1, MONDAY),
        online("https://Bakery.example", 1, MONDAY),
        online("bakery.example", 1, MONDAY),
        online("javascript:alert(1)", 1, MONDAY),
        online("http://localhost.example", 1, MONDAY),
        online("null", 1, MONDAY),
        online(BAKERY, 0, MONDAY),
        online(BAKERY, -1, MONDAY),
        online(BAKERY, 1, "yesterday"),
        online(BAKERY, 1, ""),
        Value::Null,
    ] {
        assert_eq!(patch(&ctx, began, wrong.clone()).await.0, 400, "{wrong}");
        assert_eq!(project(&ctx).await, before, "{wrong}");
    }
    for address in [
        "https://bakery.example:8443",
        "http://127.0.0.1:8090",
        "http://[::1]:8090",
    ] {
        let right = online(address, 1, MONDAY);
        assert_eq!(patch(&ctx, began, right.clone()).await.0, 200, "{address}");
        assert_eq!(project(&ctx).await["online"], right);
    }
}

/// What is online is still what the workspace started from, or what it made
/// itself: "publish, regret, go back, publish" is a change of it.
#[tokio::test]
async fn going_back_keeps_address_and_version() {
    let ctx = offering(Offer::Pages).await;
    let (first, hash) = write(&ctx, "one", Value::Null).await;
    let before = project(&ctx).await;
    write(&ctx, "two", hash).await;
    patch(&ctx, &before["started_at"], online(BAKERY, 1, MONDAY)).await;
    let published = project(&ctx).await;

    let back = format!("/b/dev/api/generations/{first}/rollback");
    let back = collect_http_response(dev_post(&ctx, &back, json!({})).await).await;
    assert_eq!(back.status, 200);
    assert_eq!(project(&ctx).await, published);
}

/// The page has what its script needs, and begins with the change once there is
/// something online. The field for the address is there either way.
#[tokio::test]
async fn the_page_begins_with_the_change() {
    let ctx = workspace().await;
    let page = || async { output_html(dev_get(&ctx, "/b/dev/online").await).await };
    let at = |html: &str, part: &str| html.find(part).unwrap_or_else(|| panic!("{part}: {html}"));

    let first = page().await;
    assert!(!first.contains("Your site is online"), "{first}");
    assert!(at(&first, "id=\"online-step-3\"") < at(&first, "id=\"online-hand-over\""));
    assert!(first.contains("&quot;online&quot;:null"), "{first}");

    let began = project(&ctx).await["started_at"].clone();
    patch(&ctx, &began, online(BAKERY, 4, TUESDAY)).await;
    let then = page().await;
    assert!(at(&then, "Your site is online") < at(&then, "id=\"online-hand-over\""));
    assert!(at(&then, "id=\"online-hand-over\"") < at(&then, "id=\"online-step-3\""));
    assert!(then.contains("&quot;version&quot;:4"), "{then}");
    assert!(then.contains("value=\"https://bakery.example\""), "{then}");
    assert!(!then.contains("Go to step 3"), "{then}");
    for html in [first, then] {
        assert_eq!(html.matches("id=\"online-address\"").count(), 1);
        assert_eq!(html.matches("id=\"online-hand-over\"").count(), 1);
    }
}

/// The address is set by what its user does on the page, and by nothing that
/// an assistant calls.
#[tokio::test]
async fn no_tool_sets_the_address() {
    assert!(!SELECTIONS
        .iter()
        .any(|(_, _, path, ..)| path.starts_with(PROJECT)));
    for offer in Offer::ALL {
        let ctx = offering(offer).await;
        let tools = output_json(dev_get(&ctx, "/b/dev/api/tools.json").await).await;
        assert!(!tools.to_string().contains(PROJECT), "{offer:?}");
    }
}

#[tokio::test]
async fn only_a_signed_in_workspace_of_pages_has_it() {
    let everything = offering(Offer::Everything).await;
    let pages = workspace().await;
    for action in ["retrieve", "update"] {
        let asked = |ctx: TestContext, msg| async move {
            let body = json!({"started_at": "", "online": online(BAKERY, 1, MONDAY)});
            collect_http_response(ctx.dispatch_resolved_json(msg, &body).await)
                .await
                .status
        };
        assert_eq!(
            asked(everything.clone(), admin_msg(action, PROJECT)).await,
            404
        );
        let stranger = collect_http_response(pages.request(anon_msg(action, PROJECT)).await).await;
        assert!([401, 403].contains(&stranger.status), "{}", stranger.status);
    }
    let answer = collect_http_response(dev_get(&pages, PROJECT).await).await;
    assert!(answer
        .headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("cache-control") && value == "no-store"));
}
