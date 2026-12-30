#![cfg(feature = "block-contact")]
//! A runtime that names its blocks (`ImpresspressBuilder::only_blocks`): it
//! has the public routes of those blocks and nothing else, recognises nobody,
//! and reads no table of the accounts. A runtime that names none has every
//! block, as before.
//!
//! Each named runtime here runs on a database that one with every block filled
//! first: an administrator, their session and an API key are in it.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use impresspress_core::{
    blocks::{
        all_block_infos,
        auth::{
            config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
            JWT_SECRET_KEY,
        },
    },
    builder::{
        self, fill_config_service, BootHooks, GrantSource, ImpresspressBuilder, InitPolicy,
        RuntimeConfig, SeedError,
    },
    crypto::JwtSecret,
    flows::SITE_STORAGE_FOLDER,
    migration_helper::RUN_MIGRATIONS_KEY,
    routing::{ExtraRoute, OwnAnswer, RouteAccess},
    test_support::{
        d1_shaped::{D1Shaped, Ledger, RoundTrip},
        InMemoryStorageService,
    },
};
use serde_json::{json, Value};
use wafer_block::http_codec::{build_http_message, collect_http_response};
use wafer_core::interfaces::{
    network::service::{NetworkError, NetworkService, Request, Response},
    storage::service::StorageService,
};
use wafer_run::{
    AuthLevel, Block, BlockEndpoint, BlockInfo, Context, InputStream, Message, OutputStream,
    RuntimeError, Wafer,
};
use wafer_sql_utils::Backend;

const SYSTEM: &str = "impresspress/system";
const CONTACT: &str = "impresspress/contact";
const NAMED: &[&str] = &[SYSTEM, CONTACT];

const SECRET: &str = "named-blocks-test-secret-0123456789abcdefghij";
const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "correct-horse-battery-staple";

const NO_PAGE: &str = "There is no page at this address.";
/// What a browser asks for when a person opens an address.
const BROWSER: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// The page of the site itself, which `wafer-run/web` has for every address
/// that is not the router's.
const SITE_PAGE: &str = "<h1>The bakery</h1>";

struct NoNetwork;

#[wafer_block::wafer_async_trait]
impl NetworkService for NoNetwork {
    async fn do_request(&self, req: &Request) -> Result<Response, NetworkError> {
        Err(NetworkError::Other(format!("no network: {}", req.url)))
    }
}

struct NothingToSeed;

#[wafer_block::wafer_async_trait]
impl BootHooks for NothingToSeed {
    async fn seed_after_admin_init(&self, _wafer: &mut Wafer) -> Result<(), SeedError> {
        Ok(())
    }
}

/// A builder over the database at `path` with what every runtime needs, and
/// without what only one with accounts does.
async fn platform(path: &Path, ledger: Arc<Ledger>) -> ImpresspressBuilder {
    let mut config = RuntimeConfig::new();
    config.both(RUN_MIGRATIONS_KEY, "1");
    for (key, value) in [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD),
    ] {
        config.service_only(key, value, "the first administrator of the test's site");
    }
    let (builder, ()) = config
        .install(
            ImpresspressBuilder::new()
                .database(Arc::new(D1Shaped::open(path, ledger)), Backend::Sqlite),
            |map| {
                let service = wafer_core::service_blocks::config::EnvConfigService::new();
                (fill_config_service(Arc::new(service), map), ())
            },
        )
        .expect("install the config surfaces");
    let storage = InMemoryStorageService::new();
    storage
        .put(
            SITE_STORAGE_FOLDER,
            "index.html",
            SITE_PAGE.as_bytes(),
            "text/html; charset=utf-8",
        )
        .await
        .expect("store the site's page");
    builder
        .storage(Arc::new(storage))
        .network(Arc::new(NoNetwork))
        .logger(Arc::new(wafer_core::service_blocks::logger::TracingLogger))
        // A secret that a start of a target makes; none is made here.
        .config_source(Arc::new(wafer_run::StaticConfigSource::new(HashMap::from(
            [(
                "IMPRESSPRESS__PRODUCTS__WEBHOOK_SECRET".to_string(),
                "whsec_of_the_test".to_string(),
            )],
        ))))
}

fn with_accounts(builder: ImpresspressBuilder) -> ImpresspressBuilder {
    let crypto = wafer_block_crypto::service::Argon2JwtCryptoService::new(SECRET.to_string());
    builder
        .crypto(Arc::new(crypto.expect("a crypto service")))
        .jwt_secret(JwtSecret::new(SECRET.to_string()).expect("a usable secret"))
}

/// A builder that nothing is asked of but whether it builds.
async fn named(names: &'static [&'static str]) -> ImpresspressBuilder {
    let dir = tempfile::tempdir().expect("a folder");
    platform(&dir.path().join("site.sqlite3"), Arc::default())
        .await
        .only_blocks(names)
}

/// What stopped the build.
fn refusal(builder: ImpresspressBuilder) -> String {
    match builder.build() {
        Ok(_) => panic!("the runtime was built"),
        Err(e) => e.to_string(),
    }
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        let named = |(key, _): &&(String, String)| key.eq_ignore_ascii_case(name);
        self.headers.iter().find(named).map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.body))
    }

    /// Whether this is the one answer of an address that does not exist: the
    /// sentence as plain text, or in the JSON of an error.
    fn is_no_page(&self) -> bool {
        let content_type = self.header("content-type").unwrap_or_default();
        self.status == 404
            && self.header("location").is_none()
            && if content_type.starts_with("text/plain") {
                self.body == NO_PAGE
            } else {
                content_type.starts_with("application/json")
                    && self.json()["message"] == json!(NO_PAGE)
            }
    }
}

struct Site {
    wafer: Wafer,
}

impl Site {
    async fn boot(builder: ImpresspressBuilder) -> Self {
        let mut wafer = builder.build().expect("the runtime builds");
        let report = builder::boot(
            &mut wafer,
            &NothingToSeed,
            GrantSource::PreInstalled("the test's site has none"),
            InitPolicy::Reported,
        )
        .await
        .expect("the runtime boots");
        assert!(report.ok, "every block initializes: {report:?}");
        Self { wafer }
    }

    /// Send `method path` through the flow a listener runs, from `ip`.
    async fn send(
        &self,
        ip: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let same_site = [
            ("host", "example.test"),
            ("origin", "https://example.test"),
            ("sec-fetch-site", "same-origin"),
        ];
        let headers = same_site.iter().chain(headers).copied();
        let msg = build_http_message(method, path, "", ip, headers);
        let body = InputStream::from_bytes(body.as_bytes().to_vec());
        let parts = collect_http_response(self.wafer.run("site-main", msg, body).await).await;
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&parts.body).into_owned(),
        }
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Answer {
        self.send("203.0.113.1", "GET", path, headers, "").await
    }
}

/// A credential as a request carries it: the name of its header, and its value.
type Credential = (&'static str, String);

/// Fill the database at `path` with a runtime of every block, and answer the
/// administrator's token, cookie and API key. Each of them opens the
/// administrator's pages there, by a read of the accounts that a [`Ledger`]
/// records.
async fn administrator_of(path: &Path) -> [Credential; 3] {
    let ledger = Arc::<Ledger>::default();
    let site = Site::boot(with_accounts(platform(path, ledger.clone()).await)).await;
    let json_body = ("content-type", "application/json");
    let login = json!({ "email": EMAIL, "password": PASSWORD }).to_string();
    let login = site
        .send(
            "203.0.113.1",
            "POST",
            "/b/auth/api/login",
            &[json_body],
            &login,
        )
        .await;
    assert_eq!(login.status, 200, "{}", login.body);
    let token = login.json()["access_token"]
        .as_str()
        .expect("a token")
        .to_string();
    let bearer = format!("Bearer {token}");
    let key = site
        .send(
            "203.0.113.1",
            "POST",
            "/b/auth/api/api-keys",
            &[json_body, ("authorization", &bearer)],
            r#"{"name":"the test's key"}"#,
        )
        .await;
    let key = key.json()["key"].as_str().expect("a key").to_string();
    let credentials = [
        ("authorization", bearer),
        ("cookie", format!("auth_token={token}")),
        ("authorization", format!("ApiKey {key}")),
    ];
    for (header, value) in &credentials {
        ledger.take();
        let messages = site
            .get("/b/contact/api/messages", &[(header, value)])
            .await;
        assert_eq!(messages.status, 200, "{value}: {}", messages.body);
        assert_ne!(reads_of_accounts(&ledger.take()), Vec::<String>::new());
    }
    credentials
}

/// Every statement of `sent` that names a table of the accounts.
fn reads_of_accounts(sent: &[RoundTrip]) -> Vec<String> {
    let of_accounts = |text: &str| {
        ["wafer_run__auth__", "impresspress__admin__user_roles"]
            .iter()
            .any(|table| text.contains(table))
    };
    sent.iter()
        .flat_map(|trip| &trip.sent)
        .map(|statement| format!("{} {:?}", statement.sql, statement.params))
        .filter(|statement| of_accounts(statement))
        .collect()
}

/// The inspector's declaration, which `all_block_infos` leaves out: it is
/// the runtime's own block.
fn inspector(wafer: &Wafer) -> BlockInfo {
    let infos = wafer.block_infos();
    let info = infos.iter().find(|info| info.name == "wafer-run/inspector");
    BlockInfo::clone(info.expect("the runtime has an inspector"))
}

/// Every address of the build with each method, as anybody: the public answer
/// of a named block, or the one 404. No refusal says that there is something
/// to sign in to, and no table of the accounts is asked.
#[tokio::test]
async fn no_credential_opens_anything() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("site.sqlite3");
    let credentials = administrator_of(&path).await;

    let ledger = Arc::<Ledger>::default();
    let site = Site::boot(platform(&path, ledger.clone()).await.only_blocks(NAMED)).await;
    let mut blocks = all_block_infos();
    blocks.push(inspector(&site.wafer));

    let mut asked = 0_u32;
    let mut opened = BTreeSet::new();
    let paths: BTreeSet<&str> = blocks
        .iter()
        .flat_map(|block| block.endpoints.iter().map(|ep| ep.path.as_str()))
        .collect();
    assert!(paths.len() > 100, "the build has its blocks: {paths:?}");
    let parameter = regex::Regex::new(r"\{[^}]*\}").expect("a pattern");
    for pattern in paths {
        let address = parameter.replace_all(pattern, "x");
        for method in METHODS {
            let public = blocks
                .iter()
                .filter(|block| NAMED.contains(&block.name.as_str()))
                .flat_map(|block| &block.endpoints)
                .any(|ep| {
                    ep.path == pattern
                        && ep.method.to_string() == method
                        && ep.auth == AuthLevel::Public
                });
            let nobody = [None];
            let as_anybody = nobody.into_iter().chain(credentials.iter().map(Some));
            for credential in as_anybody {
                asked += 1;
                // A visitor of their own each time, for the form's limits.
                let ip = format!("198.51.{}.{}", asked / 250, asked % 250);
                let mut headers = vec![("accept", BROWSER)];
                headers.extend(credential.map(|(name, value)| (*name, value.as_str())));
                let answer = site.send(&ip, method, &address, &headers, "").await;
                let what = format!(
                    "{method} {address} as {credential:?}: {} {}",
                    answer.status, answer.body
                );
                assert!(![302, 401, 403].contains(&answer.status), "{what}");
                if public {
                    assert!(!answer.is_no_page() && answer.status < 500, "{what}");
                    opened.insert(format!("{method} {pattern}"));
                } else {
                    assert!(answer.is_no_page(), "{what}");
                }
            }
        }
    }

    // Below `/b/` the router's 404 is the answer, never the site's own page,
    // which the flow has for the addresses outside it. That page is the same
    // for everybody.
    for credential in std::iter::once(None).chain(credentials.iter().map(Some)) {
        let mut headers = vec![("accept", BROWSER)];
        headers.extend(credential.map(|(name, value)| (*name, value.as_str())));
        for address in ["/b/nothing", "/b/nothing/index.html", "/b/admin/users/x/y"] {
            let answer = site.get(address, &headers).await;
            assert!(answer.is_no_page(), "{address}: {}", answer.body);
        }
        for address in ["/index.html", "/a/page"] {
            let answer = site.get(address, &headers).await;
            assert_eq!(answer.body, SITE_PAGE, "{address} as {credential:?}");
        }
    }

    assert_eq!(
        opened.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "GET /b/contact/form",
            "GET /b/contact/form.js",
            "GET /b/contact/sent",
            "GET /b/static/{filename}",
            "GET /health",
            "POST /b/contact/api/messages",
        ],
        "the public routes of the two blocks answer"
    );
    let sent = ledger.take();
    assert!(!sent.is_empty(), "the runtime used its database");
    assert_eq!(reads_of_accounts(&sent), Vec::<String>::new());
}

/// An address below a named block that the block does not declare public does
/// not exist: neither one it never heard of nor its administrator's.
#[tokio::test]
async fn an_undeclared_address_below_a_named_block_is_404() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("site.sqlite3");
    let site = Site::boot(platform(&path, Arc::default()).await.only_blocks(NAMED)).await;

    for address in [
        "/b/contact/nothing",
        "/b/contact/api/messages",
        "/b/contact",
        "/",
    ] {
        let page = site.get(address, &[("accept", BROWSER)]).await;
        assert!(
            page.is_no_page(),
            "{address}: {} {}",
            page.status,
            page.body
        );
        assert_eq!(
            page.header("content-type")
                .map(|t| t.starts_with("text/plain")),
            Some(!address.contains("/api/")),
            "{address}: a browser reads text, a call gets JSON"
        );
        let call = site.get(address, &[("accept", "application/json")]).await;
        assert!(
            call.is_no_page(),
            "{address}: {} {}",
            call.status,
            call.body
        );
        assert_eq!(call.json()["message"], json!(NO_PAGE), "{address}");
    }
}

/// The three descriptions, as `headers` get them.
async fn descriptions(site: &Site, headers: &[(&str, &str)]) -> [Answer; 3] {
    [
        site.get("/openapi.json", headers).await,
        site.get("/.well-known/agent.json", headers).await,
        site.get("/b/webmcp/manifest.json", headers).await,
    ]
}

/// No description names what the runtime does not answer, whoever asks.
#[tokio::test]
async fn the_descriptions_name_only_what_answers() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("site.sqlite3");
    let [(header, token), ..] = administrator_of(&path).await;
    let site = Site::boot(platform(&path, Arc::default()).await.only_blocks(NAMED)).await;

    for headers in [vec![], vec![(header, token.as_str())]] {
        let [openapi, card, manifest] = descriptions(&site, &headers).await;
        assert!(card.is_no_page(), "no agent answers here: {}", card.body);
        for document in [&openapi, &manifest] {
            assert_eq!(document.status, 200, "{}", document.body);
            for absent in ["/b/auth", "/b/admin", "/b/inspector"] {
                assert!(
                    !document.body.contains(absent),
                    "{absent}: {}",
                    document.body
                );
            }
        }
        assert_eq!(
            operations(&openapi.json()),
            BTreeSet::from(["POST /b/contact/api/messages".to_string()]),
            "the one public route that has a schema"
        );
    }

    // And only those the runtime was told to have: the script is one of them.
    let path = dir.path().join("another.sqlite3");
    let site = platform(&path, Arc::default())
        .await
        .only_blocks(NAMED)
        .own_answers(&[OwnAnswer::OpenApi]);
    let site = Site::boot(site).await;
    for own in OwnAnswer::ALL {
        let answer = site.get(own.address(), &[]).await;
        assert_eq!(answer.is_no_page(), *own != OwnAnswer::OpenApi, "{own:?}");
    }
}

struct Probe;

#[wafer_block::wafer_async_trait]
impl Block for Probe {
    fn info(&self) -> BlockInfo {
        BlockInfo::new("test/probe", "0.0.1", "http-handler@v1", "answers").endpoints(
            ["/b/probe", "/"]
                .map(|address| BlockEndpoint::get(address).auth(AuthLevel::Public))
                .into(),
        )
    }

    async fn handle(&self, _: &dyn Context, _: Message, _: InputStream) -> OutputStream {
        OutputStream::respond(b"the probe".to_vec())
    }
}

#[tokio::test]
async fn a_route_that_nobody_can_open_stops_the_build() {
    const WITH_PROBE: &[&str] = &["test/probe"];
    for access in [RouteAccess::Authenticated, RouteAccess::Admin] {
        let refused = refusal(
            named(WITH_PROBE)
                .await
                .extra_block("test/probe", Arc::new(Probe))
                .add_extra_route(ExtraRoute::refined("/b/probe", "test/probe", access)),
        );
        assert!(refused.contains("/b/probe"), "{refused}");
        assert!(refused.contains("nobody can sign in"), "{refused}");
    }

    // Nor does one that opens addresses its block does not declare.
    let undeclared = named(WITH_PROBE)
        .await
        .extra_block("test/probe", Arc::new(Probe))
        .add_route("/b/probe", "test/probe", RouteAccess::Public);
    let refused = refusal(undeclared);
    assert!(refused.contains("/b/probe"), "{refused}");
    assert!(refused.contains("ExtraRoute::refined"), "{refused}");

    // Nor does one to a block that is not named: it would never answer.
    let to_another = named(WITH_PROBE)
        .await
        .extra_block("test/probe", Arc::new(Probe))
        .add_extra_route(ExtraRoute::refined(
            "/b/write-to-us",
            CONTACT,
            RouteAccess::Public,
        ));
    let refused = refusal(to_another);
    assert!(refused.contains("/b/write-to-us"), "{refused}");
    assert!(refused.contains(CONTACT), "{refused}");

    // A public one answers, `/` too: no other page of the runtime claims it.
    let dir = tempfile::tempdir().expect("a folder");
    let public = platform(&dir.path().join("site.sqlite3"), Arc::default())
        .await
        .only_blocks(WITH_PROBE)
        .extra_block("test/probe", Arc::new(Probe))
        .add_extra_route(ExtraRoute::refined(
            "/b/probe",
            "test/probe",
            RouteAccess::Public,
        ))
        .add_extra_route(ExtraRoute::refined("/", "test/probe", RouteAccess::Public));
    let site = Site::boot(public).await;
    for address in ["/b/probe", "/"] {
        assert_eq!(site.get(address, &[]).await.body, "the probe", "{address}");
    }
    let undeclared = site.get("/b/probe/more", &[]).await;
    assert!(
        undeclared.is_no_page(),
        "the block declares no such address"
    );
    let unnamed = site.get("/b/contact/form", &[]).await;
    assert!(unnamed.is_no_page(), "the block is not named");
}

#[tokio::test]
async fn an_unknown_name_stops_the_build() {
    let refused = refusal(named(&[SYSTEM, "impresspress/contcat"]).await);
    assert!(refused.contains("impresspress/contcat"), "{refused}");

    // A block that is there without being named is as much of a mistake.
    let unnamed = named(NAMED)
        .await
        .extra_block("test/probe", Arc::new(Probe));
    let refused = refusal(unnamed);
    assert!(refused.contains("test/probe"), "{refused}");

    // The blocks that are accounts.
    for block in ["impresspress/auth-ui", "impresspress/admin"] {
        let names: &'static [&'static str] = Box::leak(Box::new([block]));
        let refused = refusal(named(names).await);
        assert!(refused.contains(block), "{refused}");
    }

    // The card is an agent's, and no such runtime has one.
    let refused = refusal(named(NAMED).await.own_answers(&[OwnAnswer::AgentCard]));
    assert!(refused.contains("/.well-known/agent.json"), "{refused}");

    // A secret says that somebody expects to sign in.
    let secret = JwtSecret::new(SECRET.to_string()).expect("a usable secret");
    let refused = refusal(named(NAMED).await.jwt_secret(secret));
    assert!(refused.contains("without accounts"), "{refused}");
}

/// No crypto service is asked for, so a named block that needs one is named
/// before the runtime starts.
#[tokio::test]
async fn a_block_that_needs_crypto_is_named_at_the_start() {
    struct Signs;

    #[wafer_block::wafer_async_trait]
    impl Block for Signs {
        fn info(&self) -> BlockInfo {
            BlockInfo::new("test/signs", "0.0.1", "http-handler@v1", "signs")
                .requires(vec!["wafer-run/crypto".into()])
        }

        async fn handle(&self, _: &dyn Context, _: Message, _: InputStream) -> OutputStream {
            OutputStream::respond(Vec::new())
        }
    }

    let dir = tempfile::tempdir().expect("a folder");
    let mut wafer = platform(&dir.path().join("site.sqlite3"), Arc::default())
        .await
        .only_blocks(&["test/signs"])
        .extra_block("test/signs", Arc::new(Signs))
        .build()
        .expect("the runtime builds");
    let error = wafer
        .seal()
        .await
        .expect_err("the block's crypto is missing");
    assert!(matches!(error, RuntimeError::BlocksNotFound(_)), "{error}");
    let error = error.to_string();
    assert!(error.contains("test/signs"), "{error}");
    assert!(error.contains("wafer-run/crypto"), "{error}");
}

/// Every page of the shared layout links its styles and scripts below
/// `/b/static/`, which `impresspress/system` answers. A block with a public
/// page like that requires it, so a runtime that names one without the other
/// is told before it starts.
#[tokio::test]
async fn a_block_with_public_pages_needs_their_styles() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut wafer = platform(&dir.path().join("contact.sqlite3"), Arc::default())
        .await
        .only_blocks(&[CONTACT])
        .build()
        .expect("the runtime builds");
    let error = wafer.seal().await.expect_err("the styles are missing");
    assert!(matches!(error, RuntimeError::BlocksNotFound(_)), "{error}");
    let error = error.to_string();
    assert!(error.contains(CONTACT), "{error}");
    assert!(error.contains(SYSTEM), "{error}");

    // Every block of the build that can be named, and what its pages link to.
    let accounts = ["impresspress/admin", "impresspress/auth-ui"];
    let mut blocks = all_block_infos();
    blocks.retain(|block| !accounts.contains(&block.name.as_str()));
    let names: Vec<&'static str> = blocks
        .iter()
        .map(|block| &*block.name.clone().leak())
        .collect();
    let crypto = wafer_block_crypto::service::Argon2JwtCryptoService::new(SECRET.to_string());
    let builder = platform(&dir.path().join("all.sqlite3"), Arc::default())
        .await
        .crypto(Arc::new(crypto.expect("a crypto service")))
        .only_blocks(names.leak());
    let site = Site::boot(builder).await;
    let parameter = regex::Regex::new(r"\{[^}]*\}").expect("a pattern");
    let mut with_pages = BTreeSet::new();
    for block in &blocks {
        for endpoint in &block.endpoints {
            if endpoint.auth != AuthLevel::Public || endpoint.method.to_string() != "GET" {
                continue;
            }
            let address = parameter.replace_all(&endpoint.path, "x");
            let page = site.get(&address, &[("accept", BROWSER)]).await;
            if page.body.contains("/b/static/") {
                with_pages.insert(block.name.as_str());
            }
        }
    }
    let requires_them = |block: &&BlockInfo| block.requires.iter().any(|name| name == SYSTEM);
    let requiring = blocks.iter().filter(requires_them);
    let requiring: BTreeSet<&str> = requiring.map(|block| block.name.as_str()).collect();
    assert_eq!(requiring, with_pages);
    assert!(with_pages.contains(CONTACT), "{with_pages:?}");
}

/// The account page's public settings say what the runtime has.
#[cfg(feature = "block-userportal")]
#[tokio::test]
async fn the_portal_settings_offer_only_what_is_there() {
    const PORTAL: &str = "impresspress/userportal";
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("site.sqlite3");
    let settings_of = async |builder| {
        let site = Site::boot(builder).await;
        site.get("/b/userportal/config", &[]).await.json()
    };
    let every_block = settings_of(with_accounts(platform(&path, Arc::default()).await)).await;
    assert_eq!(every_block["allow_signup"], json!("true"));
    assert_eq!(every_block["features"]["files"], json!(true));

    let builder = platform(&path, Arc::default()).await;
    let named = settings_of(builder.only_blocks(&[SYSTEM, PORTAL])).await;
    assert_eq!(named["allow_signup"], json!("false"), "{named}");
    assert_eq!(named["enable_oauth"], json!("false"), "{named}");
    for (feature, there) in [
        ("files", false),
        ("products", false),
        ("legal_pages", false),
        ("userportal", true),
    ] {
        assert_eq!(named["features"][feature], json!(there), "{feature}");
    }
}

/// `METHOD /path` of every operation an OpenAPI document describes.
fn operations(openapi: &Value) -> BTreeSet<String> {
    let paths = openapi["paths"].as_object().expect("paths");
    paths
        .iter()
        .flat_map(|(path, operations)| {
            let methods = operations.as_object().expect("operations").keys();
            methods.map(move |method| format!("{} {path}", method.to_uppercase()))
        })
        .collect()
}

/// A line of `tests/snapshots/*.endpoints.json`: what a block declares, as it
/// was reviewed.
struct Declared {
    operation: String,
    level: String,
    tool: Option<String>,
}

/// The committed snapshot of what `block` declares, as `kind`.
fn snapshot(block: &BlockInfo, kind: &str) -> PathBuf {
    let stem = block.name.rsplit('/').next().expect("a name");
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{}.{kind}.json", stem.replace('-', "_")))
}

fn declared_by(blocks: &[BlockInfo]) -> Vec<Declared> {
    let of_block = |block: &BlockInfo| {
        let file = snapshot(block, "endpoints");
        let lines =
            std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        serde_json::from_str::<Vec<String>>(&lines).expect("a list of lines")
    };
    let lines = blocks.iter().flat_map(of_block);
    lines
        .map(|line| {
            let words: Vec<&str> = line.split(' ').collect();
            Declared {
                operation: format!("{} {}", words[0], words[1]),
                level: words[2].to_string(),
                tool: words[3..]
                    .iter()
                    .find_map(|word| word.strip_prefix("tool="))
                    .map(str::to_string),
            }
        })
        .collect()
}

/// Every operation of `tests/snapshots/*.openapi.json` whose block this build
/// has.
fn described_in_the_snapshots() -> BTreeSet<String> {
    let blocks = all_block_infos();
    let files = blocks.iter().map(|block| snapshot(block, "openapi"));
    // A block without an operation to describe has no file.
    let documents = files.filter_map(|file| std::fs::read_to_string(file).ok());
    documents
        .flat_map(|text| operations(&serde_json::from_str(&text).expect("a document")))
        .collect()
}

/// A runtime that names no blocks has every route, each behind the level its
/// block declares, and describes them all to an administrator. A token secret
/// is still required.
#[tokio::test]
async fn without_the_call_nothing_changes() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("site.sqlite3");
    let refused = refusal(
        platform(&path, Arc::default()).await.crypto(Arc::new(
            wafer_block_crypto::service::Argon2JwtCryptoService::new(SECRET.to_string())
                .expect("a crypto service"),
        )),
    );
    assert!(refused.contains(JWT_SECRET_KEY), "{refused}");
    let own_answers =
        with_accounts(platform(&path, Arc::default()).await).own_answers(OwnAnswer::ALL);
    let refused = refusal(own_answers);
    assert!(refused.contains("only_blocks"), "{refused}");

    let [(header, token), ..] = administrator_of(&path).await;
    let site = Site::boot(with_accounts(platform(&path, Arc::default()).await)).await;
    let declared = declared_by(&all_block_infos());

    let [openapi, card, manifest] = descriptions(&site, &[(header, &token)]).await;
    assert_eq!(operations(&openapi.json()), described_in_the_snapshots());
    // Both say how to sign in, and have the product's name when none is set.
    let bearer =
        json!({ "bearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" } });
    assert_eq!(openapi.json()["info"]["title"], "Impresspress");
    assert_eq!(openapi.json()["components"]["securitySchemes"], bearer);
    assert_eq!(card.json()["name"], "Impresspress");
    assert_eq!(card.json()["security_schemes"], bearer);
    let interfaces = card.json()["supported_interfaces"].clone();
    assert_eq!(interfaces.as_array().map(Vec::len), Some(1));
    let tools: BTreeSet<String> = declared.iter().filter_map(|it| it.tool.clone()).collect();
    let names = |list: &Value, name: &str| -> BTreeSet<String> {
        let list = list.as_array().expect("a list").iter();
        list.map(|it| it[name].as_str().expect("a name").to_string())
            .collect()
    };
    assert!(!tools.is_empty());
    assert_eq!(names(&manifest.json()["tools"], "name"), tools);
    // The card names a skill by its block, its method and its path.
    let slug = |operation: &String| {
        let (method, path) = operation.split_once(' ').expect("two words");
        let path = path.trim_start_matches('/').replace('/', "_");
        format!("{}_{}", method.to_lowercase(), path.replace(['{', '}'], ""))
    };
    let skills: BTreeSet<String> = names(&card.json()["skills"], "id")
        .iter()
        .map(|id| {
            id.splitn(3, '/')
                .nth(2)
                .expect("org/block/skill")
                .replace("...", "")
        })
        .collect();
    let described: BTreeSet<String> = described_in_the_snapshots().iter().map(slug).collect();
    assert_eq!(skills, described);

    let mut refused = 0;
    for it in declared.iter().filter(|it| it.level != "public") {
        let (method, address) = it.operation.split_once(' ').expect("two words");
        let address = address.replace(['{', '}'], "");
        let answer = site
            .send(
                "203.0.113.1",
                method,
                &address,
                &[("accept", "application/json")],
                "",
            )
            .await;
        assert_eq!(answer.status, 401, "{}: {}", it.operation, answer.body);
        refused += 1;
    }
    assert!(refused > 100, "{refused} routes ask who is there");

    // `/` still sends a visitor to the sign-in page.
    let root = site.get("/", &[("accept", BROWSER)]).await;
    assert_eq!(root.status, 302);
    assert_eq!(root.header("location"), Some("/b/auth/login"));
}
