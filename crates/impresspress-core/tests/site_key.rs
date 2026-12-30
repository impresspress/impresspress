#![cfg(feature = "block-site")]
//! The key of a site, and the page at `/b/site` that it opens, over HTTP: a
//! runtime of the site's blocks alone, through its `site-main` flow, as a
//! browser asks it.

use std::sync::Arc;

use impresspress_core::{
    builder::{fill_config_service, ImpresspressBuilder, RuntimeConfig},
    config_vars::FRONTEND_URL_KEY,
    routing::OwnAnswer,
    test_support::TestContext,
    util::{json_map, sha256_hex, RecordExt},
};
use serde_json::{json, Value};
use wafer_block::http_codec::{build_http_message, collect_http_response, HttpResponseParts};
use wafer_core::{
    clients::database::{self as db, Record},
    interfaces::network::service::{NetworkError, NetworkService, Request, Response},
};
use wafer_run::{HttpMethod, InputStream, Wafer};

const CODE_SETTING: &str = "IMPRESSPRESS__SITE__CODE_FINGERPRINT";
const KEYS: &str = "impresspress__site__keys";
const SESSIONS: &str = "impresspress__site__sessions";
const TABLES: [&str; 4] = [
    KEYS,
    SESSIONS,
    "impresspress__site__versions",
    "impresspress__site__files",
];

const BAKERY: &str = "https://bakery.example";

/// What everybody may ask, signed in or not. An address that is not here needs
/// a session.
const OPEN: &[&str] = &[
    "GET /b/site/",
    "GET /b/site/assets/{name}",
    "GET /b/site/api/state",
    "POST /b/site/api/code",
    "POST /b/site/api/key",
    "POST /b/site/api/session",
    "DELETE /b/site/api/session",
];

fn key(n: u32) -> String {
    format!("site_{n:032}")
}

fn code(n: u32) -> String {
    format!("code_{n:032}")
}

struct NoNetwork;

#[wafer_block::wafer_async_trait]
impl NetworkService for NoNetwork {
    async fn do_request(&self, request: &Request) -> Result<Response, NetworkError> {
        Err(NetworkError::Other(request.url.clone()))
    }
}

/// A runtime over the database and the store of `ctx`, with these settings.
async fn runtime(ctx: &TestContext, settings: &[(&str, &str)]) -> Wafer {
    let mut config = RuntimeConfig::new();
    for (name, value) in settings {
        config.both(*name, *value);
    }
    let (builder, ()) = config
        .install(
            ImpresspressBuilder::new()
                .database(ctx.database_service(), wafer_sql_utils::Backend::Sqlite)
                .storage(ctx.storage_service()),
            |map| {
                let service = Arc::new(wafer_core::service_blocks::config::EnvConfigService::new());
                (fill_config_service(service, map), ())
            },
        )
        .expect("read the shared configuration");
    let builder = builder
        .network(Arc::new(NoNetwork))
        .logger(Arc::new(wafer_core::service_blocks::logger::TracingLogger));
    let mut wafer = impresspress_core::blocks::site::install(builder)
        .only_blocks(&[
            "impresspress/site",
            "impresspress/contact",
            "impresspress/system",
        ])
        .own_answers(&[OwnAnswer::OpenApi])
        .build()
        .expect("build the runtime");
    wafer.seal().await.expect("seal the runtime");
    wafer
}

struct Site {
    ctx: TestContext,
    wafer: Wafer,
}

impl Site {
    /// A site that takes the code `n`, and has no key yet.
    async fn waiting_for(n: u32) -> Self {
        let ctx = TestContext::with_site().await;
        let wafer = runtime(&ctx, &[(CODE_SETTING, &sha256_hex(code(n).as_bytes()))]).await;
        Self { ctx, wafer }
    }

    /// A site with key 1, made with code 1, and the browser that made it.
    async fn with_key_1() -> (Self, Browser) {
        let site = Self::waiting_for(1).await;
        let mut browser = Browser::at(BAKERY);
        let made = browser.make_key(&site, code(1), key(1)).await;
        assert_eq!(made.status, 204, "{}", text(&made));
        (site, browser)
    }

    /// The same site, started again so that it takes the code `n`.
    async fn started_for(self, n: u32) -> Self {
        let wafer = runtime(
            &self.ctx,
            &[(CODE_SETTING, &sha256_hex(code(n).as_bytes()))],
        )
        .await;
        Self {
            ctx: self.ctx,
            wafer,
        }
    }

    async fn rows(&self, table: &str) -> Vec<Record> {
        db::list_all(&self.ctx, table, vec![])
            .await
            .expect("read a table")
    }

    async fn keys(&self) -> usize {
        self.rows(KEYS).await.len()
    }
}

/// A browser with the page open at one address. It keeps the site's cookie.
#[derive(Clone)]
struct Browser {
    origin: String,
    cookie: Option<String>,
}

impl Browser {
    fn at(origin: &str) -> Self {
        Self {
            origin: origin.to_string(),
            cookie: None,
        }
    }

    /// What a browser says of a request that its page makes. One on plain http
    /// that is not from the same computer says nothing of `Sec-Fetch-Site`.
    fn headers(&self) -> Vec<(&str, &str)> {
        let (_, host) = self.origin.split_once("://").expect("an origin");
        let mut headers = vec![
            ("Host", host),
            ("Origin", self.origin.as_str()),
            ("Content-Type", "application/json"),
        ];
        if self.origin.starts_with("https://") || host.starts_with("localhost") {
            headers.push(("Sec-Fetch-Site", "same-origin"));
        }
        if let Some(cookie) = &self.cookie {
            headers.push(("Cookie", cookie));
        }
        headers
    }

    async fn ask(
        &mut self,
        site: &Site,
        method: &str,
        path: &str,
        body: &Value,
    ) -> HttpResponseParts {
        let answer = send(site, method, path, &self.headers(), body).await;
        if let [cookie] = headers(&answer, "Set-Cookie")[..] {
            let (pair, _) = cookie.split_once(';').expect("attributes");
            self.cookie = (!cookie.contains("Max-Age=0")).then(|| pair.to_string());
        }
        answer
    }

    async fn make_key(&mut self, site: &Site, code: String, key: String) -> HttpResponseParts {
        let body = json!({ "code": code, "key": key });
        self.ask(site, "POST", "/b/site/api/key", &body).await
    }

    /// Ask whether a key can be made with this code.
    async fn ask_about(&mut self, site: &Site, code: String) -> HttpResponseParts {
        let body = json!({ "code": code });
        self.ask(site, "POST", "/b/site/api/code", &body).await
    }

    async fn replace_key(
        &mut self,
        site: &Site,
        current: String,
        key: String,
    ) -> HttpResponseParts {
        let body = json!({ "current": current, "key": key });
        self.ask(site, "POST", "/b/site/api/key", &body).await
    }

    async fn sign_in(&mut self, site: &Site, key: String) -> HttpResponseParts {
        let body = json!({ "key": key });
        self.ask(site, "POST", "/b/site/api/session", &body).await
    }

    /// Whether the owner's own addresses open, which the page's state agrees
    /// with.
    async fn is_signed_in(&mut self, site: &Site) -> bool {
        let state = self
            .ask(site, "GET", "/b/site/api/state", &Value::Null)
            .await;
        let versions = self
            .ask(site, "GET", "/b/site/api/versions", &Value::Null)
            .await;
        let signed_in = json(&state)["signed_in"] == true;
        if !signed_in {
            refuses(&versions, 401, "signed_out");
        } else {
            assert_eq!(versions.status, 200);
        }
        signed_in
    }

    fn token(&self) -> &str {
        let cookie = self.cookie.as_deref().expect("a cookie");
        cookie
            .strip_prefix("impresspress_site=")
            .expect("its cookie")
    }
}

async fn send(
    site: &Site,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> HttpResponseParts {
    let msg = build_http_message(method, path, "", "127.0.0.1", headers.iter().copied());
    let body = match body {
        Value::Null => InputStream::empty(),
        Value::String(text) => InputStream::from_bytes(text.clone().into_bytes()),
        body => InputStream::from_bytes(body.to_string().into_bytes()),
    };
    collect_http_response(site.wafer.run("site-main", msg, body).await).await
}

fn text(answer: &HttpResponseParts) -> String {
    String::from_utf8_lossy(&answer.body).into_owned()
}

fn json(answer: &HttpResponseParts) -> Value {
    serde_json::from_slice(&answer.body).unwrap_or_else(|e| panic!("{e}: {}", text(answer)))
}

fn headers<'a>(answer: &'a HttpResponseParts, name: &str) -> Vec<&'a str> {
    answer
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn refuses(answer: &HttpResponseParts, status: u16, why: &str) {
    assert_eq!(answer.status, status, "{}", text(answer));
    assert_eq!(json(answer), json!({ "error": why }));
    assert_eq!(headers(answer, "Set-Cookie"), Vec::<&str>::new());
    assert_eq!(headers(answer, "Cache-Control"), ["no-store"]);
}

// ---------------------------------------------------------------------------
// The code
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_code_makes_one_key_and_never_another() {
    let site = Site::waiting_for(1).await;
    let mut owner = Browser::at(BAKERY);
    let nobody = json!({ "key_set": false, "signed_in": false });
    let state = owner
        .ask(&site, "GET", "/b/site/api/state", &Value::Null)
        .await;
    assert_eq!(json(&state), nobody);

    let made = owner.make_key(&site, code(1), key(1)).await;
    assert_eq!((made.status, made.body.len()), (204, 0));
    assert!(owner.is_signed_in(&site).await);

    let mut other = Browser::at(BAKERY);
    let again = other.make_key(&site, code(1), key(2)).await;
    refuses(&again, 409, "code_used");
    assert!(!other.is_signed_in(&site).await);
    let state = other
        .ask(&site, "GET", "/b/site/api/state", &Value::Null)
        .await;
    assert_eq!(json(&state), json!({ "key_set": true, "signed_in": false }));
    refuses(&other.sign_in(&site, key(2)).await, 401, "wrong");
    assert!(owner.is_signed_in(&site).await, "it changed nothing");
}

/// The page asks before it shows a key. That is no use of the code.
#[tokio::test]
async fn asking_about_a_code_changes_nothing() {
    let site = Site::waiting_for(1).await;
    let mut browser = Browser::at(BAKERY);
    for _ in 0..2 {
        let good = browser.ask_about(&site, code(1)).await;
        assert_eq!((good.status, good.body.len()), (204, 0), "{}", text(&good));
        assert_eq!(headers(&good, "Set-Cookie"), Vec::<&str>::new());
        assert_eq!(headers(&good, "Cache-Control"), ["no-store"]);
        for wrong in [code(2), key(1), String::new()] {
            refuses(&browser.ask_about(&site, wrong).await, 401, "wrong");
        }
    }
    for table in TABLES {
        assert_eq!(site.rows(table).await.len(), 0, "{table}");
    }

    let made = browser.make_key(&site, code(1), key(1)).await;
    assert_eq!(made.status, 204, "the code was still to be used");
    let before = format!("{:?}", site.rows(KEYS).await);
    // Whoever asks, and also when the key made with it is not the site's.
    for mut asks in [browser.clone(), Browser::at(BAKERY)] {
        refuses(&asks.ask_about(&site, code(1)).await, 409, "code_used");
    }
    assert_eq!(format!("{:?}", site.rows(KEYS).await), before);
    let replaced = browser.replace_key(&site, key(1), key(2)).await;
    assert_eq!(replaced.status, 204);
    refuses(&browser.ask_about(&site, code(1)).await, 409, "code_used");
}

/// The answer that was lost: the browser asks again and is let in.
#[tokio::test]
async fn the_same_code_and_key_again_is_a_sign_in() {
    let (site, _) = Site::with_key_1().await;
    let mut again = Browser::at(BAKERY);
    let made = again.make_key(&site, code(1), key(1)).await;
    assert_eq!(made.status, 204);
    assert!(again.is_signed_in(&site).await);
    assert_eq!(site.keys().await, 1);
}

#[tokio::test]
async fn a_code_that_is_not_the_settings_makes_no_key() {
    let site = Site::waiting_for(1).await;
    let mut browser = Browser::at(BAKERY);
    let fingerprint = sha256_hex(code(1).as_bytes());
    for wrong in [code(2), key(1), String::new(), fingerprint] {
        let made = browser.make_key(&site, wrong, key(1)).await;
        refuses(&made, 401, "wrong");
    }
    assert_eq!(site.keys().await, 0);

    // Without the setting no code does.
    let ctx = TestContext::with_site().await;
    let wafer = runtime(&ctx, &[]).await;
    let site = Site { ctx, wafer };
    for wrong in [code(1), String::new()] {
        let made = browser.make_key(&site, wrong, key(1)).await;
        refuses(&made, 401, "wrong");
    }
    assert_eq!(site.keys().await, 0);
}

#[tokio::test]
async fn a_used_code_with_another_key_is_refused_also_after_later_keys() {
    let (site, mut owner) = Site::with_key_1().await;
    let replaced = owner.replace_key(&site, key(1), key(2)).await;
    assert_eq!(replaced.status, 204);
    let mut other = Browser::at(BAKERY);
    // Key 1 was made with it, and is not the site's any more.
    for old in [key(1), key(2), key(3)] {
        let made = other.make_key(&site, code(1), old).await;
        refuses(&made, 409, "code_used");
    }
    assert_eq!(site.keys().await, 2);
    assert!(owner.is_signed_in(&site).await);
}

/// The way back in for somebody who lost the key: a fresh code in the setting,
/// and a new start.
#[tokio::test]
async fn a_fresh_code_ends_the_old_key_and_its_sessions() {
    let (site, mut before) = Site::with_key_1().await;
    let site = site.started_for(2).await;
    assert!(before.is_signed_in(&site).await, "until the code is used");

    let mut owner = Browser::at(BAKERY);
    let made = owner.make_key(&site, code(2), key(2)).await;
    assert_eq!(made.status, 204);
    assert!(owner.is_signed_in(&site).await);
    assert!(!before.is_signed_in(&site).await);
    refuses(&before.sign_in(&site, key(1)).await, 401, "wrong");
    assert_eq!(before.sign_in(&site, key(2)).await.status, 204);
}

// ---------------------------------------------------------------------------
// The key
// ---------------------------------------------------------------------------

#[tokio::test]
async fn replacing_needs_the_current_key_and_ends_every_other_session() {
    let (site, mut owner) = Site::with_key_1().await;
    let mut second = Browser::at(BAKERY);
    assert_eq!(second.sign_in(&site, key(1)).await.status, 204);

    // A session alone is not enough.
    let without = json!({ "key": key(2) });
    let answer = owner.ask(&site, "POST", "/b/site/api/key", &without).await;
    refuses(&answer, 400, "not_understood");
    let wrong = owner.replace_key(&site, key(3), key(2)).await;
    refuses(&wrong, 401, "wrong");
    assert!(second.is_signed_in(&site).await);

    let replaced = owner.replace_key(&site, key(1), key(2)).await;
    assert_eq!(replaced.status, 204);
    assert!(owner.is_signed_in(&site).await);
    assert!(!second.is_signed_in(&site).await);
    refuses(&second.sign_in(&site, key(1)).await, 401, "wrong");

    // The answer was lost, and the browser asks again.
    let again = owner.replace_key(&site, key(1), key(2)).await;
    assert_eq!(again.status, 204);
    assert_eq!(site.keys().await, 2);
}

/// Neither what is in the database nor what a session has is a key, a code or
/// a session's token.
#[tokio::test]
async fn what_is_stored_opens_nothing() {
    let (site, owner) = Site::with_key_1().await;
    let secrets = [key(1), code(1), owner.token().to_string()];
    let mut stored = Vec::new();
    for table in TABLES {
        for row in site.rows(table).await {
            stored.extend(row.data.values().map(|value| match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            }));
        }
    }
    for hash in &secrets {
        let hash = sha256_hex(hash.as_bytes());
        assert!(stored.contains(&hash), "the fingerprints are what is there");
    }
    for value in &stored {
        for secret in &secrets {
            assert!(!value.contains(&secret[5..]), "{value}");
        }
        let mut thief = Browser::at(BAKERY);
        for key in [value.clone(), format!("site_{value}")] {
            refuses(&thief.sign_in(&site, key).await, 401, "wrong");
        }
        thief.cookie = Some(format!("impresspress_site={value}"));
        assert!(!thief.is_signed_in(&site).await);
    }
}

/// Whatever a request got wrong, the answer has nothing of what was sent.
#[tokio::test]
async fn no_answer_repeats_a_secret() {
    let (site, _) = Site::with_key_1().await;
    let secret = key(7);
    for body in [
        json!(secret.clone()),
        json!({ secret.clone(): 1 }),
        json!({ "key": { "is": secret.clone() } }),
        json!({ "key": secret.clone() }),
        json!({ "code": secret.clone() }),
        json!({ "key": secret.clone(), "code": secret.clone(), "current": secret.clone() }),
        json!(format!("\"{secret}")),
        // The parser quotes a whole string that stands where an object should.
        json!(format!("\"{secret}\"")),
    ] {
        for path in ["/b/site/api/code", "/b/site/api/key", "/b/site/api/session"] {
            let answer = Browser::at(BAKERY).ask(&site, "POST", path, &body).await;
            assert!((400..=401).contains(&answer.status), "{body}");
            let said = format!("{:?} {}", answer.headers, text(&answer));
            assert!(!said.contains(&secret[5..]), "{said}");
        }
    }
}

/// The page is on plain http and not on this computer.
#[tokio::test]
async fn a_key_sent_from_a_page_without_https_is_refused() {
    const AT_HOME: &str = "http://192.168.1.20:8090";
    let ctx = TestContext::with_site().await;
    let settings = [
        (CODE_SETTING, sha256_hex(code(1).as_bytes())),
        (FRONTEND_URL_KEY, AT_HOME.to_string()),
    ];
    let settings = settings.each_ref().map(|(name, v)| (*name, v.as_str()));
    let addressed = runtime(&ctx, &settings).await;
    let addressed = Site {
        ctx,
        wafer: addressed,
    };
    for site in [&Site::waiting_for(1).await, &addressed] {
        for origin in [AT_HOME, "http://bakery.example", "http://0.0.0.0:8090"] {
            let mut browser = Browser::at(origin);
            let made = browser.make_key(site, code(1), key(1)).await;
            refuses(&made, 403, "needs_https");
            let signed_in = browser.sign_in(site, key(1)).await;
            refuses(&signed_in, 403, "needs_https");
            let asked = browser.ask_about(site, code(1)).await;
            refuses(&asked, 403, "needs_https");
        }
        assert_eq!(site.keys().await, 0);

        // From this site's page, and with no word of where that is.
        let silent = [
            ("Host", "bakery.example"),
            ("Sec-Fetch-Site", "same-origin"),
            ("Content-Type", "application/json"),
        ];
        let body = json!({ "code": code(1), "key": key(1) });
        let answer = send(site, "POST", "/b/site/api/key", &silent, &body).await;
        refuses(&answer, 403, "needs_https");
        assert_eq!(site.keys().await, 0);
    }
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_cookie_is_for_b_site_alone() {
    let site = Site::waiting_for(1).await;
    let attributes = "; HttpOnly; Path=/b/site; SameSite=Lax";
    for (origin, secure) in [
        ("https://bakery.example", "; Secure"),
        ("http://localhost:8090", ""),
        ("http://127.0.0.1:8090", ""),
    ] {
        let mut browser = Browser::at(origin);
        // The first makes the key, and the others sign in that way.
        let made = browser.make_key(&site, code(1), key(1)).await;
        let token = browser.token().to_string();
        assert_eq!(token.len(), 64);
        let whole = format!("impresspress_site={token}{attributes}{secure}");
        assert_eq!(headers(&made, "Set-Cookie"), [whole], "{origin}");
        assert!(browser.is_signed_in(&site).await);

        // As the cookie of an account it opens nothing.
        let mut other = Browser::at(origin);
        other.cookie = Some(format!("auth_token={token}"));
        assert!(!other.is_signed_in(&site).await);

        let left = browser
            .ask(&site, "DELETE", "/b/site/api/session", &Value::Null)
            .await;
        assert_eq!(left.status, 204);
        let gone = format!("impresspress_site={attributes}{secure}; Max-Age=0");
        assert_eq!(headers(&left, "Set-Cookie"), [gone], "{origin}");
        // The row is gone too, so the cookie opens nothing where it was kept.
        other.cookie = Some(format!("impresspress_site={token}"));
        assert!(!other.is_signed_in(&site).await);
        assert_eq!(site.rows(SESSIONS).await.len(), 0);
    }
}

#[tokio::test]
async fn a_session_ends_after_twelve_hours() {
    let (site, mut owner) = Site::with_key_1().await;
    let rows = site.rows(SESSIONS).await;
    let [session] = &rows[..] else {
        panic!("{rows:?}")
    };
    let time = |field: &str| {
        chrono::DateTime::parse_from_rfc3339(session.str_field(field)).expect("a time")
    };
    let lasts = time("expires_at") - time("created_at");
    assert_eq!(lasts, chrono::Duration::hours(12));

    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let ended = json_map(json!({ "expires_at": now }));
    db::update(&site.ctx, SESSIONS, &session.id, ended)
        .await
        .expect("let the time pass");
    assert!(!owner.is_signed_in(&site).await);

    // The next sign-in takes the row away.
    assert_eq!(owner.sign_in(&site, key(1)).await.status, 204);
    let rows = site.rows(SESSIONS).await;
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].id, session.id);
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// Every address of the owner's page: its method, and its template.
fn addresses(site: &Site) -> Vec<(&'static str, String)> {
    let blocks = site.wafer.block_infos();
    let block = blocks
        .iter()
        .find(|block| block.name == "impresspress/site")
        .expect("the block");
    let addresses: Vec<_> = block
        .endpoints
        .iter()
        .map(|endpoint| {
            let method = match endpoint.method {
                HttpMethod::Get => "GET",
                HttpMethod::Post => "POST",
                // The router has one word for the two.
                HttpMethod::Patch => "PUT",
                HttpMethod::Delete => "DELETE",
            };
            (method, endpoint.path.clone())
        })
        .collect();
    assert!(addresses.len() > OPEN.len());
    addresses
}

fn sample(template: &str) -> String {
    template
        .replace("{name}", "site.js")
        .replace("{sha256}", &sha256_hex(b""))
}

#[tokio::test]
async fn every_route_but_the_open_ones_needs_a_session() {
    let (site, mut owner) = Site::with_key_1().await;
    let addresses = addresses(&site);
    for listed in OPEN {
        let is_there = addresses
            .iter()
            .any(|(method, path)| format!("{method} {path}") == *listed);
        assert!(is_there, "{listed}");
    }
    for (method, path) in addresses {
        if OPEN.contains(&format!("{method} {path}").as_str()) {
            continue;
        }
        let path = sample(&path);
        for cookie in [
            None,
            Some("impresspress_site=".to_string()),
            Some(format!("impresspress_site={}", "0".repeat(64))),
        ] {
            let mut stranger = Browser::at(BAKERY);
            stranger.cookie = cookie;
            let answer = stranger.ask(&site, method, &path, &json!({})).await;
            refuses(&answer, 401, "signed_out");
        }
        let answer = owner.ask(&site, method, &path, &json!({})).await;
        assert_ne!(answer.status, 401, "{method} {path}");
    }
}

#[tokio::test]
async fn every_change_needs_a_page_of_this_site() {
    let (site, owner) = Site::with_key_1().await;
    let cookie = owner.cookie.clone().expect("a cookie");
    let own = [
        ("Host", "bakery.example"),
        ("Content-Type", "application/json"),
        ("Cookie", cookie.as_str()),
    ];
    let elsewhere: [&[(&str, &str)]; 5] = [
        &[("Origin", BAKERY), ("Sec-Fetch-Site", "cross-site")],
        &[("Origin", BAKERY), ("Sec-Fetch-Site", "same-site")],
        &[("Origin", "https://sandbox.impresspress.org")],
        &[("Origin", "null")],
        &[],
    ];
    let mut changes = 0;
    for (method, path) in addresses(&site) {
        if method == "GET" {
            continue;
        }
        changes += 1;
        for from in elsewhere {
            let headers: Vec<_> = own.iter().chain(from).copied().collect();
            let body = json!({ "current": key(1), "key": key(2) });
            let answer = send(&site, method, &sample(&path), &headers, &body).await;
            refuses(&answer, 403, "from_elsewhere");
        }
    }
    assert!(changes > 2);
    assert_eq!(site.keys().await, 1);
    assert_eq!(site.rows(SESSIONS).await.len(), 1);
}

/// A page of the site can lead a browser to any address with a `GET`.
#[tokio::test]
async fn no_get_changes_anything() {
    let (site, mut owner) = Site::with_key_1().await;
    let state = async || {
        let mut rows = Vec::new();
        for table in TABLES {
            rows.push(format!("{:?}", site.rows(table).await));
        }
        rows
    };
    let before = state().await;
    let mut asked = 0;
    for (method, path) in addresses(&site) {
        // An address that only takes another method too.
        for asks in ["GET", "HEAD"] {
            let answer = owner.ask(&site, asks, &sample(&path), &Value::Null).await;
            let is_read = method == "GET";
            let taken = if is_read { 200 } else { 404 };
            assert!([200, taken].contains(&answer.status), "{asks} {path}");
            assert_eq!(headers(&answer, "Set-Cookie"), Vec::<&str>::new());
            asked += 1;
        }
    }
    assert!(asked >= 14);
    assert_eq!(state().await, before);
    assert!(owner.is_signed_in(&site).await);
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                      img-src 'self' data:; font-src 'self'; connect-src 'self'; \
                      form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

/// The tab that opens the page can hand files to it only while the two stay
/// connected.
#[tokio::test]
async fn the_page_keeps_its_opener() {
    let site = Site::waiting_for(1).await;
    for path in ["/b/site", "/b/site/"] {
        let page = Browser::at(BAKERY)
            .ask(&site, "GET", path, &Value::Null)
            .await;
        assert_eq!(page.status, 200);
        assert_eq!(headers(&page, "Content-Type"), ["text/html; charset=utf-8"]);
        let opener = headers(&page, "Cross-Origin-Opener-Policy");
        assert_eq!(opener, Vec::<&str>::new());
    }
}

#[tokio::test]
async fn the_page_loads_nothing_from_elsewhere_and_is_not_kept() {
    let site = Site::waiting_for(1).await;
    let mut browser = Browser::at(BAKERY);
    let page = browser.ask(&site, "GET", "/b/site", &Value::Null).await;
    assert_eq!(headers(&page, "Cache-Control"), ["no-store"]);
    let policies = headers(&page, "Content-Security-Policy").join(", ");
    assert!(policies.split(", ").any(|one| one == POLICY), "{policies}");
    // Every state is in a template, so there is no field before the script
    // says that there may be one.
    let page = text(&page);
    let (before, _) = page.split_once("<template").expect("the states");
    assert!(!before.contains("<input"), "{before}");
    assert!(!before.contains("<form"), "{before}");
    assert_eq!(page.matches("<script").count(), 1);

    for name in ["site.js", "secrets.js", "site.css"] {
        let path = format!("/b/site/assets/{name}");
        let asset = browser.ask(&site, "GET", &path, &Value::Null).await;
        assert_eq!(asset.status, 200, "{name}");
        assert_eq!(headers(&asset, "Cache-Control"), ["no-cache"]);
        assert_eq!(headers(&asset, "X-Content-Type-Options"), ["nosniff"]);
        let [etag] = headers(&asset, "ETag")[..] else {
            panic!("{name} has no ETag")
        };
        let mut has_it = browser.headers();
        has_it.push(("If-None-Match", etag));
        let kept = send(&site, "GET", &path, &has_it, &Value::Null).await;
        assert_eq!((kept.status, kept.body.len()), (304, 0));
    }
    let nothing = browser
        .ask(&site, "GET", "/b/site/assets/page.rs", &Value::Null)
        .await;
    assert_eq!(nothing.status, 404);
}

#[tokio::test]
async fn nothing_here_is_a_tool_for_agents() {
    let site = Site::waiting_for(1).await;
    for block in site.wafer.block_infos() {
        for endpoint in &block.endpoints {
            assert!(endpoint.agent_tool.is_none(), "{}", endpoint.path);
        }
    }
    let mut browser = Browser::at(BAKERY);
    let manifest = browser
        .ask(&site, "GET", "/b/webmcp/manifest.json", &Value::Null)
        .await;
    assert_eq!(manifest.status, 404);
    let described = browser
        .ask(&site, "GET", "/openapi.json", &Value::Null)
        .await;
    assert_eq!(described.status, 200);
    assert!(!text(&described).contains("/b/site"));
}

/// What is online, for the page to show.
#[tokio::test]
async fn the_owner_reads_what_is_online() {
    use impresspress_core::blocks::site::{
        store,
        versions::{self, FileEntry},
        SiteShared,
    };
    let (site, mut owner) = Site::with_key_1().await;
    let versions = "/b/site/api/versions";
    let nothing = owner.ask(&site, "GET", versions, &Value::Null).await;
    assert_eq!(json(&nothing), json!({ "live": null }));

    let shared = SiteShared::default();
    let sha256 = sha256_hex(b"page");
    store::put(&site.ctx, &shared, &sha256, b"page")
        .await
        .expect("store a file");
    let files = vec![FileEntry {
        path: "index.html".into(),
        sha256: sha256.clone(),
        size: 4,
    }];
    let live = versions::publish(&site.ctx, &shared, 0, files)
        .await
        .expect("the database works")
        .expect("nothing is in the way");
    let answer = owner.ask(&site, "GET", versions, &Value::Null).await;
    assert_eq!(
        json(&answer),
        json!({ "live": {
            "number": 1,
            "published_at": live.published_at,
            "back_to": 0,
            "files": [{ "path": "index.html", "sha256": sha256, "size": 4 }],
        }})
    );
}
