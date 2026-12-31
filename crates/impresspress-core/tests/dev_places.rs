//! Where a site of pages can go online: `GET /b/dev/api/places` and the page
//! `/b/dev/online`, which say the same.
#![cfg(feature = "block-dev")]

use base64ct::{Base64, Encoding};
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
    let ctx = site(&[("contact.html", FORM), ("index.html", "hi")]).await;
    let places = places(&ctx).await;
    assert_eq!(
        order(&places),
        [("own_server", "yes"), ("download", "with_a_loss")]
    );
    assert_eq!(
        places["site"],
        json!({
            "files": 2,
            "bytes": FORM.len() + 2,
            "largest_file": FORM.len(),
            "has_contact_form": true,
            "leads_to_contact_form": [],
            "near_a_limit": [],
        })
    );
    assert_eq!(
        places["places"][1]["why"],
        "The pages work. The contact form does not: choose an e-mail link in its place, or leave \
         it out."
    );
}

/// What a download asks and what the page and the tool say it asks is one
/// answer. A link to the form is no form to replace, and neither is a form in a
/// page that a download leaves as it is.
#[tokio::test]
async fn no_choice_is_promised_that_a_download_does_not_offer() {
    const LINK: &str = "<a href=\"/b/contact/form\">Write to us</a>";
    for (content, has_form, leads) in [
        (FORM.as_bytes().to_vec(), true, false),
        (format!("{FORM}{LINK}").into(), true, true),
        (LINK.into(), false, true),
        ([LINK.as_bytes(), b"\xe9"].concat(), false, true),
        ([FORM.as_bytes(), b"\xe9"].concat(), false, true),
        (b"<impresspress-contact-form>".to_vec(), false, true),
        (b"hi \xe9".to_vec(), false, false),
    ] {
        let said = String::from_utf8_lossy(&content).into_owned();
        let ctx = sandbox().await;
        let file = json!({
            "path": "site/about.html",
            "content": Base64::encode_string(&content),
            "encoding": "base64",
            "expected_sha256": null,
        });
        let written = dev_post(
            &ctx,
            "/b/dev/api/files/write-batch",
            json!({ "files": [file] }),
        );
        assert_eq!(collect_http_response(written.await).await.status, 200);

        let form = output_json(dev_get(&ctx, "/b/dev/api/export/form").await).await;
        assert_eq!(form["pages"] == json!(["about.html"]), has_form, "{said}");

        let places = places(&ctx).await;
        assert_eq!(places["site"]["has_contact_form"], has_form, "{said}");
        let expected = if leads {
            json!(["about.html"])
        } else {
            json!([])
        };
        assert_eq!(places["site"]["leads_to_contact_form"], expected, "{said}");
        let page = text(&page(&ctx).await);
        assert_eq!(
            page.contains("\"Keep the contact form\""),
            has_form,
            "{page}"
        );
        assert_eq!(
            page.contains(
                "The contact form or a link to it in \"about.html\" leads nowhere there: change it \
                 first."
            ),
            leads,
            "{page}"
        );
        if has_form || leads {
            assert_eq!(
                order(&places),
                [("own_server", "yes"), ("download", "with_a_loss")],
                "{said}"
            );
        }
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

/// Also when a page before it has the form, which would be answer enough.
#[tokio::test]
async fn every_page_is_looked_into() {
    let ctx = site(&[("a.html", FORM), ("b.html", "hi")]).await;
    blobs::delete(&ctx, &blobs::sha256_hex(b"hi"))
        .await
        .expect("delete the content");
    let answer = collect_http_response(dev_get(&ctx, "/b/dev/api/places").await).await;
    assert_eq!(answer.status, 500);
    let said = String::from_utf8(answer.body).expect("text");
    assert!(said.contains("the content of site/b.html"), "{said}");
}

/// The browser on the computer has a site too, the example. Who comes with a
/// zip must not publish that one.
#[tokio::test]
async fn whoever_comes_from_another_device_is_told_to_take_their_zip() {
    let ctx = site(&[("contact.html", FORM)]).await;
    let page = text(&page(&ctx).await);
    for on_the_phone in [
        "Does your site run already, on this computer or at an address that starts with https://? \
         Go to step 3",
        "Does the program run on another device? Then the address has to start with https://. \
         Without that, take the zip along.",
        "On the computer, open impresspress.org/build, press \"Put it online\" and follow \
         steps 1 and 2. The site you see there is an example, not yours.",
        "Can only that computer open it? Download your site here, choose \"Keep the contact form\" \
         and take the zip along.",
    ] {
        assert!(page.contains(on_the_phone), "{on_the_phone}: {page}");
    }
    let step = "3. Bring your site thereDid you make your site on another device, such as your \
                phone? Then this browser does not have it. Take the zip that you brought, as it \
                says below.The address of your site";
    assert!(page.contains(step), "{page}");
    let next = places(&ctx).await["places"][0]["next"]
        .as_str()
        .expect("a text")
        .to_string();
    assert!(
        next.contains(
            "its browser does not have this site: they download it here first with \"Keep the \
             contact form\", and press \"Open a zip\" at their site."
        ),
        "{next}"
    );
}

/// Who comes back with a change needs the field for the address, and nothing
/// that comes before it.
#[tokio::test]
async fn whose_site_runs_already_goes_straight_to_the_last_step() {
    let ctx = site(&[("contact.html", FORM)]).await;
    let html = page(&ctx).await;
    let link = html
        .find(
            "at an address that starts with https://? <a href=\"#online-step-3\">Go to step 3</a>",
        )
        .expect("the way there");
    assert!(link < html.find("<p>You need:</p>").expect("what is needed"));
    assert!(html.contains("<h3 id=\"online-step-3\">3. Bring your site there</h3>"));
}

/// Every press on the way is the person's, and so are the key and the address.
#[tokio::test]
async fn an_assistant_hears_what_its_user_does_themselves() {
    let ctx = site(&[("index.html", "hi")]).await;
    let next = places(&ctx).await["places"][1]["next"].to_string();
    for said in [
        "press \\\"Put it online\\\"",
        "there they type the key, look at the pages and press \\\"Publish\\\"",
        "your user's alone: do not ask for them. The address and each press are theirs too.",
    ] {
        assert!(next.contains(said), "{said}: {next}");
    }
}

/// The first way is the button, and the zip the one after it. The field has no
/// name, so without the script nothing that is typed there goes anywhere.
#[tokio::test]
async fn the_site_is_handed_over_and_the_zip_is_another_way() {
    let ctx = site(&[("index.html", "hi")]).await;
    let html = page(&ctx).await;
    let at = |part: &str| html.find(part).unwrap_or_else(|| panic!("{part}: {html}"));
    assert!(at("id=\"online-bring\"") < at("Another way: with a zip"));
    let form = &html[at("<form id=\"online-hand-over\"")..at("</form>")];
    assert!(form.contains("value=\"http://localhost:8090\""), "{form}");
    for absent in [" name=", " action="] {
        assert!(!form.contains(absent), "{form}");
    }

    let nothing_yet = page(&sandbox().await).await;
    assert!(!nothing_yet.contains("online-hand-over"), "{nothing_yet}");
}

#[tokio::test]
async fn the_links_of_the_page_come_from_the_settings() {
    let mut ctx = site(&[("index.html", "hi")]).await;
    let html = page(&ctx).await;
    for link in [
        "curl -L https://github.com/impresspress/impresspress/releases/latest/download/\
         impresspress-linux-amd64.tar.gz | tar xz\n./impresspress site<",
        "href=\"https://impresspress.org/docs/cli/\"",
        "open impresspress.org/build, press",
    ] {
        assert!(html.contains(link), "{link}: {html}");
    }
    ctx.set_config(PROGRAM_URL_KEY, "https://example.com/program/");
    ctx.set_config(WEBSITE_URL_KEY, "https://example.org");
    let html = page(&ctx).await;
    for link in [
        "curl -L https://example.com/program/impresspress-linux-amd64.tar.gz |",
        "href=\"https://example.org/docs/quickstart/\"",
        "open example.org/build, press",
    ] {
        assert!(html.contains(link), "{link}: {html}");
    }

    // What is no clean address gets into neither a link nor a line to paste.
    ctx.set_config(PROGRAM_URL_KEY, "https://example.com/a;id");
    ctx.set_config(WEBSITE_URL_KEY, "javascript:alert(1)");
    let html = page(&ctx).await;
    assert!(!html.contains(";id"), "{html}");
    assert!(!html.contains("javascript:"), "{html}");
    assert!(html.contains("href=\"https://impresspress.org/docs/cli/\""));
}
