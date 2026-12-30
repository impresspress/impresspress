//! A site over HTTP, for the tests of its owner's page: a runtime of the site's
//! blocks alone, through its `site-main` flow, as a browser asks it.
//!
//! Included with `mod site_over_http;`; without a `main.rs` it is no test of its
//! own.

use std::sync::Arc;

use impresspress_core::{
    builder::{fill_config_service, ImpresspressBuilder, RuntimeConfig},
    routing::OwnAnswer,
    test_support::TestContext,
    util::sha256_hex,
};
use serde_json::{json, Value};
use wafer_block::http_codec::{build_http_message, collect_http_response, HttpResponseParts};
use wafer_core::{
    clients::database::{self as db, Record},
    interfaces::network::service::{NetworkError, NetworkService, Request, Response},
};
use wafer_run::{InputStream, Wafer};

pub const CODE_SETTING: &str = "IMPRESSPRESS__SITE__CODE_FINGERPRINT";
pub const BAKERY: &str = "https://bakery.example";

pub fn key(n: u32) -> String {
    format!("site_{n:032}")
}

pub fn code(n: u32) -> String {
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
pub async fn runtime(ctx: &TestContext, settings: &[(&str, &str)]) -> Wafer {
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

pub struct Site {
    pub ctx: TestContext,
    pub wafer: Wafer,
}

impl Site {
    /// A site that takes the code `n`, with these settings and no key yet.
    pub async fn waiting_with(n: u32, settings: &[(&str, &str)]) -> Self {
        let ctx = TestContext::with_site().await;
        let fingerprint = sha256_hex(code(n).as_bytes());
        let settings = [&[(CODE_SETTING, fingerprint.as_str())], settings].concat();
        let wafer = runtime(&ctx, &settings).await;
        Self { ctx, wafer }
    }

    /// A site with key 1, made with code 1, and the browser that made it.
    pub async fn with_key_1() -> (Self, Browser) {
        Self::with_key_1_and(&[]).await
    }

    /// [`Self::with_key_1`], and these settings.
    pub async fn with_key_1_and(settings: &[(&str, &str)]) -> (Self, Browser) {
        let site = Self::waiting_with(1, settings).await;
        let mut browser = Browser::at(BAKERY);
        let made = browser.make_key(&site, code(1), key(1)).await;
        assert_eq!(made.status, 204, "{}", text(&made));
        (site, browser)
    }

    /// The rows of `table`, as the block that owns it reads them.
    pub async fn rows(&self, table: &str) -> Vec<Record> {
        let (block, _) = table.rsplit_once("__").expect("the name of a table");
        let owner = self.ctx.clone().running_as(&block.replace("__", "/"));
        db::list_all(&owner, table, vec![])
            .await
            .expect("read a table")
    }
}

/// A browser with the page open at one address. It keeps the site's cookie.
#[derive(Clone)]
pub struct Browser {
    pub origin: String,
    pub cookie: Option<String>,
}

impl Browser {
    pub fn at(origin: &str) -> Self {
        Self {
            origin: origin.to_string(),
            cookie: None,
        }
    }

    /// What a browser says of a request that its page makes. One on plain http
    /// that is not from the same computer says nothing of `Sec-Fetch-Site`.
    pub fn headers(&self) -> Vec<(&str, &str)> {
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

    pub async fn ask(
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

    pub async fn make_key(&mut self, site: &Site, code: String, key: String) -> HttpResponseParts {
        let body = json!({ "code": code, "key": key });
        self.ask(site, "POST", "/b/site/api/key", &body).await
    }
}

pub async fn send(
    site: &Site,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> HttpResponseParts {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let msg = build_http_message(method, path, query, "127.0.0.1", headers.iter().copied());
    let body = match body {
        Value::Null => InputStream::empty(),
        Value::String(text) => InputStream::from_bytes(text.clone().into_bytes()),
        body => InputStream::from_bytes(body.to_string().into_bytes()),
    };
    collect_http_response(site.wafer.run("site-main", msg, body).await).await
}

pub fn text(answer: &HttpResponseParts) -> String {
    String::from_utf8_lossy(&answer.body).into_owned()
}

pub fn json(answer: &HttpResponseParts) -> Value {
    serde_json::from_slice(&answer.body).unwrap_or_else(|e| panic!("{e}: {}", text(answer)))
}

pub fn headers<'a>(answer: &'a HttpResponseParts, name: &str) -> Vec<&'a str> {
    answer
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

pub fn refuses(answer: &HttpResponseParts, status: u16, why: &str) {
    assert_eq!(answer.status, status, "{}", text(answer));
    assert_eq!(json(answer), json!({ "error": why }));
    assert_eq!(headers(answer, "Set-Cookie"), Vec::<&str>::new());
    assert_eq!(headers(answer, "Cache-Control"), ["no-store"]);
}
