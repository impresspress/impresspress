#![cfg(feature = "block-site")]
//! Publishing a site with its key, over HTTP: what the owner's page asks for,
//! and what a visitor gets.

use std::collections::BTreeSet;

use chrono::{Duration, SecondsFormat, Utc};
use impresspress_core::{
    blocks::site::{
        config::{MAX_FILES_KEY, MAX_FILE_KB_KEY, MAX_SITE_MB_KEY},
        store::{self, FOLDER},
        versions, SiteBlock, SiteShared,
    },
    util::{json_map, sha256_hex},
};
use serde_json::{json, Value};
use wafer_block::http_codec::HttpResponseParts;
use wafer_core::clients::database as db;

mod site_over_http;
use site_over_http::*;

const VERSIONS: &str = "/b/site/api/versions";
const CHECK: &str = "/b/site/api/check";

/// The files of a site, as path and content.
type Files<'a> = &'a [(&'a str, &'a str)];

const FIRST: Files<'_> = &[("index.html", "first page"), ("style.css", "the style")];
const SECOND: Files<'_> = &[("index.html", "second page"), ("style.css", "the style")];

/// `files` as the page names them.
fn list(files: Files<'_>) -> Value {
    files
        .iter()
        .map(|(path, content)| {
            json!({
                "path": path,
                "sha256": sha256_hex(content.as_bytes()),
                "size": content.len(),
            })
        })
        .collect()
}

fn files<'a>(paths: &'a [String], contents: &'a [String]) -> Vec<(&'a str, &'a str)> {
    let paths = paths.iter().map(String::as_str);
    paths.zip(contents.iter().map(String::as_str)).collect()
}

fn file_address(content: &str) -> String {
    format!("/b/site/api/files/{}", sha256_hex(content.as_bytes()))
}

fn strings(value: &Value) -> Vec<&str> {
    let list = value.as_array().expect("a list").iter();
    list.map(|one| one.as_str().expect("a text")).collect()
}

impl Browser {
    async fn check(&mut self, site: &Site, files: &Value) -> Value {
        let body = json!({ "files": files });
        let answer = self.ask(site, "POST", CHECK, &body).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
        json(&answer)
    }

    async fn put(&mut self, site: &Site, content: &str) -> HttpResponseParts {
        let address = file_address(content);
        self.ask(site, "PUT", &address, &json!(content)).await
    }

    async fn post(&mut self, site: &Site, base: i64, files: &Value) -> HttpResponseParts {
        let body = json!({ "base": base, "files": files });
        self.ask(site, "POST", VERSIONS, &body).await
    }

    /// Everything the page does: check, send what is missing, publish.
    async fn publish(&mut self, site: &Site, base: i64, files: Files<'_>) -> Value {
        let check = self.check(site, &list(files)).await;
        assert_eq!(check["refused"], json!([]));
        assert_eq!(check["live"], base);
        for sha256 in strings(&check["missing"]) {
            let of_it = |(_, content): &&(&str, &str)| sha256_hex(content.as_bytes()) == sha256;
            let (_, content) = files.iter().find(of_it).expect("one of them");
            let sent = self.put(site, content).await;
            assert_eq!((sent.status, sent.body.len()), (204, 0), "{}", text(&sent));
        }
        let published = self.post(site, base, &list(files)).await;
        assert_eq!(published.status, 201, "{}", text(&published));
        assert_eq!(headers(&published, "Cache-Control"), ["no-store"]);
        json(&published)
    }

    /// Undo the live version `base`, to bring back the version `to`.
    async fn undo(&mut self, site: &Site, base: i64, to: i64) -> HttpResponseParts {
        let body = json!({ "base": base, "to": to });
        self.ask(site, "POST", "/b/site/api/undo", &body).await
    }

    async fn online(&mut self, site: &Site) -> Value {
        let answer = self.ask(site, "GET", VERSIONS, &Value::Null).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        json(&answer)
    }
}

/// What a visitor gets.
async fn page(site: &Site, path: &str) -> (u16, String) {
    let visitor = [("Host", "bakery.example")];
    let answer = send(site, "GET", path, &visitor, &Value::Null).await;
    (answer.status, text(&answer))
}

fn is_outdated(answer: &HttpResponseParts, live: &Value) {
    assert_eq!(answer.status, 409, "{}", text(answer));
    assert_eq!(json(answer), json!({ "error": "outdated", "live": live }));
}

/// The sentences a publication is refused with.
fn refusal(answer: &HttpResponseParts) -> Vec<String> {
    assert_eq!(answer.status, 400, "{}", text(answer));
    let answer = json(answer);
    assert_eq!(answer["error"], "refused");
    let why = strings(&answer["refused"]).into_iter().map(String::from);
    why.collect()
}

// ---------------------------------------------------------------------------
// There and back
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_site_is_published_changed_and_undone_over_http() {
    let (site, mut owner) = Site::with_key_1().await;
    let limits = json!({
        "max_files": 100, "max_site_bytes": 10 * 1024 * 1024, "max_file_bytes": 512 * 1024,
    });
    assert_eq!(
        owner.online(&site).await,
        json!({ "live": null, "undo_to": null, "limits": limits, "new_messages": 0 })
    );
    let check = owner.check(&site, &list(FIRST)).await;
    assert_eq!(
        check,
        json!({
            "live": 0,
            "added": ["index.html", "style.css"],
            "changed": [],
            "removed": [],
            "missing": [sha256_hex(b"first page"), sha256_hex(b"the style")],
            "refused": [],
        })
    );

    let first = owner.publish(&site, 0, FIRST).await;
    assert_eq!(
        first,
        json!({
            "number": 1,
            "published_at": first["published_at"],
            "back_to": 0,
            "files": list(FIRST),
        })
    );
    assert_eq!(page(&site, "/").await, (200, "first page".into()));

    // One file changed: only that one is sent.
    let changed: Files<'_> = &[("index.html", "second page"), ("new.html", "the style")];
    let check = owner.check(&site, &list(changed)).await;
    assert_eq!(
        check,
        json!({
            "live": 1,
            "added": ["new.html"],
            "changed": ["index.html"],
            "removed": ["style.css"],
            "missing": [sha256_hex(b"second page")],
            "refused": [],
        })
    );
    let second = owner.publish(&site, 1, changed).await;
    assert_eq!(page(&site, "/").await, (200, "second page".into()));
    let undo_to = json!({ "number": 1, "published_at": first["published_at"], "back_to": 0 });
    assert_eq!(
        owner.online(&site).await,
        json!({ "live": second, "undo_to": undo_to, "limits": limits, "new_messages": 0 })
    );

    let undone = owner.undo(&site, 2, 1).await;
    assert_eq!(undone.status, 201, "{}", text(&undone));
    assert_eq!(json(&undone)["files"], list(FIRST));
    assert_eq!(page(&site, "/").await, (200, "first page".into()));
    assert_eq!(
        owner.online(&site).await,
        json!({ "live": json(&undone), "undo_to": null, "limits": limits, "new_messages": 0 })
    );
    refuses(&owner.undo(&site, 3, 1).await, 409, "nothing_to_undo");
}

#[tokio::test]
async fn an_outdated_version_is_refused_and_says_which_is_live() {
    let (site, mut owner) = Site::with_key_1().await;
    owner.publish(&site, 0, FIRST).await;
    let second = owner.publish(&site, 1, SECOND).await;
    let late: Files<'_> = &[("index.html", "the style")];
    for base in [0, 1, 3] {
        is_outdated(&owner.post(&site, base, &list(late)).await, &second);
    }
    assert_eq!(page(&site, "/").await, (200, "second page".into()));
}

#[tokio::test]
async fn pressing_undo_twice_on_one_page_undoes_once() {
    let (site, mut owner) = Site::with_key_1().await;
    for (base, page) in [(0, "one"), (1, "two"), (2, "three")] {
        owner.publish(&site, base, &[("index.html", page)]).await;
    }
    let undo_to = owner.online(&site).await["undo_to"].clone();
    assert_eq!(undo_to["back_to"], 1);
    let undone = owner.undo(&site, 3, 2).await;
    assert_eq!(undone.status, 201);
    // By this whoever did not get the answer knows that it was this undo.
    assert_eq!(json(&undone)["number"], 4);
    assert_eq!(json(&undone)["back_to"], undo_to["back_to"]);
    // Version 3 is not kept any more, so its number is free, as 10 is.
    for base in [3, 2, 9] {
        is_outdated(&owner.undo(&site, base, 2).await, &json(&undone));
    }
    assert_eq!(page(&site, "/").await, (200, "two".into()));
}

impl Site {
    /// Put something else in the place of the file with `content`.
    async fn damage(&self, content: &str) {
        let sha256 = sha256_hex(content.as_bytes());
        self.ctx
            .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &sha256, b"garbage", "x/y")
            .await
            .expect("damage it");
    }
}

/// A site at version 3. All three have the same style.
async fn with_three_versions() -> (Site, Browser) {
    let (site, mut owner) = Site::with_key_1().await;
    for (base, page) in [(0, "one"), (1, "two"), (2, "three")] {
        let files = [("index.html", page), ("style.css", "the style")];
        owner.publish(&site, base, &files).await;
    }
    (site, owner)
}

/// The list says beforehand which version it will be, and changes nothing.
#[tokio::test]
async fn undo_steps_over_a_version_with_a_damaged_file() {
    let (site, mut owner) = with_three_versions().await;
    assert_eq!(owner.online(&site).await["undo_to"]["number"], 2);
    site.damage("two").await;
    let address = file_address("two");
    let read = owner.ask(&site, "GET", &address, &Value::Null).await;
    refuses(&read, 503, "unreadable");

    let files = async || format!("{:?}", site.rows(store::TABLE).await);
    let before = files().await;
    assert_eq!(owner.online(&site).await["undo_to"]["number"], 1);
    assert_eq!(files().await, before);

    let undone = owner.undo(&site, 3, 1).await;
    assert_eq!(undone.status, 201, "{}", text(&undone));
    assert_eq!(json(&undone)["back_to"], 0);
    assert_eq!(page(&site, "/").await, (200, "one".into()));
}

/// Nobody has read the damaged file yet. Undo does, before anything goes
/// online, and what is online already it does not read. Then it asks for the
/// owner's yes to the version before.
#[tokio::test]
async fn undo_reads_what_it_brings_back() {
    let (site, mut owner) = with_three_versions().await;
    site.damage("two").await;
    let read_before = site.ctx.storage_reads().len();
    let live = owner.online(&site).await["live"].clone();
    let no_version = json!({ "base": 3 });
    let answer = owner.ask(&site, "POST", "/b/site/api/undo", &no_version);
    refuses(&answer.await, 400, "not_understood");
    let other = owner.undo(&site, 3, 2).await;
    assert_eq!(other.status, 409, "{}", text(&other));
    let reads = site.ctx.storage_reads().split_off(read_before);
    let read: Vec<_> = reads.iter().filter_map(|r| r.rsplit('/').next()).collect();
    assert_eq!(read, [sha256_hex(b"two"), sha256_hex(b"one")]);
    let online = owner.online(&site).await;
    assert_eq!(online["live"], live);
    assert_eq!(online["undo_to"]["number"], 1);
    let undo_to = json!({ "error": "another_version", "undo_to": online["undo_to"] });
    assert_eq!(json(&other), undo_to);
    assert_eq!(page(&site, "/").await, (200, "three".into()));
    assert_eq!(owner.undo(&site, 3, 1).await.status, 201);
    assert_eq!(page(&site, "/").await, (200, "one".into()));

    // And with no whole version left, the site stays.
    let (site, mut owner) = with_three_versions().await;
    for content in ["one", "two"] {
        site.damage(content).await;
    }
    let live = owner.online(&site).await["live"].clone();
    refuses(&owner.undo(&site, 3, 2).await, 409, "damaged");
    let online = owner.online(&site).await;
    assert_eq!((&online["live"], &online["undo_to"]), (&live, &Value::Null));
    assert_eq!(page(&site, "/").await, (200, "three".into()));
}

/// The page cannot send a file of an earlier version, so it is told something
/// else than when one of its own is missing.
#[tokio::test]
async fn undo_to_a_damaged_version_says_so_and_leaves_the_site() {
    let (site, mut owner) = Site::with_key_1().await;
    owner.publish(&site, 0, FIRST).await;
    let second = owner.publish(&site, 1, SECOND).await;
    site.damage("first page").await;
    // Whoever reads it finds that out.
    let address = file_address("first page");
    let read = owner.ask(&site, "GET", &address, &Value::Null).await;
    refuses(&read, 503, "unreadable");

    refuses(&owner.undo(&site, 2, 1).await, 409, "damaged");
    assert_eq!(owner.online(&site).await["live"], second);
    assert_eq!(page(&site, "/").await, (200, "second page".into()));

    // The same file sent again puts it right.
    assert_eq!(owner.put(&site, "first page").await.status, 204);
    assert_eq!(owner.undo(&site, 2, 1).await.status, 201);
    assert_eq!(page(&site, "/").await, (200, "first page".into()));
}

/// What is online is shown, also when nothing before it can be.
#[tokio::test]
async fn an_earlier_version_that_cannot_be_read_does_not_hide_the_live_one() {
    let (site, mut owner) = Site::with_key_1().await;
    owner.publish(&site, 0, FIRST).await;
    let second = owner.publish(&site, 1, SECOND).await;
    let rows = site.rows(versions::TABLE).await;
    let first = rows.iter().find(|row| row.data["number"] == 1);
    let damage = json_map(json!({ "files": "no list" }));
    db::update(&site.ctx, versions::TABLE, &first.expect("it").id, damage)
        .await
        .expect("damage it");
    let online = owner.online(&site).await;
    assert_eq!(online["live"], second);
    assert_eq!(online["undo_to"], Value::Null);
}

#[tokio::test]
async fn publishing_again_after_a_lost_answer_is_not_outdated() {
    let (site, mut owner) = Site::with_key_1().await;
    owner.publish(&site, 0, FIRST).await;
    let second = owner.publish(&site, 1, SECOND).await;
    // The order of the list is no difference.
    let again: Files<'_> = &[SECOND[1], SECOND[0]];
    for base in [1, 2, 0] {
        let same = owner.post(&site, base, &list(again)).await;
        assert_eq!(same.status, 200, "{}", text(&same));
        assert_eq!(json(&same), second);
    }
    assert_eq!(site.rows(versions::TABLE).await.len(), 2);

    // The same content at another address is another site.
    let moved: Files<'_> = &[("index.html", "second page"), ("a.css", "the style")];
    assert_eq!(owner.publish(&site, 2, moved).await["number"], 3);
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_rules_hold_at_the_check_and_again_at_publishing() {
    const MIB: u64 = 1024 * 1024;
    let (site, mut owner) = Site::with_key_1().await;
    let first = owner.publish(&site, 0, FIRST).await;
    let file = |path: String, size: u64| {
        let sha256 = sha256_hex(path.as_bytes());
        json!({ "path": path, "sha256": sha256, "size": size })
    };
    let pages = |count: u64, size: u64| -> Vec<Value> {
        (0..count)
            .map(|n| file(format!("{n}.html"), size))
            .collect()
    };
    let too_large = [pages(20, MIB / 2), vec![file("a.txt".into(), 1)]].concat();
    for (files, why) in [
        (vec![], "A site has at least one file."),
        (vec![file("run.js".into(), 1)], "run.js is not one of those"),
        (pages(101, 1), "at most 100 files"),
        (too_large, "The limit is 10 MB."),
        (vec![file("a.pdf".into(), MIB)], "at most 512 KB"),
    ] {
        let files = Value::from(files);
        let check = owner.check(&site, &files).await;
        assert_eq!(check["missing"], json!([]), "{why}");
        let [named] = strings(&check["refused"])[..] else {
            panic!("{why}: {}", check["refused"])
        };
        assert!(named.contains(why), "{named}");
        // Without a look at the check.
        assert_eq!(refusal(&owner.post(&site, 1, &files).await), [named]);
    }
    assert_eq!(owner.online(&site).await["live"], first);
}

/// Nothing else is said about a list that is too long, so nothing else is
/// looked at.
#[tokio::test]
async fn too_many_files_are_refused_for_that_alone() {
    let (site, mut owner) = Site::with_key_1().await;
    let paths: Vec<_> = (0..101).map(|n| format!("b/{n}.js")).collect();
    let contents = vec!["x".to_string(); 101];
    let files = list(&files(&paths, &contents));
    let why = ["A site holds at most 100 files."];
    let check = owner.check(&site, &files).await;
    assert_eq!(check["refused"], json!(why));
    assert_eq!(refusal(&owner.post(&site, 0, &files).await), why);
}

#[tokio::test]
async fn sizes_are_the_stored_ones() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(owner.put(&site, "first page").await.status, 204);
    let mut files = list(&FIRST[..1]);
    files[0]["size"] = json!(1);
    let why = "index.html has 10 bytes and not 1.";
    let check = owner.check(&site, &files).await;
    assert_eq!(check["refused"], json!([why]));
    assert_eq!(refusal(&owner.post(&site, 0, &files).await), [why]);
    assert_eq!(site.rows(versions::TABLE).await.len(), 0);
}

#[tokio::test]
async fn raised_limits_hold_everywhere() {
    let (site, mut owner) = Site::with_key_1_and(&[
        (MAX_FILES_KEY, "600"),
        (MAX_SITE_MB_KEY, "20"),
        (MAX_FILE_KB_KEY, "1024"),
    ])
    .await;
    let limits = json!({
        "max_files": 600, "max_site_bytes": 20 * 1024 * 1024, "max_file_bytes": 1024 * 1024,
    });
    assert_eq!(owner.online(&site).await["limits"], limits);

    // Eleven files of 1 MiB, and 589 with the same page.
    let large: Vec<_> = (0..11)
        .map(|n| format!("{n:x}").repeat(1024 * 1024))
        .collect();
    let paths: Vec<_> = (0..601).map(|n| format!("{n}.html")).collect();
    let contents = large.iter().map(|page| &page[..1024 * 1024]);
    let contents = contents.chain(std::iter::repeat("a page"));
    let files: Vec<_> = paths.iter().map(String::as_str).zip(contents).collect();
    owner.publish(&site, 0, &files[..600]).await;
    assert_eq!(page(&site, "/0.html").await, (200, large[0].clone()));

    let check = owner.check(&site, &list(&files)).await;
    assert_eq!(check["refused"], json!(["A site holds at most 600 files."]));
    let more = "x".repeat(1024 * 1024 + 1);
    refuses(&owner.put(&site, &more).await, 413, "too_large");
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bytes_under_another_fingerprint_are_refused() {
    let (site, mut owner) = Site::with_key_1().await;
    for address in [
        file_address("something else"),
        file_address("a page")
            .to_uppercase()
            .replace("/B/SITE/API/FILES", "/b/site/api/files"),
        "/b/site/api/files/a".to_string(),
    ] {
        let sent = owner.ask(&site, "PUT", &address, &json!("a page")).await;
        refuses(&sent, 400, "other_content");
    }
    assert_eq!(site.rows(store::TABLE).await.len(), 0);
}

#[tokio::test]
async fn a_file_larger_than_a_file_can_be_is_refused() {
    let (site, mut owner) = Site::with_key_1().await;
    let largest = "x".repeat(512 * 1024);
    refuses(
        &owner.put(&site, &format!("{largest}x")).await,
        413,
        "too_large",
    );
    assert_eq!(owner.put(&site, &largest).await.status, 204);
    assert_eq!(site.rows(store::TABLE).await.len(), 1);

    // A file has to fit in the site too.
    let settings = [(MAX_SITE_MB_KEY, "1"), (MAX_FILE_KB_KEY, "2048")];
    let (site, mut owner) = Site::with_key_1_and(&settings).await;
    let more = "x".repeat(1024 * 1024 + 1);
    refuses(&owner.put(&site, &more).await, 413, "too_large");
}

/// The disk is full, or the site has kept as much as it may.
#[tokio::test]
async fn a_file_without_room_for_it_is_refused() {
    let (site, mut owner) = Site::with_key_1().await;
    site.ctx.fill_storage_after(0, "no space left on device");
    refuses(&owner.put(&site, "a page").await, 507, "no_room");
    site.ctx.free_storage();
    assert_eq!(owner.put(&site, "a page").await.status, 204);

    // Beside a version that cannot be read no old file is deleted.
    let settings = [(MAX_SITE_MB_KEY, "1"), (MAX_FILE_KB_KEY, "1024")];
    let (site, mut owner) = Site::with_key_1_and(&settings).await;
    owner.publish(&site, 0, FIRST).await;
    owner.publish(&site, 1, SECOND).await;
    let rows = site.rows(versions::TABLE).await;
    let first = rows.iter().find(|row| row.data["number"] == 1);
    let damage = json_map(json!({ "files": "no list" }));
    db::update(&site.ctx, versions::TABLE, &first.expect("it").id, damage)
        .await
        .expect("damage it");
    let megabyte = |n: usize| format!("{n:04}{}", "x".repeat(1024 * 1024 - 4));
    for n in 0..22 {
        assert_eq!(owner.put(&site, &megabyte(n)).await.status, 204, "{n}");
    }
    refuses(&owner.put(&site, &megabyte(22)).await, 507, "no_room");
}

/// A page that stays open while a large site is sent keeps its first files.
#[tokio::test]
async fn a_file_sent_again_is_wanted_from_now() {
    let (site, mut owner) = Site::with_key_1().await;
    let contents = ["sent again", "checked again", "left"];
    for content in contents {
        assert_eq!(owner.put(&site, content).await.status, 204);
        let long_ago = Utc::now() - Duration::hours(23);
        let long_ago = long_ago.to_rfc3339_opts(SecondsFormat::Micros, true);
        let sha256 = sha256_hex(content.as_bytes());
        let wanted = json_map(json!({ "wanted_at": long_ago }));
        db::update(&site.ctx, store::TABLE, &sha256, wanted)
            .await
            .expect("make it old");
    }
    assert_eq!(owner.put(&site, contents[0]).await.status, 204);
    let checked = list(&[("index.html", contents[1])]);
    assert_eq!(owner.check(&site, &checked).await["missing"], json!([]));

    let later = Utc::now() + Duration::hours(2);
    store::clean_up(&site.ctx, &SiteShared::default(), later)
        .await
        .expect("clean up");
    let rows = site.rows(store::TABLE).await;
    let kept: BTreeSet<_> = rows.into_iter().map(|row| row.id).collect();
    let wanted = contents[..2].iter().map(|page| sha256_hex(page.as_bytes()));
    assert_eq!(kept, wanted.collect());
}

#[tokio::test]
async fn unfinished_uploads_do_not_pile_up_and_block_nobody() {
    let (site, mut owner) = Site::with_key_1().await;
    // Eighteen files of 512 KiB are 9 MiB.
    let contents = |name: char| -> Vec<String> {
        (0..18)
            .map(|n| format!("{name}{n:02}{}", "x".repeat(512 * 1024 - 3)))
            .collect()
    };
    let paths: Vec<_> = (0..18).map(|n| format!("{n}.html")).collect();
    let online = contents('0');
    owner.publish(&site, 0, &files(&paths, &online)).await;
    for name in ['a', 'b', 'c'] {
        for content in contents(name) {
            assert_eq!(owner.put(&site, &content).await.status, 204);
        }
    }
    let rows = site.rows(store::TABLE).await;
    assert_eq!(
        rows.len(),
        18 + 20,
        "those of one site, beside the live one"
    );

    let new = contents('d');
    owner.publish(&site, 1, &files(&paths, &new)).await;
    assert_eq!(page(&site, "/17.html").await, (200, new[17].clone()));
    assert_eq!(owner.undo(&site, 2, 1).await.status, 201);
    for (path, content) in paths.iter().zip(&online) {
        let (status, shown) = page(&site, &format!("/{path}")).await;
        assert!(status == 200 && shown == *content, "{path}");
    }
}

#[tokio::test]
async fn a_file_of_no_kept_version_is_not_handed_out() {
    let (site, mut owner) = Site::with_key_1().await;
    owner.publish(&site, 0, FIRST).await;
    owner.publish(&site, 1, SECOND).await;
    assert_eq!(owner.put(&site, "on its way").await.status, 204);
    for content in ["first page", "second page"] {
        let address = file_address(content);
        let file = owner.ask(&site, "GET", &address, &Value::Null).await;
        assert_eq!((file.status, text(&file)), (200, content.to_string()));
        // It is content of the site at an address of the program.
        let kind = headers(&file, "Content-Type");
        assert_eq!(kind, ["application/octet-stream"]);
        assert_eq!(headers(&file, "X-Content-Type-Options"), ["nosniff"]);
        assert_eq!(headers(&file, "Cache-Control"), ["no-store"]);
    }
    for content in ["on its way", "never sent"] {
        let address = file_address(content);
        let file = owner.ask(&site, "GET", &address, &Value::Null).await;
        refuses(&file, 404, "no_file");
    }

    // Undone, the second version is not kept.
    assert_eq!(owner.undo(&site, 2, 1).await.status, 201);
    let address = file_address("second page");
    let file = owner.ask(&site, "GET", &address, &Value::Null).await;
    refuses(&file, 404, "no_file");
}

// ---------------------------------------------------------------------------
// What is sent
// ---------------------------------------------------------------------------

/// An answer says that a body was not understood, and nothing that is in it.
#[tokio::test]
async fn a_body_that_cannot_be_read_is_not_quoted() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut no_fingerprint = list(FIRST);
    no_fingerprint[1]["sha256"] = json!("../secret");
    for address in [CHECK, VERSIONS, "/b/site/api/undo"] {
        for body in [
            json!("{\"secret"),
            json!({ "base": "secret", "files": "secret" }),
            json!({ "files": [{ "path": "secret" }] }),
        ] {
            let answer = owner.ask(&site, "POST", address, &body).await;
            refuses(&answer, 400, "not_understood");
        }
        let mut headers = owner.headers();
        headers.retain(|(name, _)| *name != "Content-Type");
        headers.push(("Content-Type", "text/plain"));
        let body = json!({ "base": 0, "files": list(FIRST) });
        let answer = send(&site, "POST", address, &headers, &body).await;
        refuses(&answer, 415, "not_json");
    }
    for address in [CHECK, VERSIONS] {
        let body = json!({ "base": 0, "files": no_fingerprint });
        let answer = owner.ask(&site, "POST", address, &body).await;
        refuses(&answer, 400, "not_understood");
    }
}

/// A site that is online stays so, whatever the rules say of it now.
#[tokio::test]
async fn a_site_online_with_names_that_are_refused_now_goes_on() {
    let (site, mut owner) = Site::with_key_1().await;
    let named: Files<'_> = &[("A.html", "large"), ("a.html", "small"), ("a?.html", "why")];
    owner.publish(&site, 0, FIRST).await;
    owner.publish(&site, 1, SECOND).await;
    // As a version from before the rule has them.
    let rows = site.rows(versions::TABLE).await;
    let first = rows.iter().find(|row| row.data["number"] == json!(1));
    let first = first.expect("version 1");
    for (_, content) in named {
        assert_eq!(owner.put(&site, content).await.status, 204);
    }
    let files = json_map(json!({ "files": list(named).to_string() }));
    db::update(&site.ctx, versions::TABLE, &first.id, files)
        .await
        .expect("change the version");

    assert_eq!(owner.undo(&site, 2, 1).await.status, 201);
    assert_eq!(page(&site, "/A.html").await, (200, "large".into()));
    assert_eq!(page(&site, "/a.html").await, (200, "small".into()));
    assert_eq!(page(&site, "/a%3F.html").await, (200, "why".into()));

    // The same pages again, from a download: nothing changes, and a file that
    // is lost can be sent.
    let mut mixed = list(named);
    mixed.as_array_mut().expect("a list").reverse();
    let check = owner.check(&site, &mixed).await;
    assert_eq!(
        (&check["refused"], &check["missing"]),
        (&json!([]), &json!([]))
    );
    assert_eq!(owner.post(&site, 0, &mixed).await.status, 200);

    let more = [named, &[("b.html", "new")]].concat();
    let refused = owner.check(&site, &list(&more)).await["refused"].clone();
    assert_eq!(strings(&refused).len(), 2, "{refused}");
}

/// A computer from Apple stores the name of a file with an accent of its own,
/// and what is written into a page has the letter as one.
#[tokio::test]
async fn an_address_means_the_file_in_either_form_of_unicode() {
    let (site, mut owner) = Site::with_key_1().await;
    let files: Files<'_> = &[
        ("cafe\u{301}.html", "two characters"),
        ("t\u{e9}/index.html", "one"),
        ("cafe.html", "no accent"),
    ];
    owner.publish(&site, 0, files).await;
    for (address, content) in [
        ("/caf%C3%A9.html", "two characters"),
        ("/cafe%CC%81.html", "two characters"),
        ("/caf%C3%A9", "two characters"),
        ("/t%C3%A9/", "one"),
        ("/te%CC%81/", "one"),
        ("/cafe", "no accent"),
    ] {
        assert_eq!(
            page(&site, address).await,
            (200, content.into()),
            "{address}"
        );
    }
    assert_eq!(page(&site, "/caf%C3%A8.html").await.0, 404);
}
