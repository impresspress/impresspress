#![cfg(feature = "block-contact")]
//! The contact form over HTTP: what a post is answered, what is kept of it
//! and who may read the messages.

use impresspress_core::{
    blocks::contact::{service, ContactBlock},
    config_vars::FRONTEND_URL_KEY,
    test_support::{admin_msg, anon_msg, auth_msg, CapturedEvents, TestContext},
};
use serde_json::{json, Value};
use wafer_block::{
    db::{Filter, FilterOp, ListOptions},
    http_codec::collect_http_response,
};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{Block, ErrorCode, InputStream, Message, OutputStream, WaferError};

const MESSAGES: &str = "/b/contact/api/messages";
const JSON: &str = "application/json";
const FORM: &str = "application/x-www-form-urlencoded";
/// What a browser asks for when a person submits a plain form.
const BROWSER: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

/// The visitor whose requests carry no other address.
const VISITOR: &str = "203.0.113.42";

/// An answer as the HTTP boundary sends it.
#[derive(Debug)]
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    async fn of(out: OutputStream) -> Self {
        let parts = collect_http_response(out).await;
        Self {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8(parts.body).expect("an answer is UTF-8"),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.body))
    }

    /// The seconds of `Retry-After`, which a refusal by a limit carries.
    fn retry_after(&self) -> u64 {
        self.header("Retry-After")
            .expect("a refusal by a limit says when to try again")
            .parse()
            .expect("Retry-After is a number of seconds")
    }
}

/// A post from a page of this site, with the headers a browser sends.
fn post(ip: &str, content_type: &str, accept: &str) -> Message {
    let mut msg = anon_msg("create", MESSAGES);
    for (key, value) in [
        ("http.header.content-type", content_type),
        ("http.header.accept", accept),
        ("http.header.host", "example.test"),
        ("http.header.origin", "https://example.test"),
        ("http.header.sec-fetch-site", "same-origin"),
        ("req.client.ip", ip),
    ] {
        msg.set_meta(key, value);
    }
    msg
}

/// Send `body` with `msg` to the block.
async fn send(block: &ContactBlock, ctx: &TestContext, msg: Message, body: &[u8]) -> Answer {
    Answer::of(
        block
            .handle(ctx, msg, InputStream::from_bytes(body.to_vec()))
            .await,
    )
    .await
}

/// The post of a script, from `ip`: JSON both ways.
async fn send_json(block: &ContactBlock, ctx: &TestContext, ip: &str, body: &Value) -> Answer {
    let body = serde_json::to_vec(body).expect("a JSON body");
    send(block, ctx, post(ip, JSON, JSON), &body).await
}

/// The post of a plain form, from `ip`: a page is the answer.
async fn send_form(
    block: &ContactBlock,
    ctx: &TestContext,
    ip: &str,
    fields: &[(&str, &str)],
) -> Answer {
    send(block, ctx, post(ip, FORM, BROWSER), &form_body(fields)).await
}

/// `fields` as a browser encodes a form.
fn form_body(fields: &[(&str, &str)]) -> Vec<u8> {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
        .into_bytes()
}

fn message(name: &str, email: &str, message: &str) -> Value {
    json!({ "name": name, "email": email, "message": message })
}

/// A message whose text is `subject`.
fn about(subject: &str) -> Value {
    message("Ann", "ann@example.test", subject)
}

async fn get(block: &ContactBlock, ctx: &TestContext, path: &str) -> Answer {
    send(block, ctx, anon_msg("retrieve", path), b"").await
}

/// The list as an administrator reads it.
async fn list(block: &ContactBlock, ctx: &TestContext, query: &[(&str, &str)]) -> Value {
    let mut msg = admin_msg("retrieve", MESSAGES);
    for (key, value) in query {
        msg.set_meta(format!("req.query.{key}"), *value);
    }
    let answer = send(block, ctx, msg, b"").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    answer.json()
}

/// Every stored row, column by column.
async fn stored(ctx: &TestContext) -> Vec<Record> {
    db::list(ctx, service::TABLE, &ListOptions::default())
        .await
        .expect("read the messages")
        .records
}

/// The texts of a list's messages, in its order.
fn texts(list: &Value) -> Vec<&str> {
    list["messages"]
        .as_array()
        .expect("messages is an array")
        .iter()
        .map(|row| row["message"].as_str().expect("message is text"))
        .collect()
}

#[tokio::test]
async fn a_message_is_stored_and_listed_newest_first() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    for subject in ["first", "second", "third"] {
        let answer = send_json(&block, &ctx, VISITOR, &about(subject)).await;
        assert_eq!(answer.status, 201, "{}", answer.body);
        assert_eq!(answer.json(), json!({ "received": true }));
    }

    let all = list(&block, &ctx, &[]).await;
    assert_eq!(all["total"], 3);
    assert_eq!(texts(&all), ["third", "second", "first"]);
    let newest = all["messages"][0].as_object().expect("a message");
    let mut names: Vec<&str> = newest.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["created_at", "email", "id", "message", "name", "seen_at"]
    );
    assert_eq!(newest["name"], "Ann");
    assert_eq!(newest["email"], "ann@example.test");
    chrono::DateTime::parse_from_rfc3339(newest["created_at"].as_str().expect("a time"))
        .expect("created_at is a time");

    let middle = list(&block, &ctx, &[("limit", "1"), ("offset", "1")]).await;
    assert_eq!(texts(&middle), ["second"]);
    assert_eq!(middle["total"], 3, "the total counts every message");
}

/// `limit` is 1 to 100 and 50 without it, whatever the address says.
#[tokio::test]
async fn a_page_of_the_list_holds_at_most_100() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    // Stored directly: more than a site takes in an hour.
    for n in 0..101 {
        let row = json!({
            "name": "Ann",
            "email": "ann@example.test",
            "message": format!("number {n}"),
            "content_hash": n.to_string(),
        });
        let Value::Object(row) = row else {
            unreachable!()
        };
        db::create(&ctx, service::TABLE, row.into_iter().collect())
            .await
            .expect("store a message");
    }
    for (limit, expected) in [("", 50), ("0", 1), ("7", 7), ("5000", 100), ("many", 50)] {
        let page = list(&block, &ctx, &[("limit", limit)]).await;
        assert_eq!(texts(&page).len(), expected, "limit={limit:?}");
        assert_eq!(page["total"], 101, "limit={limit:?}");
    }
}

#[tokio::test]
async fn each_field_is_checked_and_named() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let long_name = "n".repeat(101);
    let long_message = "m".repeat(4_001);
    let long_email = format!("{}@example.test", "a".repeat(250));
    let ok = ("Ann", "ann@example.test", "Hello");
    for (name, email, text, failed) in [
        ("", ok.1, ok.2, vec!["name"]),
        ("   ", ok.1, ok.2, vec!["name"]),
        (&long_name, ok.1, ok.2, vec!["name"]),
        ("\t\u{7}\r\n", ok.1, ok.2, vec!["name"]),
        (ok.0, "", ok.2, vec!["email"]),
        (ok.0, "a@", ok.2, vec!["email"]),
        (ok.0, "ann", ok.2, vec!["email"]),
        (ok.0, "ann@example", ok.2, vec!["email"]),
        (ok.0, "ann@example.test\u{0}", ok.2, vec!["email"]),
        (ok.0, &long_email, ok.2, vec!["email"]),
        (ok.0, ok.1, "", vec!["message"]),
        (ok.0, ok.1, " \r\n ", vec!["message"]),
        (ok.0, ok.1, &long_message, vec!["message"]),
        ("", "", "", vec!["name", "email", "message"]),
    ] {
        let answer = send_json(&block, &ctx, VISITOR, &message(name, email, text)).await;
        assert_eq!(answer.status, 400, "{failed:?}: {}", answer.body);
        assert_eq!(answer.json(), json!({ "fields": failed }));

        let page = send_form(
            &block,
            &ctx,
            VISITOR,
            &[("name", name), ("email", email), ("message", text)],
        )
        .await;
        assert_eq!(page.status, 400, "{failed:?}: a form is refused the same");
    }
    assert!(stored(&ctx).await.is_empty());
}

/// A body nothing can be read from names all three fields, and says nothing
/// about how it was read.
#[tokio::test]
async fn a_body_that_is_no_form_names_every_field() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let good = br#"{"name":"Ann","email":"ann@example.test","message":"Hello"}"#;
    for (content_type, body) in [
        (JSON, &b"{\"name\":\"Ann\","[..]),
        (JSON, b"[]"),
        (JSON, b"null"),
        (JSON, br#"{"name":["Ann"],"email":1,"message":{"a":"b"}}"#),
        (JSON, b""),
        (FORM, b""),
        ("text/plain", good),
        ("", good),
    ] {
        let answer = send(&block, &ctx, post(VISITOR, content_type, JSON), body).await;
        assert_eq!(answer.status, 400, "{content_type}: {}", answer.body);
        assert_eq!(
            answer.json(),
            json!({ "fields": ["name", "email", "message"] })
        );
    }
    assert!(stored(&ctx).await.is_empty());
}

#[tokio::test]
async fn a_field_nobody_defined_is_ignored() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let mut body = about("Hello");
    body["card_number"] = json!("4111 1111 1111 1111");
    let answer = send_json(&block, &ctx, VISITOR, &body).await;
    assert_eq!(answer.status, 201, "{}", answer.body);

    let rows = stored(&ctx).await;
    assert_eq!(rows.len(), 1);
    let row = serde_json::to_string(&rows[0].data).expect("a row is JSON");
    assert!(row.contains("Hello"), "the message itself is there: {row}");
    assert!(!row.contains("4111"), "{row}");
    assert!(!row.contains("card_number"), "{row}");
}

#[tokio::test]
async fn a_double_is_thanked_and_stored_once() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let first = message("Ann Lee", "ann@example.test", "Hello\nIs this open?");
    let again = message(
        " Ann  Lee ",
        "Ann@Example.test",
        "Hello  \r\n\r\nIs this open? ",
    );
    for body in [&first, &first, &again] {
        let answer = send_json(&block, &ctx, VISITOR, body).await;
        assert_eq!(answer.status, 201, "{}", answer.body);
        assert_eq!(answer.json(), json!({ "received": true }));
    }
    let rows = stored(&ctx).await;
    assert_eq!(rows.len(), 1);

    // Every one of the three fields makes another message of it.
    for (ip, other) in [
        (
            "198.51.100.1",
            message("Bo", "ann@example.test", "Hello\nIs this open?"),
        ),
        (
            "198.51.100.2",
            message("Ann Lee", "bo@example.test", "Hello\nIs this open?"),
        ),
        (
            "198.51.100.3",
            message("Ann Lee", "ann@example.test", "Hello"),
        ),
    ] {
        assert_eq!(send_json(&block, &ctx, ip, &other).await.status, 201);
    }
    assert_eq!(stored(&ctx).await.len(), 4);

    // The same words a day later are a new message.
    let a_day_ago =
        chrono::Utc::now() - chrono::Duration::seconds(service::DOUBLE_WINDOW_SECS as i64 + 60);
    db::update(
        &ctx,
        service::TABLE,
        &rows[0].id,
        [("created_at".to_string(), json!(a_day_ago.to_rfc3339()))].into(),
    )
    .await
    .expect("make the first message a day old");
    assert_eq!(
        send_json(&block, &ctx, "198.51.100.4", &first).await.status,
        201
    );
    assert_eq!(stored(&ctx).await.len(), 5);
}

#[tokio::test]
async fn the_fourth_message_in_an_hour_is_refused() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    for n in 1..=3 {
        let answer = send_json(&block, &ctx, VISITOR, &about(&format!("number {n}"))).await;
        assert_eq!(answer.status, 201, "message {n}: {}", answer.body);
    }
    let fourth = send_json(&block, &ctx, VISITOR, &about("number 4")).await;
    assert_eq!(fourth.status, 429, "{}", fourth.body);
    assert!((1..=3_600).contains(&fourth.retry_after()));
    assert_eq!(stored(&ctx).await.len(), 3);

    let other = send_json(&block, &ctx, "203.0.113.43", &about("number 4")).await;
    assert_eq!(other.status, 201, "another visitor may write");
}

#[tokio::test]
async fn a_site_takes_100_an_hour_from_all_visitors_together() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    for n in 1..=100 {
        let answer = send_json(
            &block,
            &ctx,
            &format!("198.51.100.{n}"),
            &about(&format!("number {n}")),
        )
        .await;
        assert_eq!(answer.status, 201, "message {n}: {}", answer.body);
    }
    let next = send_json(&block, &ctx, "198.51.100.101", &about("number 101")).await;
    assert_eq!(next.status, 429, "{}", next.body);
    assert!((1..=3_600).contains(&next.retry_after()));
    assert_eq!(stored(&ctx).await.len(), 100);
}

/// Only a program fills in the field of the plain form that nobody sees. It is
/// thanked like a person, and nothing is stored.
#[tokio::test]
async fn a_form_with_the_hidden_field_filled_is_thanked_and_stores_nothing() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let form = get(&block, &ctx, "/b/contact/form").await;
    for part in ["Leave this field empty", r#"name="leave_empty""#] {
        assert!(form.body.contains(part), "{part} in {}", form.body);
    }

    let send_with = async |leave_empty: &str| {
        let fields = [
            ("name", "Ann"),
            ("email", "ann@example.test"),
            ("message", "Buy this"),
            ("leave_empty", leave_empty),
        ];
        let page = send_form(&block, &ctx, VISITOR, &fields).await;
        assert_eq!(page.status, 303, "{}", page.body);
        assert_eq!(page.header("Location"), Some("/b/contact/sent"));
    };
    send_with("https://example.test").await;
    assert!(stored(&ctx).await.is_empty());

    // An empty one is what a person sends.
    send_with("").await;
    assert_eq!(stored(&ctx).await.len(), 1);
}

/// A password manager fills in a field called `website`, and a form of
/// somebody's own may ask for it. In JSON no field is hidden.
#[tokio::test]
async fn a_message_with_a_field_too_many_is_stored() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let fields = [
        ("name", "Ann"),
        ("email", "ann@example.test"),
        ("message", "A form with a website"),
        ("website", "https://example.test"),
    ];
    let page = send_form(&block, &ctx, VISITOR, &fields).await;
    assert_eq!(page.status, 303, "{}", page.body);
    for field in ["website", "leave_empty"] {
        let mut body = about(&format!("JSON with {field}"));
        body[field] = json!("https://example.test");
        let answer = send_json(&block, &ctx, VISITOR, &body).await;
        assert_eq!(answer.status, 201, "{field}: {}", answer.body);
    }
    assert_eq!(
        texts(&list(&block, &ctx, &[]).await),
        [
            "JSON with leave_empty",
            "JSON with website",
            "A form with a website"
        ]
    );
}

/// A post whose headers are what `change` makes of a post from this site.
async fn send_from(
    block: &ContactBlock,
    ctx: &TestContext,
    accept: &str,
    origin: &[(&str, &str)],
) -> Answer {
    let mut msg = post(VISITOR, JSON, accept);
    for header in ["origin", "referer", "sec-fetch-site"] {
        let value = origin
            .iter()
            .find(|(name, _)| *name == header)
            .map_or("", |(_, value)| *value);
        msg.set_meta(format!("http.header.{header}"), value);
    }
    let body = serde_json::to_vec(&about("From elsewhere")).expect("a JSON body");
    send(block, ctx, msg, &body).await
}

#[tokio::test]
async fn a_post_from_elsewhere_is_refused() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    for elsewhere in [
        &[("sec-fetch-site", "cross-site")][..],
        &[("sec-fetch-site", "same-site")],
        &[("origin", "https://elsewhere.test")],
        &[("origin", "null")],
        &[("referer", "https://elsewhere.test/page")],
        &[],
    ] {
        let answer = send_from(&block, &ctx, JSON, elsewhere).await;
        assert_eq!(answer.status, 403, "{elsewhere:?}: {}", answer.body);
        let page = send_from(&block, &ctx, BROWSER, elsewhere).await;
        assert_eq!(page.status, 403, "{elsewhere:?}: {}", page.body);
        assert!(
            !page.body.contains("From elsewhere"),
            "the page shows nothing a post from another site carried"
        );
    }
    assert!(stored(&ctx).await.is_empty());

    // A browser that sends no fetch metadata names this site in `Origin`.
    let answer = send_from(&block, &ctx, JSON, &[("origin", "https://example.test")]).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
}

/// A proxy in front of the site may put a name of its own in `Host`, here
/// `example.test`. On plain http a browser then says only which page a post
/// comes from, and a page at the site's address is the site's own. When the
/// address cannot be read, the post is refused, and not as one from elsewhere.
#[tokio::test]
async fn behind_a_proxy_a_post_from_the_sites_address_is_taken() {
    const ADDRESS: &str = "http://shop.lan";
    let ours = [("origin", ADDRESS)];
    let mut ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let answer = send_from(&block, &ctx, JSON, &ours).await;
    assert_eq!(answer.status, 403, "{}", answer.body);

    ctx.set_config(FRONTEND_URL_KEY, ADDRESS);
    for elsewhere in [
        ("origin", "http://elsewhere.test"),
        ("origin", "http://shop.lan.elsewhere.test"),
        ("origin", "http://shop.lan:8090"),
        ("origin", "null"),
        ("referer", "http://elsewhere.test/?at=http://shop.lan/"),
    ] {
        let answer = send_from(&block, &ctx, JSON, &[elsewhere]).await;
        assert_eq!(answer.status, 403, "{elsewhere:?}: {}", answer.body);
    }
    assert!(stored(&ctx).await.is_empty());

    let answer = send_from(&block, &ctx, JSON, &ours).await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    let mut form = post(VISITOR, FORM, BROWSER);
    form.set_meta("http.header.origin", ADDRESS);
    form.set_meta("http.header.sec-fetch-site", "");
    let fields = [
        ("name", "Ann"),
        ("email", "ann@example.test"),
        ("message", "With the plain form"),
    ];
    let answer = send(&block, &ctx, form, &form_body(&fields)).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    assert_eq!(stored(&ctx).await.len(), 2);

    ctx.refuse_config_reads_of(
        FRONTEND_URL_KEY,
        WaferError::new(ErrorCode::Unavailable, "no settings now"),
    );
    let answer = send_from(&block, &ctx, JSON, &ours).await;
    assert_eq!(answer.status, 503, "{}", answer.body);
}

#[tokio::test]
async fn a_refused_post_counts_against_nobody() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let trapped = [
        ("name", "Ann"),
        ("email", "ann@example.test"),
        ("message", "Buy this"),
        ("leave_empty", "https://example.test"),
    ];
    let first = about("number 1");
    assert_eq!(send_json(&block, &ctx, VISITOR, &first).await.status, 201);

    // More of each than the site takes in an hour.
    let too_large = vec![b'x'; service::MAX_BODY_BYTES + 1];
    for _ in 0..101 {
        for (body, status) in [(message("", "", ""), 400), (first.clone(), 201)] {
            assert_eq!(send_json(&block, &ctx, VISITOR, &body).await.status, status);
        }
        let answer = send_form(&block, &ctx, VISITOR, &trapped).await;
        assert_eq!(answer.status, 303);
        assert_eq!(send_from(&block, &ctx, JSON, &[]).await.status, 403);
        let answer = send(&block, &ctx, post(VISITOR, FORM, JSON), &too_large).await;
        assert_eq!(answer.status, 413);
    }

    for n in 2..=3 {
        let answer = send_json(&block, &ctx, VISITOR, &about(&format!("number {n}"))).await;
        assert_eq!(answer.status, 201, "message {n}: {}", answer.body);
    }
    assert_eq!(
        send_json(&block, &ctx, VISITOR, &about("number 4"))
            .await
            .status,
        429
    );
    assert_eq!(stored(&ctx).await.len(), 3);
}

#[tokio::test]
async fn a_body_over_64_kib_is_refused() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let mut body =
        br#"{"name":"Ann","email":"ann@example.test","message":"Hello","more":""#.to_vec();
    body.resize(service::MAX_BODY_BYTES - 2, b'x');
    body.extend_from_slice(b"\"}");
    assert_eq!(body.len(), 64 * 1_024);
    let answer = send(&block, &ctx, post(VISITOR, JSON, JSON), &body).await;
    assert_eq!(answer.status, 201, "64 KiB is taken: {}", answer.body);

    body.push(b' ');
    let answer = send(&block, &ctx, post(VISITOR, JSON, JSON), &body).await;
    assert_eq!(answer.status, 413, "{}", answer.body);

    // A length that says so is enough: the body is not read.
    let mut msg = post(VISITOR, JSON, JSON);
    msg.set_meta("http.header.content-length", body.len().to_string());
    let answer = send(&block, &ctx, msg, b"").await;
    assert_eq!(answer.status, 413, "{}", answer.body);

    let too_large = "x".repeat(service::MAX_BODY_BYTES);
    let page = send_form(&block, &ctx, VISITOR, &[("message", &too_large)]).await;
    assert_eq!(page.status, 413);
    assert!(
        page.body
            .contains("Your message is too long. Please keep it under 4,000 characters."),
        "{}",
        page.body
    );
}

/// The longest name, address and message there are, in characters that take
/// the most bytes: four each, and twelve in a form or as JSON escapes.
#[tokio::test]
async fn the_longest_message_passes_both_ways() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let name = "\u{1F600}".repeat(100);
    let email = format!("{}@example.test", "a".repeat(241));
    assert_eq!(email.len(), 254);
    let of = |last: char| format!("{}{last}", "\u{1F600}".repeat(3_999));

    let form = send_form(
        &block,
        &ctx,
        VISITOR,
        &[("name", &name), ("email", &email), ("message", &of('1'))],
    )
    .await;
    assert_eq!(form.status, 303, "{}", form.body);

    let answer = send_json(&block, &ctx, VISITOR, &message(&name, &email, &of('2'))).await;
    assert_eq!(answer.status, 201, "{}", answer.body);

    let escaped = format!(
        r#"{{"name":"{}","email":"{email}","message":"{}3"}}"#,
        r"\ud83d\ude00".repeat(100),
        r"\ud83d\ude00".repeat(3_999),
    );
    let answer = send(&block, &ctx, post(VISITOR, JSON, JSON), escaped.as_bytes()).await;
    assert_eq!(answer.status, 201, "{}", answer.body);

    let rows = stored(&ctx).await;
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row.data["name"], json!(name));
        let text = row.data["message"].as_str().expect("the message is text");
        assert_eq!(text.chars().count(), 4_000);
    }
}

/// A plain form sends every line break as two characters, a script as one:
/// the count and the double see one either way.
#[tokio::test]
async fn a_line_break_counts_once() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let lines = |ending: &str| format!("a{ending}").repeat(1_999) + "ab";
    assert_eq!(lines("\n").len(), 4_000);

    let form = send_form(
        &block,
        &ctx,
        VISITOR,
        &[
            ("name", "Ann"),
            ("email", "ann@example.test"),
            ("message", &lines("\r\n")),
        ],
    )
    .await;
    assert_eq!(form.status, 303, "{}", form.body);
    let answer = send_json(&block, &ctx, VISITOR, &about(&lines("\n"))).await;
    assert_eq!(answer.status, 201, "{}", answer.body);

    let rows = stored(&ctx).await;
    assert_eq!(rows.len(), 1, "one message, sent twice");
    assert_eq!(rows[0].data["message"], json!(lines("\n")));
}

/// A name is one line: a tab or a line break pasted into it is a space, and
/// no reason to refuse it.
#[tokio::test]
async fn a_line_break_in_a_name_is_a_space() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let longest = "n".repeat(100);
    let pasted = format!("\t{longest}\r\n");
    let fields = |name| {
        [
            ("name", name),
            ("email", "ann@example.test"),
            ("message", "Hello"),
        ]
    };
    for (typed, kept) in [
        ("Ann\tLee\u{7}", "Ann Lee"),
        ("Bo\nBcc: everybody", "Bo Bcc: everybody"),
        (&pasted, &longest),
    ] {
        let answer = send_form(&block, &ctx, VISITOR, &fields(typed)).await;
        assert_eq!(answer.status, 303, "{typed:?}: {}", answer.body);
        // The same in JSON is the same message.
        let body = message(typed, "ann@example.test", "Hello");
        let answer = send_json(&block, &ctx, VISITOR, &body).await;
        assert_eq!(answer.status, 201, "{typed:?}: {}", answer.body);

        let list = list(&block, &ctx, &[("limit", "1")]).await;
        assert_eq!(list["messages"][0]["name"], kept, "{typed:?}");
    }
    assert_eq!(stored(&ctx).await.len(), 3);
}

/// A script that posts JSON gets JSON, whatever it says it accepts: the pages
/// are for a browser's own form.
#[tokio::test]
async fn a_post_in_json_is_answered_in_json() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    for (ip, accept) in [("203.0.113.1", Some("*/*")), ("203.0.113.2", None)] {
        let answer_to = async |body: Value| {
            let mut msg = post(ip, JSON, accept.unwrap_or_default());
            if accept.is_none() {
                msg.meta.retain(|it| it.key != "http.header.accept");
            }
            let body = serde_json::to_vec(&body).expect("a JSON body");
            send(&block, &ctx, msg, &body).await
        };
        for n in 1..=3 {
            let taken = answer_to(about(&format!("{accept:?} {n}"))).await;
            assert_eq!(taken.status, 201, "{accept:?}: {}", taken.body);
            assert_eq!(taken.json(), json!({ "received": true }));
        }
        let wrong = answer_to(message("Ann", "a@", "Hello")).await;
        assert_eq!(wrong.status, 400, "{accept:?}: {}", wrong.body);
        assert_eq!(wrong.json(), json!({ "fields": ["email"] }));
        let enough = answer_to(about("A fourth")).await;
        assert_eq!(enough.status, 429, "{accept:?}: {}", enough.body);
        assert!((1..=3_600).contains(&enough.retry_after()));
        assert!(enough.json().is_object(), "{}", enough.body);
    }
}

#[tokio::test]
async fn a_form_post_lands_on_the_thank_you_page() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let form = get(&block, &ctx, "/b/contact/form").await;
    assert_eq!(form.status, 200);
    for part in [
        "<h1>Send a message</h1>",
        r#"method="post""#,
        r#"action="/b/contact/api/messages""#,
        // What is wrong is said in the form's own words.
        "novalidate",
        "Your name",
        "Your e-mail address",
        "Your message",
        "Send message",
    ] {
        assert!(form.body.contains(part), "{part} in {}", form.body);
    }
    assert!(
        !form.body.contains("maxlength"),
        "a browser cuts a pasted text off at maxlength without a word"
    );

    let fields = [
        ("name", "Ann"),
        ("email", "ann@example.test"),
        ("message", "Hello"),
        ("leave_empty", ""),
    ];
    let answer = send_form(&block, &ctx, VISITOR, &fields).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    assert_eq!(answer.header("Location"), Some("/b/contact/sent"));
    assert_eq!(texts(&list(&block, &ctx, &[]).await), ["Hello"]);

    let thanks = get(&block, &ctx, "/b/contact/sent").await;
    assert_eq!(thanks.status, 200);
    assert!(thanks.body.contains("Thank you. Your message was sent."));
    assert!(thanks.body.contains(r#"<a href="/">Back to the site</a>"#));
}

/// The part of `page` that is the element with `id`, tag included.
fn element<'a>(page: &'a str, id: &str) -> &'a str {
    let at = page
        .find(&format!(r#"id="{id}""#))
        .unwrap_or_else(|| panic!("#{id} in {page}"));
    let start = page[..at].rfind('<').expect("a tag opens before its id");
    let end = page[at..].find('>').expect("the tag closes") + at;
    &page[start..=end]
}

#[tokio::test]
async fn a_bad_form_post_shows_the_form_again_with_what_was_typed() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let fields = [
        ("name", r#"Ann "the <b>best</b>""#),
        ("email", "a@"),
        ("message", "</textarea><script>alert(1)</script>"),
    ];
    let page = send_form(&block, &ctx, VISITOR, &fields).await;
    assert_eq!(page.status, 400);
    assert_eq!(page.header("Cache-Control"), Some("no-store"));
    assert!(page.body.contains("Please fill in a valid e-mail address."));
    assert!(!page.body.contains("Please fill in your name."));
    assert!(!page.body.contains("Please write a message."));
    let name = element(&page.body, "contact-name");
    let email = element(&page.body, "contact-email");
    let message = element(&page.body, "contact-message");
    assert!(
        name.contains(r#"value="Ann &quot;the &lt;b&gt;best&lt;/b&gt;&quot;""#),
        "{name}"
    );
    assert!(email.contains(r#"value="a@""#), "{email}");
    assert!(
        page.body
            .contains("&lt;/textarea&gt;&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("<script>alert(1)"), "{}", page.body);
    assert!(email.contains(r#"aria-invalid="true""#), "{email}");
    assert!(!name.contains("aria-invalid"), "{name}");
    assert!(!message.contains("aria-invalid"), "{message}");

    // Each of the other sentences, with the text it is about still there.
    let long_name = "n".repeat(101);
    let too_long = "m".repeat(4_001);
    for (fields, sentence, typed) in [
        (
            [
                ("name", ""),
                ("email", "ann@example.test"),
                ("message", "Hello"),
            ],
            "Please fill in your name.",
            "Hello",
        ),
        (
            [
                ("name", &long_name),
                ("email", "ann@example.test"),
                ("message", "Hello"),
            ],
            "Your name is too long. Please keep it under 100 characters.",
            &long_name,
        ),
        (
            [
                ("name", "Ann"),
                ("email", "ann@example.test"),
                ("message", ""),
            ],
            "Please write a message.",
            "ann@example.test",
        ),
        (
            [
                ("name", "Ann"),
                ("email", "ann@example.test"),
                ("message", &too_long),
            ],
            "Your message is too long. Please keep it under 4,000 characters.",
            &too_long,
        ),
    ] {
        let page = send_form(&block, &ctx, VISITOR, &fields).await;
        assert_eq!(page.status, 400, "{sentence}");
        assert!(page.body.contains(sentence), "{sentence}: {}", page.body);
        assert!(page.body.contains(typed), "{sentence}: {}", page.body);
    }
    assert!(stored(&ctx).await.is_empty());
}

#[tokio::test]
async fn a_form_post_over_the_limit_keeps_what_was_typed() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let send_number = async |n: u32| {
        let text = format!("number {n}");
        let fields = [
            ("name", "Ann"),
            ("email", "ann@example.test"),
            ("message", text.as_str()),
        ];
        send_form(&block, &ctx, VISITOR, &fields).await
    };
    for n in 1..=3 {
        assert_eq!(send_number(n).await.status, 303);
    }
    let page = send_number(4).await;
    assert_eq!(page.status, 429);
    assert!((1..=3_600).contains(&page.retry_after()));
    assert!(page
        .body
        .contains("That is enough messages for now. Please try again in an hour."));
    assert!(page.body.contains("number 4"), "{}", page.body);
}

/// A plain form that sends no referrer posts `Origin: null` (and in the
/// browser runtime names no page at all), which is a post from elsewhere. So
/// the page with the form must not forbid it.
#[tokio::test]
async fn the_form_page_lets_the_browser_say_where_a_post_comes_from() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let page = get(&block, &ctx, "/b/contact/form").await;
    let refused = send_form(&block, &ctx, VISITOR, &[]).await;
    for form in [&page, &refused] {
        assert!(form.body.contains("<form method=\"post\""), "{}", form.body);
        assert_eq!(form.header("Referrer-Policy"), None);
        assert!(!form.body.contains("referrer"), "{}", form.body);
    }
}

#[tokio::test]
async fn the_list_needs_an_administrator() {
    let ctx = TestContext::with_contact().await;
    for (msg, status) in [
        (anon_msg("retrieve", MESSAGES), 401),
        (auth_msg("retrieve", MESSAGES, "user_1"), 403),
        (admin_msg("retrieve", MESSAGES), 200),
    ] {
        let answer = Answer::of(ctx.dispatch_resolved(msg).await).await;
        assert_eq!(answer.status, status, "{}", answer.body);
        assert_eq!(answer.body.contains(r#""messages""#), status == 200);
    }
}

#[tokio::test]
async fn only_an_administrator_takes_messages_in() {
    let ctx = TestContext::with_contact().await;
    let mut body = about("Hello");
    body["created_at"] = json!("2026-05-01T09:30:00Z");
    let body = serde_json::to_vec(&json!({ "messages": [body] })).expect("a JSON body");
    let path = format!("{MESSAGES}/import");
    for (mut msg, status) in [
        (anon_msg("create", &path), 401),
        (auth_msg("create", &path, "user_1"), 403),
        (admin_msg("create", &path), 200),
    ] {
        msg.set_meta("http.header.content-type", JSON);
        let input = InputStream::from_bytes(body.clone());
        let answer = Answer::of(ctx.dispatch_resolved_with_input(msg, input).await).await;
        assert_eq!(answer.status, status, "{}", answer.body);
        assert_eq!(stored(&ctx).await.len(), usize::from(status == 200));
    }
}

#[tokio::test]
async fn only_an_administrator_deletes_a_message_and_marks_them_as_seen() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    assert_eq!(
        send_json(&block, &ctx, "203.0.113.1", &about("Hello"))
            .await
            .status,
        201
    );
    let row = stored(&ctx).await.remove(0);
    let shown = json!({ "ids": [row.id] });
    let one = format!("{MESSAGES}/{}", row.id);
    let (seen, new) = (format!("{MESSAGES}/seen"), format!("{MESSAGES}/new"));
    let ask = async |msg: Message| {
        let mut msg = msg;
        msg.set_meta("http.header.content-type", JSON);
        let input = InputStream::from_bytes(shown.to_string().into_bytes());
        Answer::of(ctx.dispatch_resolved_with_input(msg, input).await).await
    };
    for (action, path) in [("retrieve", &new), ("create", &seen), ("delete", &one)] {
        assert_eq!(ask(anon_msg(action, path)).await.status, 401, "{path}");
        let user = auth_msg(action, path, "user_1");
        assert_eq!(ask(user).await.status, 403, "{path}");
    }
    assert_eq!(
        ask(admin_msg("retrieve", &new)).await.json(),
        json!({ "new": 1 })
    );
    assert_eq!(ask(admin_msg("create", &seen)).await.status, 204);
    assert_eq!(
        ask(admin_msg("retrieve", &new)).await.json(),
        json!({ "new": 0 })
    );
    for deleted in [true, false] {
        let answer = ask(admin_msg("delete", &one)).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json(), json!({ "deleted": deleted, "total": 0 }));
        assert_eq!(stored(&ctx).await.len(), 0);
    }
}

/// The refusal of an import names what is wrong and repeats nothing of it.
#[tokio::test]
async fn an_import_that_is_refused_is_not_said_again() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let path = format!("{MESSAGES}/import");
    let import = async |content_type: &str, body: &Value| {
        let mut msg = admin_msg("create", &path);
        msg.set_meta("http.header.content-type", content_type);
        let body = serde_json::to_vec(body).expect("a JSON body");
        let answer = send(&block, &ctx, msg, &body).await;
        assert!(!answer.body.contains("heating"), "{}", answer.body);
        answer
    };
    let mut sent = about("The heating broke");
    sent["created_at"] = json!("The heating");
    let wrong = import(JSON, &json!({ "messages": [sent] })).await;
    assert_eq!(wrong.status, 400);
    assert_eq!(
        wrong.json(),
        json!({ "wrong": [{ "index": 0, "fields": ["created_at"] }] })
    );
    let no_list = import(JSON, &json!({ "messages": "The heating broke" })).await;
    assert_eq!(no_list.status, 400);
    let no_json = import("text/plain", &json!({ "messages": [sent] })).await;
    assert_eq!(no_json.status, 415);
    assert_eq!(stored(&ctx).await.len(), 0);
}

#[tokio::test]
async fn the_script_and_the_post_need_nobody() {
    let ctx = TestContext::with_contact().await;
    let script = Answer::of(
        ctx.dispatch_resolved(anon_msg("retrieve", "/b/contact/form.js"))
            .await,
    )
    .await;
    assert_eq!(script.status, 200);
    assert_eq!(
        script.header("Content-Type"),
        Some("application/javascript; charset=utf-8")
    );
    assert_eq!(script.header("Cache-Control"), Some("public, max-age=300"));
    assert!(script.body.contains("impresspress-contact-form"));

    for page in ["/b/contact/form", "/b/contact/sent"] {
        let page = Answer::of(ctx.dispatch_resolved(anon_msg("retrieve", page)).await).await;
        assert_eq!(page.status, 200, "{}", page.body);
    }

    let body = serde_json::to_vec(&about("Hello")).expect("a JSON body");
    let answer = Answer::of(
        ctx.dispatch_resolved_with_input(post(VISITOR, JSON, JSON), InputStream::from_bytes(body))
            .await,
    )
    .await;
    assert_eq!(answer.status, 201, "{}", answer.body);
    assert_eq!(stored(&ctx).await.len(), 1);
}

/// What a visitor writes is personal: no log line holds any of it, whatever
/// happened to the message.
#[tokio::test]
async fn nothing_a_visitor_wrote_is_logged() {
    const NAME: &str = "Annabel Nightingale";
    const EMAIL: &str = "annabel@nightingale.test";
    const TEXT: &str = "The heating broke again";
    let written = message(NAME, EMAIL, TEXT);
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();

    let log = CapturedEvents::install();
    // Stored, doubled, refused for a field, trapped, refused for its origin
    // and by the limit.
    let mut bad = written.clone();
    bad["name"] = json!(format!("{NAME}\n{TEXT}"));
    bad["email"] = json!(format!("{EMAIL}@"));
    for (body, status) in [(&written, 201), (&written, 201), (&bad, 400)] {
        assert_eq!(send_json(&block, &ctx, VISITOR, body).await.status, status);
    }
    let trapped = [
        ("name", NAME),
        ("email", EMAIL),
        ("message", TEXT),
        ("leave_empty", "https://example.test"),
    ];
    assert_eq!(send_form(&block, &ctx, VISITOR, &trapped).await.status, 303);
    let mut foreign = post(VISITOR, JSON, JSON);
    foreign.set_meta("http.header.sec-fetch-site", "cross-site");
    let body = serde_json::to_vec(&written).expect("a JSON body");
    assert_eq!(send(&block, &ctx, foreign, &body).await.status, 403);
    for (n, status) in [(2, 201), (3, 201), (4, 429)] {
        let next = message(NAME, EMAIL, &format!("{TEXT} {n}"));
        assert_eq!(send_json(&block, &ctx, VISITOR, &next).await.status, status);
    }

    // And one the database would not take, which is logged.
    let broken = TestContext::with_contact().await.refuse_database_op(
        "database.insert_guarded",
        service::TABLE,
        WaferError::new(ErrorCode::Internal, "the disk is full"),
    );
    let failed = send_json(&ContactBlock::new(), &broken, VISITOR, &written).await;
    assert_eq!(failed.status, 500);
    for private in [NAME, EMAIL, TEXT] {
        assert!(!failed.body.contains(private), "{}", failed.body);
    }

    let lines: Vec<String> = log
        .events()
        .iter()
        .map(|event| format!("{} {:?}", event.level, event.fields))
        .collect();
    assert!(
        lines.iter().any(|line| line.contains("the disk is full")),
        "the failure itself is in the log: {lines:#?}"
    );
    for line in &lines {
        for private in [NAME, "Annabel", EMAIL, "nightingale", TEXT, "heating"] {
            assert!(!line.contains(private), "{private} in {line}");
        }
    }
}

/// Trimmed at both ends and with one character for a line break; otherwise a
/// message is stored as it was typed.
#[tokio::test]
async fn a_message_is_stored_as_it_was_typed() {
    let ctx = TestContext::with_contact().await;
    let block = ContactBlock::new();
    let body = message(
        "  Ann Lee ",
        " Ann@Example.test ",
        "\r\n  Hello,\r\n\r\n  is this open?  \r\n",
    );
    assert_eq!(send_json(&block, &ctx, VISITOR, &body).await.status, 201);
    let count = db::count(
        &ctx,
        service::TABLE,
        &[
            equal("name", "Ann Lee"),
            equal("email", "Ann@Example.test"),
            equal("message", "Hello,\n\n  is this open?"),
        ],
    )
    .await
    .expect("count the messages");
    assert_eq!(count, 1, "{:?}", stored(&ctx).await[0].data);
}

fn equal(field: &str, value: &str) -> Filter {
    Filter {
        field: field.to_string(),
        operator: FilterOp::Equal,
        value: json!(value),
    }
}
