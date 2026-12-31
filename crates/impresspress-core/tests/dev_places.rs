//! Where a site of pages can go online: `GET /b/dev/api/places` and the page
//! `/b/dev/online`, which say the same.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::dev::{
        blobs,
        online::{PROGRAM_URL_KEY, WEBSITE_URL_KEY},
        test_support::{dev_get, dev_post, FakeControl},
        Offer,
    },
    test_support::{output_html, output_json, TestContext},
};
use serde_json::{json, Value};
use wafer_block::http_codec::collect_http_response;

const FORM: &str = "<impresspress-contact-form></impresspress-contact-form>";

async fn sandbox() -> TestContext {
    TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), Offer::Pages)
        .await
}

/// A sandbox with these files under `site/`.
async fn site(files: &[(&str, &str)]) -> TestContext {
    let ctx = sandbox().await;
    // As many as one call takes.
    for files in files.chunks(64) {
        let files: Vec<Value> = files
            .iter()
            .map(|(path, content)| {
                json!({"path": format!("site/{path}"), "content": content, "expected_sha256": null})
            })
            .collect();
        let written = dev_post(
            &ctx,
            "/b/dev/api/files/write-batch",
            json!({ "files": files }),
        );
        let written = collect_http_response(written.await).await;
        assert_eq!(written.status, 200, "{:?}", String::from_utf8(written.body));
    }
    ctx
}

async fn places(ctx: &TestContext) -> Value {
    output_json(dev_get(ctx, "/b/dev/api/places").await).await
}

async fn page(ctx: &TestContext) -> String {
    output_html(dev_get(ctx, "/b/dev/online").await).await
}

/// The text of a page, as it is read.
fn text(html: &str) -> String {
    let html = html
        .split_once("<body")
        .and_then(|(_, body)| body.split_once('>'))
        .map_or(html, |(_, body)| body);
    regex::Regex::new("<[^>]*>")
        .expect("a pattern")
        .replace_all(html, "")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// Each place with whether the site fits there.
fn order(places: &Value) -> Vec<(&str, &str)> {
    let word = |value: &'_ Value| -> &str { value.as_str().expect("a word").to_owned().leak() };
    places["places"]
        .as_array()
        .expect("places")
        .iter()
        .map(|place| (word(&place["place"]), word(&place["fits"])))
        .collect()
}

#[tokio::test]
async fn with_a_form_the_own_server_comes_first() {
    let link = "<a href=\"/b/contact/form\">Write to us</a>";
    for page in [FORM, link] {
        let ctx = site(&[("contact.html", page), ("index.html", "hi")]).await;
        let places = places(&ctx).await;
        assert_eq!(
            order(&places),
            [("own_server", "yes"), ("download", "with_a_loss")]
        );
        assert_eq!(
            places["site"],
            json!({
                "files": 2,
                "bytes": page.len() + 2,
                "largest_file": page.len(),
                "has_contact_form": true,
                "near_a_limit": [],
            })
        );
        assert_eq!(
            places["places"][1]["why"],
            "The pages work. The contact form does not: choose an e-mail link in its place, or \
             leave it out."
        );
    }
}

#[tokio::test]
async fn without_a_form_the_download_comes_first() {
    // Only a page shows the form.
    let ctx = site(&[("index.html", "hi"), ("notes.txt", FORM)]).await;
    let places = places(&ctx).await;
    assert_eq!(order(&places), [("download", "yes"), ("own_server", "yes")]);
    assert_eq!(places["site"]["has_contact_form"], false);
}

#[tokio::test]
async fn a_site_near_a_limit_says_which() {
    let names: Vec<String> = (0..81).map(|number| format!("{number}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "x")).collect();
    let ctx = site(&files).await;
    let places = places(&ctx).await;
    assert_eq!(places["site"]["near_a_limit"], json!(["81 of 100 files"]));
    let said = text(&page(&ctx).await);
    assert!(
        said.contains("It is near a limit: 81 of 100 files. More than that cannot be kept here."),
        "{said}"
    );
}

/// A person and their assistant read one answer.
#[tokio::test]
async fn the_page_and_the_tool_say_the_same() {
    for (content, about) in [
        (FORM, "Your site has 1 file, 1 KB, and a contact form."),
        ("hi", "Your site has 1 file, 1 KB."),
    ] {
        let ctx = site(&[("index.html", content)]).await;
        let places = places(&ctx).await;
        let said = text(&page(&ctx).await);
        assert!(said.contains(about), "{said}");
        let mut last = 0;
        for place in places["places"].as_array().expect("places") {
            let name = place["name"].as_str().expect("name");
            // In the same order.
            let at = said.find(name).unwrap_or_else(|| panic!("{name}: {said}"));
            assert!(at > last, "{name}: {said}");
            last = at;
            let needs = place["needs"].as_array().expect("needs");
            for sentence in needs.iter().chain([&place["why"]]) {
                let sentence = sentence.as_str().expect("a sentence");
                assert!(said[at..].contains(sentence), "{sentence}: {said}");
            }
        }
        // What to choose at the download, where it asks.
        assert_eq!(
            said.contains("choose \"Keep the contact form\""),
            content == FORM,
            "{said}"
        );
    }
}

#[tokio::test]
async fn no_place_is_named_that_does_not_exist() {
    let ctx = site(&[("index.html", FORM)]).await;
    let tool = places(&ctx).await.to_string();
    let page = text(&page(&ctx).await);
    for said in [tool, page] {
        let said = said.to_lowercase();
        for absent in ["cloudflare", "github hosting", "video", "sandbox"] {
            assert!(!said.contains(absent), "{absent}: {said}");
        }
    }
}

/// Before there is anything to put online, the page says what to do first.
#[tokio::test]
async fn a_site_without_files_is_said_to_be_one() {
    let ctx = sandbox().await;
    assert_eq!(places(&ctx).await["site"]["files"], 0);
    let said = text(&page(&ctx).await);
    assert!(
        said.contains("Your site has no files yet.Change this site first, then come back here."),
        "{said}"
    );
}

/// Whether a page that cannot be read has the form is not known, so nothing is
/// promised. The file is named, with what helps.
#[tokio::test]
async fn a_damaged_page_is_named_and_nothing_is_promised() {
    const SAID: &str = "Your site has to be put right before it can go online: the content of \
                        site/index.html is no longer stored. Write the file again, or delete it.";
    let ctx = site(&[("index.html", "hi")]).await;
    blobs::delete(&ctx, &blobs::sha256_hex(b"hi"))
        .await
        .expect("delete the content");
    let answer = collect_http_response(dev_get(&ctx, "/b/dev/api/places").await).await;
    assert_eq!(answer.status, 500);
    let answer: Value = serde_json::from_slice(&answer.body).expect("JSON");
    assert_eq!(answer["message"], SAID);
    let said = text(&page(&ctx).await);
    assert!(said.contains(SAID), "{said}");
    assert!(!said.contains("Everything works"), "{said}");
}

#[tokio::test]
async fn the_links_of_the_page_come_from_the_settings() {
    let mut ctx = site(&[("index.html", "hi")]).await;
    let html = page(&ctx).await;
    for link in [
        "curl -L https://github.com/impresspress/impresspress/releases/latest/download/\
         impresspress-linux-amd64.tar.gz | tar xz\n./impresspress site<",
        "href=\"https://impresspress.org/docs/cli/\"",
        "open impresspress.org/build and press",
    ] {
        assert!(html.contains(link), "{link}: {html}");
    }
    ctx.set_config(PROGRAM_URL_KEY, "https://example.com/program/");
    ctx.set_config(WEBSITE_URL_KEY, "https://example.org");
    let html = page(&ctx).await;
    for link in [
        "curl -L https://example.com/program/impresspress-linux-amd64.tar.gz |",
        "href=\"https://example.org/docs/quickstart/\"",
        "open example.org/build and press",
    ] {
        assert!(html.contains(link), "{link}: {html}");
    }
}
