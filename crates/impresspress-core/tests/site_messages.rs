#![cfg(feature = "block-site")]
//! The messages of the contact form, for the owner of a site: read and deleted
//! with the site's session, counted while they are new, and taken in from
//! another site.

use std::slice::from_ref;

use chrono::{Duration, Utc};
use impresspress_core::{blocks::contact::service, test_support::CapturedEvents};
use serde_json::{json, Value};
use wafer_block::http_codec::HttpResponseParts;

mod site_over_http;
use site_over_http::*;

const MESSAGES: &str = "/b/site/api/messages";
const SEEN: &str = "/b/site/api/seen";
const FORM: &str = "/b/contact/api/messages";

/// Something no visitor of a tame site would write.
const HOSTILE: &str = "<img src=x onerror=alert(1)>";

fn message(text: &str, created_at: &str) -> Value {
    json!({
        "name": "Ann",
        "email": "ann@example.test",
        "message": text,
        "created_at": created_at,
    })
}

/// `count` messages, one a minute, the first one newest.
fn messages(count: usize) -> Vec<Value> {
    let newest = Utc::now() - Duration::hours(1);
    let sent = |n: usize| newest - Duration::minutes(n as i64);
    (0..count)
        .map(|n| message(&format!("number {n}"), &sent(n).to_rfc3339()))
        .collect()
}

impl Browser {
    /// A page of the messages. `query` is what its address has behind `?`.
    async fn read(&mut self, site: &Site, query: &str) -> Value {
        let address = format!("{MESSAGES}?{query}");
        let answer = self.ask(site, "GET", &address, &Value::Null).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
        json(&answer)
    }

    /// How many messages are new, as the page "Your site" is told.
    async fn new_messages(&mut self, site: &Site) -> i64 {
        let answer = self
            .ask(site, "GET", "/b/site/api/versions", &Value::Null)
            .await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        json(&answer)["new_messages"].as_i64().expect("a number")
    }

    /// Say that these messages were on the page.
    async fn has_seen(&mut self, site: &Site, messages: &[&Value]) {
        let ids: Vec<_> = messages.iter().map(|it| &it["id"]).collect();
        let answer = self.ask(site, "POST", SEEN, &json!({ "ids": ids })).await;
        assert_eq!(answer.status, 204, "{}", text(&answer));
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
    }

    /// Delete `message`: whether it was there, and how many are left.
    async fn deletes(&mut self, site: &Site, message: &Value) -> (bool, i64) {
        let id = message["id"].as_str().expect("an id");
        let address = format!("{MESSAGES}/{id}");
        let answer = self.ask(site, "DELETE", &address, &Value::Null).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
        let answer = json(&answer);
        let deleted = answer["deleted"].as_bool().expect("yes or no");
        (deleted, answer["total"].as_i64().expect("a number"))
    }

    async fn take_in(&mut self, site: &Site, messages: &[Value]) -> HttpResponseParts {
        let body = json!({ "messages": messages });
        self.ask(site, "POST", MESSAGES, &body).await
    }

    /// Take `messages` in: how many were stored, and how many were known.
    async fn takes_in(&mut self, site: &Site, messages: &[Value]) -> (i64, i64) {
        let answer = self.take_in(site, messages).await;
        assert_eq!(answer.status, 200, "{}", text(&answer));
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
        let answer = json(&answer);
        let count = |name: &str| answer[name].as_i64().expect("a number");
        (count("stored"), count("known"))
    }
}

/// Send a message with the form of the site, as a visitor.
async fn write(site: &Site, text: &str) -> u16 {
    let mut body = message(text, "");
    body.as_object_mut()
        .expect("a message")
        .remove("created_at");
    let visitor = Browser::at(BAKERY);
    let answer = send(site, "POST", FORM, &visitor.headers(), &body).await;
    answer.status
}

fn texts(list: &Value) -> Vec<&str> {
    let messages = list["messages"].as_array().expect("messages").iter();
    messages
        .map(|it| it["message"].as_str().expect("a text"))
        .collect()
}

/// `wrong` is the place of each wrong message, and its fields.
fn wrong_messages(answer: &HttpResponseParts, wrong: &[(usize, &[&str])]) {
    assert_eq!(answer.status, 400, "{}", text(answer));
    let wrong = wrong.iter();
    let wrong: Value = wrong
        .map(|(index, fields)| json!({ "index": index, "fields": fields }))
        .collect();
    assert_eq!(
        json(answer),
        json!({ "error": "wrong_messages", "wrong": wrong })
    );
}

async fn count(site: &Site) -> usize {
    site.rows(service::TABLE).await.len()
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Through the sealed runtime, in which a block reaches only the blocks that
/// it names.
#[tokio::test]
async fn the_owner_reads_the_messages_with_the_sites_session() {
    let (site, mut owner) = Site::with_key_1().await;
    let none = owner.read(&site, "").await;
    assert_eq!((&none["messages"], &none["total"]), (&json!([]), &json!(0)));

    for text in ["first", HOSTILE] {
        assert_eq!(write(&site, text).await, 201);
    }
    let list = owner.read(&site, "").await;
    assert_eq!(texts(&list), [HOSTILE, "first"]);
    assert_eq!(list["total"], 2);
    let mut newest = list["messages"][0].clone();
    let newest = newest.as_object_mut().expect("a message");
    assert!(newest.remove("id").is_some() && newest.remove("created_at").is_some());
    let written = json!({
        "name": "Ann", "email": "ann@example.test", "message": HOSTILE, "seen_at": null,
    });
    assert_eq!(Value::Object(newest.clone()), written);

    let answer = owner.ask(&site, "GET", MESSAGES, &Value::Null).await;
    assert_eq!(headers(&answer, "Content-Type"), ["application/json"]);
}

/// Neither whether there are messages nor how many.
#[tokio::test]
async fn without_a_session_there_is_no_message() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut stranger = Browser::at(BAKERY);
    let mut answers = Vec::new();
    for _ in 0..2 {
        for (method, body) in [
            ("GET", Value::Null),
            ("POST", json!({ "messages": messages(1) })),
            ("POST", json!("no list at all")),
        ] {
            let answer = stranger.ask(&site, method, MESSAGES, &body).await;
            refuses(&answer, 401, "signed_out");
            answers.push(answer.body);
        }
        assert_eq!(write(&site, "private").await, 201);
    }
    answers.dedup();
    assert_eq!(answers.len(), 1);
    assert_eq!(count(&site).await, 1);

    // The site's cookie opens nothing of the contact form's own.
    for (method, address) in [
        ("GET", FORM.to_string()),
        ("POST", format!("{FORM}/import")),
    ] {
        let body = json!({ "messages": messages(1) });
        let answer = owner.ask(&site, method, &address, &body).await;
        assert_eq!(answer.status, 404, "{address}: {}", text(&answer));
        assert!(!text(&answer).contains("private"));
    }
    assert_eq!(count(&site).await, 1);
}

#[tokio::test]
async fn the_older_messages_are_a_page_further() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(owner.takes_in(&site, &messages(51)).await, (51, 0));
    let newest = owner.read(&site, "limit=50&offset=0").await;
    assert_eq!(texts(&newest).len(), 50);
    assert_eq!(texts(&newest)[0], "number 0");
    assert_eq!(newest["total"], 51);
    let oldest = owner.read(&site, "limit=50&offset=50").await;
    assert_eq!(texts(&oldest), ["number 50"]);
}

/// Each is on one page, also when many were sent at the same moment.
#[tokio::test]
async fn messages_of_the_same_moment_have_an_order() {
    let (site, mut owner) = Site::with_key_1().await;
    let sent: Vec<Value> = (0..20)
        .map(|n| message(&format!("number {n}"), "2026-05-01T09:30:00Z"))
        .collect();
    assert_eq!(owner.takes_in(&site, &sent).await, (20, 0));
    let list = owner.read(&site, "").await;
    let ids = list["messages"].as_array().expect("messages").iter();
    let ids: Vec<&str> = ids.map(|it| it["id"].as_str().expect("an id")).collect();
    let mut in_order = ids.clone();
    in_order.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(ids, in_order);
}

#[tokio::test]
async fn reading_changes_nothing() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "hello").await, 201);
    let before = site.rows(service::TABLE).await;
    let list = owner.read(&site, "").await;
    assert_eq!(owner.read(&site, "").await["messages"], list["messages"]);
    assert_eq!(owner.new_messages(&site).await, 1);
    let after = site.rows(service::TABLE).await;
    assert_eq!(before[0].data, after[0].data);
}

/// What is asked for after the last message of a page follows it, whatever was
/// deleted or came in since, also among messages of the same moment.
#[tokio::test]
async fn the_next_page_begins_after_the_last_message_that_is_here() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut sent = messages(6);
    for one in &mut sent[1..5] {
        one["created_at"] = json!("2026-05-01T09:30:00.25Z");
    }
    sent[5]["created_at"] = json!("2026-05-01T09:30:00Z");
    assert_eq!(owner.takes_in(&site, &sent).await, (6, 0));
    let all = owner.read(&site, "").await["messages"].clone();
    let all = all.as_array().expect("messages");
    let after = |last: &Value| {
        let part = |name: &str| last[name].as_str().expect("a text").replace('+', "%2B");
        format!("before={}&before_id={}", part("created_at"), part("id"))
    };
    for (n, last) in all.iter().enumerate() {
        let page = owner.read(&site, &format!("limit=2&{}", after(last))).await;
        let rest = &all[n + 1..];
        assert_eq!(page["messages"], json!(rest[..rest.len().min(2)]));
        assert_eq!(page["total"], 6, "of all pages");
    }

    // The last one here, and one before it, are deleted; another comes in.
    owner.deletes(&site, &all[0]).await;
    owner.deletes(&site, &all[2]).await;
    assert_eq!(write(&site, "just now").await, 201);
    let page = owner.read(&site, &after(&all[2])).await;
    assert_eq!(page["messages"], json!(all[3..]));
    assert_eq!(page["total"], 5);
}

// ---------------------------------------------------------------------------
// Deleting
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_deleted_message_is_gone_and_the_others_stay() {
    let (site, mut owner) = Site::with_key_1().await;
    for text in ["first", "second", "third"] {
        assert_eq!(write(&site, text).await, 201);
    }
    let list = owner.read(&site, "").await;
    let second = &list["messages"][1];
    assert_eq!(owner.deletes(&site, second).await, (true, 2));
    assert_eq!(texts(&owner.read(&site, "").await), ["third", "first"]);
    let rows = site.rows(service::TABLE).await;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.data["message"] != "second"));
    // Another tab, or the same one after an answer that got lost.
    assert_eq!(owner.deletes(&site, second).await, (false, 2));
    assert_eq!(count(&site).await, 2);
    assert_eq!(owner.new_messages(&site).await, 2);
}

/// It can be sent again, and a zip that holds it brings it back.
#[tokio::test]
async fn a_deleted_message_can_come_again() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "hello").await, 201);
    let kept = owner.read(&site, "").await["messages"][0].clone();
    owner.deletes(&site, &kept).await;
    assert_eq!(owner.takes_in(&site, from_ref(&kept)).await, (1, 0));
    assert_eq!(owner.new_messages(&site).await, 0);
    let back = owner.read(&site, "").await["messages"][0].clone();
    owner.deletes(&site, &back).await;
    assert_eq!(write(&site, "hello").await, 201);
    assert_eq!(owner.new_messages(&site).await, 1);
}

#[tokio::test]
async fn only_the_owner_on_the_sites_page_deletes_and_marks() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "hello").await, 201);
    let list = owner.read(&site, "").await;
    let message = &list["messages"][0];
    let id = message["id"].as_str().expect("an id");
    let address = format!("{MESSAGES}/{id}");
    let shown = json!({ "ids": [id] });
    let mut stranger = Browser::at(BAKERY);
    let mut elsewhere = owner.clone();
    elsewhere.origin = "https://elsewhere.example".into();
    for (method, address, body) in [
        ("DELETE", address.as_str(), &Value::Null),
        ("POST", SEEN, &shown),
    ] {
        let answer = stranger.ask(&site, method, address, body).await;
        refuses(&answer, 401, "signed_out");
        let mut from_there = elsewhere.headers();
        from_there.retain(|(name, _)| *name != "Sec-Fetch-Site" && *name != "Host");
        from_there.push(("Sec-Fetch-Site", "cross-site"));
        from_there.push(("Host", "bakery.example"));
        let answer = send(&site, method, address, &from_there, body).await;
        refuses(&answer, 403, "from_elsewhere");
    }
    // The contact form's own addresses are not there on a site.
    for (method, address) in [
        ("DELETE", format!("{FORM}/{id}")),
        ("POST", format!("{FORM}/seen")),
        ("GET", format!("{FORM}/new")),
    ] {
        let answer = owner.ask(&site, method, &address, &shown).await;
        assert_eq!(answer.status, 404, "{method} {address}: {}", text(&answer));
    }
    assert_eq!(count(&site).await, 1);
    assert_eq!(owner.new_messages(&site).await, 1);
}

// ---------------------------------------------------------------------------
// New ones
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_message_is_new_until_the_list_has_shown_it() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(owner.new_messages(&site).await, 0);
    for text in ["first", "second", "third"] {
        assert_eq!(write(&site, text).await, 201);
    }
    assert_eq!(owner.new_messages(&site).await, 3);
    let list = owner.read(&site, "").await;
    assert_eq!(owner.new_messages(&site).await, 3, "reading marks nothing");
    // The page has shown one of them. The one sent before it stays new too: it
    // can be further down, or have come in only now.
    let [_, second, first] = [0, 1, 2].map(|n| &list["messages"][n]);
    owner.has_seen(&site, &[second]).await;
    assert_eq!(owner.new_messages(&site).await, 2);
    owner.has_seen(&site, &[first]).await;
    assert_eq!(owner.new_messages(&site).await, 1);

    // The page that has the list open still knows which were new: they were
    // seen after it was read.
    let later = owner.read(&site, "").await;
    assert_eq!(texts(&later), ["third", "second", "first"]);
    let seen = |n: usize| later["messages"][n]["seen_at"].as_str();
    assert_eq!(seen(0), None);
    let read_at = list["listed_at"].as_str().expect("a time");
    assert!(seen(1).expect("seen") >= read_at && seen(2) >= seen(1));

    // Another tab says the same later: they keep their time. One that is not
    // there any more is no error.
    let gone = json!({ "id": "gone" });
    owner.has_seen(&site, &[first, second, &gone]).await;
    assert_eq!(owner.read(&site, "").await["messages"], later["messages"]);

    let mut other_device = Browser::at(BAKERY);
    let body = json!({ "key": key(1) });
    let answer = other_device
        .ask(&site, "POST", "/b/site/api/session", &body)
        .await;
    assert_eq!(answer.status, 204);
    assert_eq!(other_device.new_messages(&site).await, 1);
}

#[tokio::test]
async fn messages_of_another_site_are_never_new() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "from the form").await, 201);
    let mut sent = messages(3);
    // One that is dated later than all that is here.
    sent[0]["created_at"] = json!((Utc::now() + Duration::minutes(2)).to_rfc3339());
    // What the other site says about it does not count.
    sent[1]["seen_at"] = Value::Null;
    assert_eq!(owner.takes_in(&site, &sent).await, (3, 0));
    assert_eq!(owner.new_messages(&site).await, 1);
    let list = owner.read(&site, "").await;
    let new = list["messages"].as_array().expect("messages").iter();
    let new: Vec<_> = new.filter(|it| it["seen_at"].is_null()).collect();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0]["message"], "from the form");
}

#[tokio::test]
async fn a_list_of_ids_that_is_none_marks_nothing() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "hello").await, 201);
    let list = owner.read(&site, "").await;
    let id = &list["messages"][0]["id"];
    for body in [
        json!({}),
        json!({ "ids": [] }),
        json!({ "ids": id }),
        json!({ "ids": [id, 1] }),
        json!({ "ids": vec![id; 101] }),
        json!([id]),
        json!(HOSTILE),
    ] {
        let answer = owner.ask(&site, "POST", SEEN, &body).await;
        refuses(&answer, 400, "not_understood");
    }
    assert_eq!(owner.new_messages(&site).await, 1);
    owner.has_seen(&site, &[&list["messages"][0]; 100]).await;
    assert_eq!(owner.new_messages(&site).await, 0);
}

// ---------------------------------------------------------------------------
// Taking them in
// ---------------------------------------------------------------------------

#[tokio::test]
async fn messages_taken_in_keep_their_dates_and_their_order() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "here, just now").await, 201);
    let sent = [
        message("second", "2026-05-01T09:30:00.5Z"),
        message("fourth", "2025-12-31T23:59:59+00:00"),
        // 09:30 there, an hour after the one above.
        message("first", "2026-05-01T09:30:00-01:00"),
        message("third", "2026-05-01T09:30:00Z"),
    ];
    assert_eq!(owner.takes_in(&site, &sent).await, (4, 0));
    let list = owner.read(&site, "").await;
    let expected = ["here, just now", "first", "second", "third", "fourth"];
    assert_eq!(texts(&list), expected);
    let dates = list["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .skip(1);
    let dates: Vec<_> = dates.map(|it| it["created_at"].clone()).collect();
    let in_utc = [
        "2026-05-01T10:30:00+00:00",
        "2026-05-01T09:30:00.500+00:00",
        "2026-05-01T09:30:00+00:00",
        "2025-12-31T23:59:59+00:00",
    ];
    assert_eq!(json!(dates), json!(in_utc));
}

/// What one site lists, another takes in as it is.
#[tokio::test]
async fn taking_them_in_twice_stores_them_once() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(write(&site, "written here").await, 201);
    let own = owner.read(&site, "").await["messages"].clone();
    let own = own.as_array().expect("messages");
    assert_eq!(owner.takes_in(&site, own).await, (0, 1), "its own");

    let (other, mut there) = Site::with_key_1().await;
    let mut sent = messages(2);
    sent.push(own[0].clone());
    // Twice in one list too.
    sent.push(sent[0].clone());
    assert_eq!(there.takes_in(&other, &sent).await, (3, 1));
    assert_eq!(there.takes_in(&other, &sent).await, (0, 4));
    // The same words at another time are another message.
    let later = message("number 0", "2026-05-01T09:30:00Z");
    assert_eq!(there.takes_in(&other, &[later]).await, (1, 0));
    assert_eq!(count(&other).await, 4);
}

#[tokio::test]
async fn one_wrong_message_stores_none_of_its_batch() {
    let (site, mut owner) = Site::with_key_1().await;
    let wrong = [
        (json!({ "name": " " }), &["name"][..]),
        (json!({ "name": "n".repeat(101) }), &["name"]),
        (json!({ "email": HOSTILE }), &["email"]),
        (json!({ "message": "" }), &["message"]),
        (json!({ "message": "m".repeat(4_001) }), &["message"]),
        (json!({ "created_at": HOSTILE }), &["created_at"]),
        (json!({ "created_at": "2026-05-01" }), &["created_at"]),
        (
            json!({ "created_at": "0000-01-01T00:00:00+01:00" }),
            &["created_at"],
        ),
        (
            json!({ "name": "", "email": "", "message": "", "created_at": "" }),
            &["name", "email", "message", "created_at"],
        ),
    ];
    for (change, fields) in wrong {
        let mut sent = messages(3);
        let last = sent[2].as_object_mut().expect("a message");
        last.extend(change.as_object().expect("fields").clone());
        let answer = owner.take_in(&site, &sent).await;
        wrong_messages(&answer, &[(2, fields)]);
        assert_eq!(headers(&answer, "Cache-Control"), ["no-store"]);
        assert_eq!(count(&site).await, 0, "{change}");
    }
}

/// So that one more request without them is enough.
#[tokio::test]
async fn every_wrong_message_is_named_not_the_first_alone() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut sent = messages(4);
    sent[1]["email"] = json!("nobody");
    sent[3]["name"] = json!("");
    sent[3]["created_at"] = json!("yesterday");
    let answer = owner.take_in(&site, &sent).await;
    wrong_messages(&answer, &[(1, &["email"]), (3, &["name", "created_at"])]);
    assert_eq!(count(&site).await, 0);
    let right = [sent[0].clone(), sent[2].clone()];
    assert_eq!(owner.takes_in(&site, &right).await, (2, 0));
}

/// The clock of the other site can be a little ahead of this one's.
#[tokio::test]
async fn a_message_from_the_future_is_refused_and_one_of_a_fast_clock_is_not() {
    let (site, mut owner) = Site::with_key_1().await;
    let ahead = |minutes| (Utc::now() + Duration::minutes(minutes)).to_rfc3339();
    for minutes in [6, 24 * 60] {
        let sent = [message("soon", &ahead(minutes))];
        let answer = owner.take_in(&site, &sent).await;
        wrong_messages(&answer, &[(0, &["created_at"])]);
        assert_eq!(count(&site).await, 0);
    }
    let sent = [message("just now", &ahead(4))];
    assert_eq!(owner.takes_in(&site, &sent).await, (1, 0));
    assert_eq!(owner.takes_in(&site, &sent).await, (0, 1));
}

/// As the form keeps them: a name is one line, a line break one character.
#[tokio::test]
async fn a_message_taken_in_is_kept_as_the_form_keeps_it() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut sent = message(" one\r\ntwo\0 ", "2026-05-01T09:30:00Z");
    sent["name"] = json!("Ann\r\nBcc: x@example.test");
    assert_eq!(owner.takes_in(&site, &[sent]).await, (1, 0));
    let kept = owner.read(&site, "").await["messages"][0].clone();
    assert_eq!(kept["name"], "Ann  Bcc: x@example.test");
    assert_eq!(kept["message"], "one\ntwo");
}

/// What a visitor may send in an hour is for visitors.
#[tokio::test]
async fn after_the_import_the_same_visitor_can_still_write() {
    let (site, mut owner) = Site::with_key_1().await;
    assert_eq!(owner.takes_in(&site, &messages(100)).await, (100, 0));
    for n in 0..3 {
        assert_eq!(write(&site, &format!("hello {n}")).await, 201);
    }
    assert_eq!(write(&site, "hello 3").await, 429);
    assert_eq!(owner.takes_in(&site, &messages(1)).await, (1, 0));
}

#[tokio::test]
async fn an_import_has_1_to_100_messages_and_no_more_bytes_than_they_need() {
    let (site, mut owner) = Site::with_key_1().await;
    let not_understood = [
        json!({ "messages": [] }),
        json!({ "messages": messages(101) }),
        json!({ "messages": [{ "name": "Ann" }] }),
        json!({ "messages": HOSTILE }),
        json!([]),
        json!(HOSTILE),
    ];
    for body in not_understood {
        let answer = owner.ask(&site, "POST", MESSAGES, &body).await;
        refuses(&answer, 400, "not_understood");
    }

    let headers = owner.headers();
    let too_much = json!(" ".repeat(service::MAX_IMPORT_BYTES + 1));
    let answer = send(&site, "POST", MESSAGES, &headers, &too_much).await;
    refuses(&answer, 413, "too_large");
    // One that says it is too large is not read at all.
    let declared = (service::MAX_IMPORT_BYTES + 1).to_string();
    let mut large = headers.clone();
    large.push(("Content-Length", &declared));
    let answer = send(&site, "POST", MESSAGES, &large, &json!("")).await;
    refuses(&answer, 413, "too_large");

    let mut form = headers.clone();
    form.retain(|(name, _)| *name != "Content-Type");
    form.push(("Content-Type", "text/plain"));
    let body = json!({ "messages": messages(1) });
    let answer = send(&site, "POST", MESSAGES, &form, &body).await;
    refuses(&answer, 415, "not_json");
    assert_eq!(count(&site).await, 0);

    // A hundred of the longest, each character as JSON writes it at worst.
    let longest = "\\ud83d\\ude00".repeat(4_000);
    let one = |n: usize| {
        let time = (Utc::now() - Duration::minutes(n as i64 + 1)).to_rfc3339();
        let mut one = message("LONGEST", &time);
        one["name"] = json!("n".repeat(100));
        one.to_string().replace("LONGEST", &longest)
    };
    let all = (0..100).map(one).collect::<Vec<_>>().join(",");
    let body = json!(format!("{{\"messages\":[{all}]}}"));
    let answer = owner.ask(&site, "POST", MESSAGES, &body).await;
    assert_eq!(json(&answer), json!({ "stored": 100, "known": 0 }));
}

/// What a visitor wrote is personal: no log line and no refusal holds it.
#[tokio::test]
async fn nothing_of_a_message_is_logged_or_said_again() {
    const TEXT: &str = "The heating broke again";
    let (site, mut owner) = Site::with_key_1().await;
    let log = CapturedEvents::install();
    let good = message(TEXT, "2026-05-01T09:30:00Z");
    let late = message(TEXT, "3026-05-01T09:30:00Z");
    assert_eq!(owner.takes_in(&site, from_ref(&good)).await, (1, 0));
    for body in [
        json!({ "messages": [good, late] }),
        json!({ "messages": TEXT }),
        json!({ "messages": [{ "name": [TEXT] }] }),
        json!(TEXT),
    ] {
        let answer = owner.ask(&site, "POST", MESSAGES, &body).await;
        assert_eq!(answer.status, 400);
        assert!(!text(&answer).contains("heating"), "{}", text(&answer));
    }
    owner.read(&site, "").await;
    for event in log.events() {
        let line = format!("{:?}", event.fields);
        assert!(
            !line.contains("heating") && !line.contains("ann@"),
            "{line}"
        );
    }
}
