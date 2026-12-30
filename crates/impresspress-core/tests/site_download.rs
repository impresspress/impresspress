#![cfg(feature = "block-site")]
//! The site as a zip for its owner, with or without the messages.

use std::io::{Cursor, Read};

use impresspress_core::{
    blocks::{
        contact::service,
        site::{
            store::{self, FOLDER},
            versions::{self, FileEntry},
            SiteBlock, SiteShared,
        },
    },
    util::sha256_hex,
};
use serde_json::{json, Value};
use wafer_block::http_codec::HttpResponseParts;

mod site_over_http;
use site_over_http::*;

const DOWNLOAD: &str = "/b/site/download";
const WITH_MESSAGES: &str = "/b/site/download?messages=1";
const MESSAGES: &str = "/b/site/api/messages";

/// The files of a site, as path and content.
type Files<'a> = &'a [(&'a str, &'a [u8])];

const PAGES: Files<'_> = &[
    ("caf\u{e9} & more.html", b"<h1>Caf\xc3\xa9</h1>"),
    ("images/dot.png", &[0, 159, 146, 150, 13, 10]),
    (
        "index.html",
        b"<h1>Bakery</h1>\r\n<h1>Bakery</h1>\r\n<h1>Bakery</h1>\r\n",
    ),
];

async fn publish(site: &Site, files: Files<'_>) {
    let shared = SiteShared::default();
    let mut list = Vec::new();
    for (path, bytes) in files {
        let sha256 = sha256_hex(bytes);
        let stored = store::put(&site.ctx, &shared, &sha256, bytes).await;
        stored.expect("store a file");
        list.push(FileEntry {
            path: path.to_string(),
            sha256,
            size: bytes.len() as u64,
        });
    }
    let base = versions::live(&site.ctx).await.expect("read it");
    let base = base.map_or(0, |live| live.number);
    let published = versions::publish(&site.ctx, &shared, base, list).await;
    published.expect("the database works").expect("publish");
}

fn message(n: usize) -> Value {
    json!({
        "name": format!("Visitor {n}"),
        "email": "ann@example.test",
        "message": format!("Text {n}\n<b>\u{1f370}</b>"),
        "created_at": format!("2026-05-01T{:02}:{:02}:00+00:00", n / 60, n % 60),
    })
}

/// Messages `count` down to 1: the newest first.
async fn take_in(owner: &mut Browser, site: &Site, count: usize) -> Vec<Value> {
    let messages: Vec<Value> = (1..=count).rev().map(message).collect();
    for some in messages.chunks(100) {
        let body = json!({ "messages": some });
        let answer = owner.ask(site, "POST", MESSAGES, &body).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
    }
    messages
}

/// The entries of the zip at `address`, by name.
async fn unzipped(owner: &mut Browser, site: &Site, address: &str) -> Vec<(String, Vec<u8>)> {
    let answer = owner.ask(site, "GET", address, &Value::Null).await;
    assert_eq!(answer.status, 200, "{}", text(&answer));
    assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
    assert_eq!(headers(&answer, "Content-Type"), ["application/zip"]);
    assert_eq!(headers(&answer, "X-Content-Type-Options"), ["nosniff"]);
    assert_eq!(
        headers(&answer, "Content-Disposition"),
        ["attachment; filename=\"site.zip\""]
    );
    entries(&answer)
}

fn entries(answer: &HttpResponseParts) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&answer.body)).expect("a zip");
    (0..zip.len())
        .map(|n| {
            let mut entry = zip.by_index(n).expect("an entry");
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).expect("read it");
            let name = entry.name().expect("a name").into_owned();
            (name, bytes)
        })
        .collect()
}

fn names(entries: &[(String, Vec<u8>)]) -> Vec<&str> {
    entries.iter().map(|(name, _)| name.as_str()).collect()
}

fn entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    let entry = entries.iter().find(|(it, _)| it == name);
    &entry.unwrap_or_else(|| panic!("no {name}")).1
}

fn as_json(entries: &[(String, Vec<u8>)], name: &str) -> Value {
    serde_json::from_slice(entry(entries, name)).expect("JSON")
}

fn has_the_pages(entries: &[(String, Vec<u8>)], folder: &str) {
    for (path, bytes) in PAGES {
        assert_eq!(entry(entries, &format!("{folder}{path}")), *bytes, "{path}");
    }
}

/// A site that knows its address.
async fn bakery() -> (Site, Browser) {
    Site::with_key_1_and(&[("WAFER_RUN_SHARED__FRONTEND_URL", BAKERY)]).await
}

#[tokio::test]
async fn the_zip_holds_the_live_pages_byte_for_byte() {
    let (site, mut owner) = bakery().await;
    publish(&site, &[("old.html", b"gone by then")]).await;
    publish(&site, PAGES).await;
    let zip = unzipped(&mut owner, &site, DOWNLOAD).await;
    assert_eq!(
        names(&zip),
        [
            "README.txt",
            "impresspress-site.json",
            "caf\u{e9} & more.html",
            "images/dot.png",
            "index.html",
        ]
    );
    has_the_pages(&zip, "");
    let about = as_json(&zip, "impresspress-site.json");
    let expected = json!({
        "format": 1, "pages": "", "readme": true, "address": BAKERY, "version": 2
    });
    assert_eq!(about, expected);
}

#[tokio::test]
async fn without_the_tick_no_message_is_in_it() {
    let (site, mut owner) = Site::with_key_1().await;
    publish(&site, PAGES).await;
    take_in(&mut owner, &site, 1).await;
    for address in [
        DOWNLOAD,
        "/b/site/download?messages=0",
        "/b/site/download?messages=",
        "/b/site/download?message=1",
    ] {
        let zip = unzipped(&mut owner, &site, address).await;
        assert_eq!(names(&zip).len(), 2 + PAGES.len(), "{address}");
        for (name, bytes) in &zip {
            let text = String::from_utf8_lossy(bytes);
            assert!(
                !text.contains("Visitor") && !text.contains("ann@"),
                "{name}"
            );
        }
        let read_me = String::from_utf8_lossy(entry(&zip, "README.txt"));
        assert!(!read_me.contains("messages.json"), "{read_me}");
    }
}

#[tokio::test]
async fn with_messages_the_pages_are_in_a_folder_of_their_own() {
    let (site, mut owner) = Site::with_key_1().await;
    publish(&site, PAGES).await;
    let messages = take_in(&mut owner, &site, 2).await;
    let zip = unzipped(&mut owner, &site, WITH_MESSAGES).await;
    assert_eq!(
        names(&zip),
        [
            "README.txt",
            "impresspress-site.json",
            "messages.json",
            "site/caf\u{e9} & more.html",
            "site/images/dot.png",
            "site/index.html",
        ]
    );
    has_the_pages(&zip, "site/");
    assert_eq!(as_json(&zip, "impresspress-site.json")["pages"], "site/");
    assert_eq!(
        as_json(&zip, "messages.json"),
        json!({ "messages": messages })
    );

    // In this order: how to put it on a web host, the form, the messages.
    let read_me = String::from_utf8_lossy(entry(&zip, "README.txt")).into_owned();
    let place = |words: &str| {
        read_me
            .find(words)
            .unwrap_or_else(|| panic!("{words}: {read_me}"))
    };
    let order = ["web host", "contact form", "messages.json"].map(place);
    assert!(order.is_sorted(), "{read_me}");
}

/// The list has at most a hundred on a page.
#[tokio::test]
async fn all_messages_are_in_it_not_a_page_of_them() {
    let (site, mut owner) = Site::with_key_1().await;
    publish(&site, PAGES).await;
    for (count, expected) in [(100, 100), (201, 201)] {
        let messages = take_in(&mut owner, &site, count).await;
        assert_eq!(messages.len(), expected);
        let zip = unzipped(&mut owner, &site, WITH_MESSAGES).await;
        assert_eq!(
            as_json(&zip, "messages.json"),
            json!({ "messages": messages })
        );
    }
}

#[tokio::test]
async fn a_sites_own_readme_stays() {
    for own in ["README.txt", "readme.TXT", "Readme.txt/a.html"] {
        let (site, mut owner) = Site::with_key_1().await;
        publish(&site, &[(own, b"mine")]).await;
        let zip = unzipped(&mut owner, &site, DOWNLOAD).await;
        assert_eq!(names(&zip), ["impresspress-site.json", own]);
        assert_eq!(entry(&zip, own), b"mine");
        assert_eq!(as_json(&zip, "impresspress-site.json")["readme"], false);

        let zip = unzipped(&mut owner, &site, WITH_MESSAGES).await;
        assert_eq!(entry(&zip, &format!("site/{own}")), b"mine");
        assert!(entry(&zip, "README.txt").starts_with(b"Your site"));
        assert_eq!(as_json(&zip, "impresspress-site.json")["readme"], true);
    }
}

#[tokio::test]
async fn a_download_needs_the_session() {
    let (site, mut owner) = Site::with_key_1().await;
    let nothing = owner.ask(&site, "GET", DOWNLOAD, &Value::Null).await;
    refuses(&nothing, 404, "nothing_online");
    publish(&site, PAGES).await;
    for address in [DOWNLOAD, WITH_MESSAGES] {
        let mut stranger = Browser::at(BAKERY);
        let answer = stranger.ask(&site, "GET", address, &Value::Null).await;
        refuses(&answer, 401, "signed_out");
    }
    owner
        .ask(&site, "DELETE", "/b/site/api/session", &Value::Null)
        .await;
    let answer = owner.ask(&site, "GET", DOWNLOAD, &Value::Null).await;
    refuses(&answer, 401, "signed_out");
}

#[tokio::test]
async fn a_download_changes_nothing() {
    let (site, mut owner) = Site::with_key_1().await;
    publish(&site, PAGES).await;
    take_in(&mut owner, &site, 2).await;
    let rows = async || {
        let tables = impresspress_core::blocks::site::TABLES;
        let mut all = Vec::new();
        for table in tables.into_iter().chain([service::TABLE]) {
            let rows = site.rows(table).await.into_iter();
            all.extend(rows.map(|row| (row.id, row.data)));
        }
        all
    };
    let before = rows().await;
    for address in [DOWNLOAD, WITH_MESSAGES] {
        unzipped(&mut owner, &site, address).await;
    }
    assert!(before == rows().await);
}

/// A zip without it would be taken for the whole site.
#[tokio::test]
async fn a_damaged_file_stops_the_download_and_is_named() {
    let (site, mut owner) = Site::with_key_1().await;
    publish(&site, PAGES).await;
    let (path, bytes) = PAGES[1];
    let store = async |content: &[u8]| {
        let name = sha256_hex(bytes);
        let stored = site
            .ctx
            .storage_put(SiteBlock::BLOCK_NAME, FOLDER, &name, content, "x/y")
            .await;
        stored.expect("write to the store");
    };
    store(b"garbage").await;
    for address in [DOWNLOAD, WITH_MESSAGES] {
        let answer = owner.ask(&site, "GET", address, &Value::Null).await;
        assert_eq!(answer.status, 503);
        assert_eq!(
            json(&answer),
            json!({ "error": "unreadable", "path": path })
        );
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
    }
    store(bytes).await;
    has_the_pages(&unzipped(&mut owner, &site, DOWNLOAD).await, "");
}

/// The page that opens a zip is tested with these two
/// (`ui/assets/test/unzip.test.mjs`), so they are what a site makes. To make
/// them anew, run this with `BLESS=1`.
#[tokio::test]
async fn the_zips_that_the_page_is_tested_with_are_ours() {
    let (site, mut owner) = bakery().await;
    publish(&site, PAGES).await;
    take_in(&mut owner, &site, 2).await;
    for (address, name) in [
        (DOWNLOAD, "ours.zip"),
        (WITH_MESSAGES, "ours-with-messages.zip"),
    ] {
        let answer = owner.ask(&site, "GET", address, &Value::Null).await;
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/ui/assets/test/fixtures")
            .join(name);
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&file, &answer.body).expect("write the zip");
        }
        let kept = std::fs::read(&file).expect("read the zip");
        assert!(kept == answer.body, "{name} is not what a site makes");
    }
}
