//! What a sandbox of pages puts around its site: the bar at the end of every
//! page, and a content policy on every answer (`blocks::dev::site_frame`).
//!
//! The requests go through the `site-main` flow. Most tests drive a runtime
//! the production builder made, with the real `wafer-run/web` in front of a
//! store that holds a site. [`the_cases_are_one_table`] has a stand-in in the
//! web block's place, for the answers that one does not give today.
//!
//! Gated on `block-dev`: no build without it has a sandbox to look at.
#![cfg(feature = "block-dev")]

use std::{io::Read as _, sync::Arc};

use base64ct::{Base64, Encoding as _};
use impresspress_core::{
    blocks::{
        body_limit::{self, BodyLimitBlock},
        dev::{
            assets,
            site_frame::{
                self, content_security_policy, SiteFrameBlock, BAR_SCRIPT_PATH, BAR_TAG,
                WORKER_SCRIPT_PATH,
            },
            test_support::{dev_get, dev_post, FakeControl},
            Offer, ROUTES,
        },
    },
    builder::{fill_config_service, ImpresspressBuilder, RuntimeConfig},
    crypto::JwtSecret,
    endpoint_match::action_for_method,
    flows,
    test_support::{anon_msg, InMemoryStorageService, TestContext},
};
use serde_json::json;
use wafer_block::{
    core_types::{ErrorCode, LifecycleEvent, WaferError},
    http_codec::{build_http_message, collect_http_response, HttpResponseParts},
    meta::{META_RESP_CONTENT_TYPE, META_RESP_STATUS},
    MetaEntry,
};
use wafer_core::interfaces::{
    network::service::{NetworkError, NetworkService, Request, Response},
    storage::service::StorageService,
};
use wafer_run::{
    AuthLevel, Block, BlockInfo, Context, InputStream, Message, OutputStream, StaticConfigSource,
    Wafer, WaferBuilder,
};

// ---------------------------------------------------------------------------
// A site that runs
// ---------------------------------------------------------------------------

/// Where `wafer-run/web` reads the site.
const SITE: &str = flows::SITE_STORAGE_FOLDER;

/// Where the site is asked for.
const HOST: &str = "localhost:8788";

/// The files of the site most tests look at, with the types they are stored
/// with.
const FILES: [(&str, &str, &[u8]); 6] = [
    (
        "index.html",
        "text/html; charset=utf-8",
        b"<h1>Marigold Lane</h1>",
    ),
    ("about.html", "text/html; charset=utf-8", b"<h1>About</h1>"),
    (
        "css/style.css",
        "text/css; charset=utf-8",
        b"h1 { color: teal }",
    ),
    (
        "images/hut.png",
        "image/png",
        &[0x89, b'P', b'N', b'G', 0xff],
    ),
    (
        "images/logo.svg",
        "image/svg+xml; charset=utf-8",
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>",
    ),
    (".hidden", "text/plain; charset=utf-8", b"not served"),
];

async fn stored(files: &[(&str, &str, &[u8])]) -> Arc<dyn StorageService> {
    let storage = InMemoryStorageService::new();
    for (key, content_type, bytes) in files {
        storage
            .put(SITE, key, bytes, content_type)
            .await
            .expect("store a file of the site");
    }
    Arc::new(storage)
}

struct NoNetwork;

#[wafer_block::wafer_async_trait]
impl NetworkService for NoNetwork {
    async fn do_request(&self, request: &Request) -> Result<Response, NetworkError> {
        Err(NetworkError::Other(request.url.clone()))
    }
}

/// A runtime over `storage`, with what a sandbox that offers `offer` puts in
/// front of its site: the line `impresspress-web`'s runtime factory has.
async fn runtime(storage: Arc<dyn StorageService>, offer: Offer) -> Wafer {
    const SECRET: &str = "site-frame-test-secret-0123456789-0123456789";
    let database = wafer_block_sqlite::service::SQLiteDatabaseService::open_in_memory()
        .expect("open a database");
    let (mut builder, ()) = RuntimeConfig::new()
        .install(
            ImpresspressBuilder::new()
                .database(Arc::new(database), wafer_sql_utils::Backend::Sqlite)
                .storage(storage),
            |map| {
                let service = Arc::new(wafer_core::service_blocks::config::EnvConfigService::new());
                (fill_config_service(service, map), ())
            },
        )
        .expect("read the shared configuration");
    builder = builder
        .crypto(Arc::new(
            wafer_block_crypto::service::Argon2JwtCryptoService::new(SECRET.to_string())
                .expect("a usable secret"),
        ))
        .jwt_secret(JwtSecret::new(SECRET.to_string()).expect("a usable secret"))
        .network(Arc::new(NoNetwork))
        .logger(Arc::new(wafer_core::service_blocks::logger::TracingLogger));
    if offer.frames_site() {
        builder = site_frame::install(builder);
    }
    let mut wafer = builder.build().expect("build the runtime");
    wafer.seal().await.expect("seal the runtime");
    wafer
}

async fn ask(wafer: &Wafer, method: &str, path: &str) -> HttpResponseParts {
    ask_at(wafer, HOST, method, path).await
}

async fn ask_at(wafer: &Wafer, host: &str, method: &str, path: &str) -> HttpResponseParts {
    ask_with(wafer, method, path, &[("Host", host)]).await
}

async fn ask_with(
    wafer: &Wafer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> HttpResponseParts {
    let msg = build_http_message(method, path, "", "127.0.0.1", headers.iter().copied());
    collect_http_response(wafer.run("site-main", msg, InputStream::empty()).await).await
}

fn header<'a>(answer: &'a HttpResponseParts, name: &str) -> Option<&'a str> {
    let mut values = answer
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str());
    let value = values.next();
    assert_eq!(values.next(), None, "{name} is there once");
    value
}

/// Asserts that `answer` carries two policies: the one every answer of the
/// runtime has, then the site's.
async fn assert_both_policies(wafer: &Wafer, what: &str, answer: &HttpResponseParts) {
    let ours_alone = ask(wafer, "GET", "/health").await;
    let everywhere = header(&ours_alone, "Content-Security-Policy").expect("a policy");
    assert!(!everywhere.contains(','), "one policy: {everywhere}");
    assert_eq!(
        header(answer, "Content-Security-Policy"),
        Some(format!("{everywhere}, {}", content_security_policy(HOST)).as_str()),
        "{what}"
    );
}

/// A sandbox that offers `offer`, behind the router and the sign-in it has.
async fn sandbox(offer: Offer) -> TestContext {
    TestContext::with_admin()
        .await
        .with_auth_added()
        .await
        .with_dev_added_offering(FakeControl::new(), offer)
        .await
        .with_sign_in_added()
}

fn with_the_bar(page: &[u8]) -> Vec<u8> {
    [page, BAR_TAG.as_bytes()].concat()
}

// ---------------------------------------------------------------------------
// The site's answers
// ---------------------------------------------------------------------------

/// `/` is the site here, whatever it is in other deployments. An address the
/// site does not have is answered with its first page.
#[tokio::test]
async fn a_page_ends_with_the_bar_tag_and_carries_both_policies() {
    let wafer = runtime(stored(&FILES).await, Offer::Pages).await;
    for (path, page) in [
        ("/", "<h1>Marigold Lane</h1>"),
        ("/about.html", "<h1>About</h1>"),
        ("/about", "<h1>About</h1>"),
        ("/no-such-page", "<h1>Marigold Lane</h1>"),
    ] {
        let answer = ask(&wafer, "GET", path).await;
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(
            String::from_utf8_lossy(&answer.body),
            format!("{page}{BAR_TAG}"),
            "{path}"
        );
        assert_both_policies(&wafer, path, &answer).await;
    }
}

#[tokio::test]
async fn a_stylesheet_a_picture_and_an_svg_get_the_policy_and_keep_their_bytes() {
    let wafer = runtime(stored(&FILES).await, Offer::Pages).await;
    for path in ["css/style.css", "images/hut.png", "images/logo.svg"] {
        let (_, content_type, bytes) = FILES
            .into_iter()
            .find(|(key, ..)| *key == path)
            .expect("a file of the site");
        let answer = ask(&wafer, "GET", &format!("/{path}")).await;
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(
            header(&answer, "Content-Type"),
            Some(content_type),
            "{path}"
        );
        assert_eq!(answer.body, bytes, "{path}");
        assert_both_policies(&wafer, path, &answer).await;
    }
}

/// The site can also answer with an error, which reaches the frame another
/// way than a page does.
#[tokio::test]
async fn an_answer_that_is_an_error_carries_both_policies_too() {
    let wafer = runtime(stored(&FILES).await, Offer::Pages).await;
    for (method, path, status) in [
        ("GET", "/.hidden", 404),
        ("POST", "/", 501),
        ("DELETE", "/about.html", 501),
    ] {
        let what = format!("{method} {path}");
        let answer = ask(&wafer, method, path).await;
        assert_eq!(answer.status, status, "{what}");
        assert_eq!(header(&answer, "Content-Type"), Some("application/json"));
        assert_both_policies(&wafer, &what, &answer).await;
    }
}

/// Whoever deleted `index.html` opens `/` and finds the way back.
#[tokio::test]
async fn a_site_without_a_start_page_says_so_and_leads_to_the_workspace() {
    let about = [FILES[1]];
    let wafer = runtime(stored(&about).await, Offer::Pages).await;
    let answer = ask(&wafer, "GET", "/").await;
    assert_eq!(answer.status, 404);
    assert_eq!(
        header(&answer, "Content-Type"),
        Some("text/html; charset=utf-8")
    );
    assert_both_policies(&wafer, "no start page", &answer).await;
    let page = String::from_utf8(answer.body).expect("text");
    assert!(
        page.contains("<h1>This site has no start page yet</h1>"),
        "{page}"
    );
    assert!(
        page.contains("<a href=\"/b/dev/enter\">Change this site</a>"),
        "{page}"
    );
    assert!(!page.contains("<script"), "{page}");

    // In the workspace's preview the way would open the workspace inside itself.
    let framed = ask_with(
        &wafer,
        "GET",
        "/",
        &[("Host", HOST), ("Sec-Fetch-Dest", "iframe")],
    )
    .await;
    let framed = String::from_utf8(framed.body).expect("text");
    assert!(framed.contains("no start page yet"), "{framed}");
    assert!(!framed.contains("<a "), "{framed}");

    // Any other address that has nothing is what it was, and so is the rest
    // of the site.
    let hidden = ask(&wafer, "GET", "/.hidden").await;
    assert_eq!(header(&hidden, "Content-Type"), Some("application/json"));
    let about = ask(&wafer, "GET", "/about.html").await;
    assert_eq!(about.body, with_the_bar(b"<h1>About</h1>"));

    // The page is the draft's. A sandbox that offers everything leads to its
    // login page, as every site does that has nothing at `/`.
    let wafer = runtime(stored(&[]).await, Offer::Everything).await;
    assert_eq!(ask(&wafer, "GET", "/").await.status, 302);
}

/// The same site in a sandbox that offers everything is what it was: no
/// frame, no tag, one policy, and no script that no page asks for.
#[tokio::test]
async fn a_sandbox_that_offers_everything_frames_nothing() {
    let wafer = runtime(stored(&FILES).await, Offer::Everything).await;
    let everywhere = ask(&wafer, "GET", "/health").await;
    for (path, page) in [
        ("/about.html", "<h1>About</h1>"),
        ("/no-such-page", "<h1>Marigold Lane</h1>"),
    ] {
        let answer = ask(&wafer, "GET", path).await;
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(String::from_utf8_lossy(&answer.body), page, "{path}");
        assert_eq!(
            header(&answer, "Content-Security-Policy"),
            header(&everywhere, "Content-Security-Policy"),
            "{path}"
        );
    }

    let ctx = sandbox(Offer::Everything).await;
    let script = ctx.request(anon_msg("retrieve", BAR_SCRIPT_PATH)).await;
    assert_eq!(collect_http_response(script).await.status, 404);
}

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// `site_frame_cases.json`: what the site answers, and whether the bar's tag
/// is put after it. The policy is on every one of them, and what stands in
/// its two places depends on the host the request names.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    content_security_policy: String,
    hosts: Vec<Host>,
    bar: String,
    cases: Vec<Case>,
}

impl Table {
    fn policy_at(&self, host: &Host) -> String {
        self.content_security_policy
            .replace("{scripts}", &host.scripts)
            .replace("{connect}", &host.connect)
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    what: String,
    host: String,
    scripts: String,
    connect: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    what: String,
    method: String,
    path: String,
    status: u16,
    #[serde(rename = "type")]
    content_type: String,
    body: Option<String>,
    body_base64: Option<String>,
    bar: bool,
}

impl Case {
    fn bytes(&self) -> Vec<u8> {
        match (&self.body, &self.body_base64) {
            (Some(text), None) => text.clone().into_bytes(),
            (None, Some(encoded)) => Base64::decode_vec(encoded).expect("base64"),
            _ => panic!("{}: one body", self.what),
        }
    }
}

/// In the place of `wafer-run/web`: one answer, whatever is asked.
struct Answers(Result<(Vec<u8>, Vec<MetaEntry>), WaferError>);

#[wafer_block::wafer_async_trait]
impl Block for Answers {
    fn info(&self) -> BlockInfo {
        BlockInfo::new("wafer-run/web", "0.1.0", "test/web@v1", "one answer")
    }
    async fn handle(&self, _: &dyn Context, _: Message, _: InputStream) -> OutputStream {
        match self.0.clone() {
            Ok((body, meta)) => OutputStream::respond_with_meta(body, meta),
            Err(error) => OutputStream::error(error),
        }
    }
    async fn lifecycle(&self, _: &dyn Context, _: LifecycleEvent) -> Result<(), WaferError> {
        Ok(())
    }
}

/// The `site-main` flow over its real middleware, where every address is the
/// framed site's and the site has one answer.
async fn answering(site: Answers) -> Wafer {
    let mut wafer = WaferBuilder::default()
        .disable_inventory()
        .config_source(Arc::new(StaticConfigSource::default()))
        .build()
        .expect("build a bare runtime");
    let blocks: [(&str, Arc<dyn Block>); 7] = [
        (
            "wafer-run/security-headers",
            Arc::new(wafer_block_security_headers::SecurityHeadersBlock::new()),
        ),
        (
            "wafer-run/cors",
            Arc::new(wafer_block_cors::CorsBlock::new()),
        ),
        (
            "wafer-run/readonly-guard",
            Arc::new(wafer_block_readonly_guard::ReadonlyGuardBlock::new()),
        ),
        (
            body_limit::BLOCK_NAME,
            Arc::new(BodyLimitBlock::new(Vec::new(), Arc::new(Vec::new()))),
        ),
        (
            "wafer-run/router",
            Arc::new(wafer_block_router::RouterBlock::new()),
        ),
        (site_frame::BLOCK_NAME, Arc::new(SiteFrameBlock)),
        ("wafer-run/web", Arc::new(site)),
    ];
    for (name, block) in blocks {
        wafer.register_block(name, block).expect("register a block");
    }
    flows::register_site_main(&mut wafer, "*", "", &[]).expect("register the flow");
    wafer.add_block_config(
        "wafer-run/router",
        json!({ "routes": [{ "path": "/**", "block": site_frame::BLOCK_NAME }] }),
    );
    wafer.seal().await.expect("seal the runtime");
    wafer
}

fn policies(answer: &HttpResponseParts) -> Vec<&str> {
    header(answer, "Content-Security-Policy")
        .expect("a policy")
        .split(", ")
        .collect()
}

/// `wafer-run/web` sends no 304, no 206 and no page without its body today.
/// The rule holds for them all the same, so that it need not be thought of
/// again when it does.
#[tokio::test]
async fn the_cases_are_one_table() {
    let table: Table =
        serde_json::from_str(include_str!("site_frame_cases.json")).expect("read the table");
    assert_eq!(table.bar, BAR_TAG);
    let at = &table.hosts[0];

    for case in &table.cases {
        let bytes = case.bytes();
        let wafer = answering(Answers(Ok((
            bytes.clone(),
            vec![
                MetaEntry {
                    key: META_RESP_STATUS.to_string(),
                    value: case.status.to_string(),
                },
                MetaEntry {
                    key: META_RESP_CONTENT_TYPE.to_string(),
                    value: case.content_type.clone(),
                },
            ],
        ))))
        .await;
        let answer = ask_at(&wafer, &at.host, &case.method, &case.path).await;

        assert_eq!(answer.status, case.status, "{}", case.what);
        if case.status != 304 {
            assert_eq!(
                header(&answer, "Content-Type"),
                Some(case.content_type.as_str()),
                "{}",
                case.what
            );
        }
        let expected = if case.bar {
            with_the_bar(&bytes)
        } else {
            bytes
        };
        assert_eq!(
            String::from_utf8_lossy(&answer.body),
            String::from_utf8_lossy(&expected),
            "{}",
            case.what
        );
        assert_eq!(answer.body, expected, "{}", case.what);
        assert_eq!(
            policies(&answer)[1..],
            [table.policy_at(at)],
            "{}",
            case.what
        );
    }
}

/// A page runs the contact form's script and the bar's, by their full address,
/// and sends nothing but the form's message; the worker's script stands beside
/// them ([`WORKER_SCRIPT_PATH`] says why). A host that a policy cannot name
/// leaves a page with none of it, and is not repeated.
#[tokio::test]
async fn the_hosts_are_in_the_table_too() {
    let table: Table =
        serde_json::from_str(include_str!("site_frame_cases.json")).expect("read the table");
    let wafer = runtime(stored(&FILES).await, Offer::Pages).await;
    for host in &table.hosts {
        for path in ["/", "/.hidden"] {
            let answer = ask_at(&wafer, &host.host, "GET", path).await;
            assert_eq!(
                policies(&answer)[1..],
                [table.policy_at(host)],
                "{}, {path}",
                host.what
            );
        }
    }
}

/// The policy names the worker's script by the address the boot page registers
/// it at.
#[test]
fn the_workers_script_is_where_the_loader_registers_it() {
    let loader = include_str!("../../impresspress-bundle/assets/loader.js.tmpl");
    let registered = format!("const WORKER_URL = '{WORKER_SCRIPT_PATH}';");
    assert!(
        loader.lines().any(|line| line == registered),
        "{registered}"
    );
}

#[tokio::test]
async fn a_store_that_fails_is_answered_with_the_policy_and_its_own_error() {
    let wafer = answering(Answers(Err(WaferError::new(
        ErrorCode::Unavailable,
        "the store does not answer",
    ))))
    .await;
    let answer = ask(&wafer, "GET", "/").await;
    assert_eq!(answer.status, 503);
    assert_eq!(policies(&answer)[1..], [content_security_policy(HOST)]);
    let body: serde_json::Value = serde_json::from_slice(&answer.body).expect("an error is JSON");
    assert_eq!(body["message"], "the store does not answer");
}

// ---------------------------------------------------------------------------
// What is stored
// ---------------------------------------------------------------------------

/// What is written is a page; what is looked at is that page with our tag
/// after it. Neither the file, nor what is published, nor the download has
/// the tag in it.
#[tokio::test]
async fn what_was_written_is_what_is_read_back() {
    const PAGE: &str = "<h1>Marigold Lane Bakery</h1>";
    let ctx = TestContext::with_admin()
        .await
        .with_dev_added_offering(FakeControl::new(), Offer::Pages)
        .await;
    let written = collect_http_response(
        dev_post(
            &ctx,
            "/b/dev/api/files/write",
            json!({"path": "site/index.html", "content": PAGE, "expected_sha256": null}),
        )
        .await,
    )
    .await;
    assert_eq!(written.status, 200);

    let wafer = runtime(ctx.storage_service(), Offer::Pages).await;
    let shown = ask(&wafer, "GET", "/").await;
    assert_eq!(shown.body, with_the_bar(PAGE.as_bytes()));

    let read = collect_http_response(
        dev_post(
            &ctx,
            "/b/dev/api/files/read",
            json!({"path": "site/index.html"}),
        )
        .await,
    )
    .await;
    let read: serde_json::Value = serde_json::from_slice(&read.body).expect("the file as JSON");
    assert_eq!(read["content"], PAGE);

    assert_eq!(
        ctx.storage_get("wafer-run/web", "site", "index.html")
            .await
            .expect("the published page"),
        PAGE.as_bytes()
    );

    let download = collect_http_response(dev_get(&ctx, "/b/dev/api/export").await).await;
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(download.body)).expect("open the download");
    let mut downloaded = Vec::new();
    archive
        .by_name("index.html")
        .expect("the page is in the download")
        .read_to_end(&mut downloaded)
        .expect("read the page");
    assert_eq!(downloaded, PAGE.as_bytes());
}

// ---------------------------------------------------------------------------
// The bar's script
// ---------------------------------------------------------------------------

/// Whoever opens the site has not signed in, and the page they get asks for
/// the script. Nothing else of the workspace is there for them, except the
/// page that signs them in.
#[tokio::test]
async fn the_bars_script_needs_nobody_and_the_rest_of_the_workspace_an_administrator() {
    let ctx = sandbox(Offer::Pages).await;

    let src = BAR_TAG
        .split('"')
        .nth(1)
        .expect("the tag names its script first");
    assert_eq!(src, BAR_SCRIPT_PATH);
    let script = collect_http_response(ctx.request(anon_msg("retrieve", src)).await).await;
    assert_eq!(script.status, 200);
    assert_eq!(String::from_utf8_lossy(&script.body), assets::bar_js());
    assert_eq!(
        header(&script, "Content-Type"),
        Some("application/javascript; charset=utf-8")
    );

    // The address says nothing about the bytes, so a browser asks each time
    // whether its copy is still the script.
    assert_eq!(header(&script, "Cache-Control"), Some("no-cache"));
    let mut again = anon_msg("retrieve", src);
    again.set_meta(
        "http.header.if-none-match",
        header(&script, "ETag").expect("the script has a validator"),
    );
    assert_eq!(
        collect_http_response(ctx.request(again).await).await.status,
        304
    );

    let mut refused = 0;
    for route in ROUTES.iter().filter(|row| row.auth == AuthLevel::Admin) {
        let path = route.template.replace("{id}", "x").replace("{name}", "x");
        let asked = anon_msg(action_for_method(route.method), &path);
        let answer = collect_http_response(ctx.request(asked).await).await;
        assert_eq!(answer.status, 401, "{path}");
        refused += 1;
    }
    assert_eq!(refused, ROUTES.len() - 2, "every row but two");
}
