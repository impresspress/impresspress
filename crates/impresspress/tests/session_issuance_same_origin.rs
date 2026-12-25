//! A request that hands out a session must come from this site (SEC-03).
//!
//! `POST /b/auth/api/login`, `/signup` and `/refresh` are public and set the
//! `auth_token` cookie. The cookie-authenticated CSRF layer
//! (`csrf::enforce_origin_policy`) exempts them, since they carry no verified
//! session, so before this check a cross-site `<form enctype="text/plain">`
//! whose body happened to be valid JSON signed the victim's browser into the
//! attacker's account (login CSRF). Each of those handlers now obtains a
//! `csrf::SessionIssuance` first, which refuses a cross-origin browser request
//! (even one from an origin `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS` allows),
//! and decodes its body only when it is declared `application/json`.
//!
//! These drive the runtime the native binary builds: `build_native_runtime`,
//! the shared `boot`, and the `site-main` flow, so the CORS step, the router,
//! auth-meta extraction, both CSRF layers and the real handlers all run.

use std::{collections::HashMap, path::Path, sync::Arc};

use impresspress_core::{
    blocks::auth::{
        config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        repo::{sessions, users},
    },
    builder::{boot, GrantSource, InitPolicy},
    config_vars::{CORS_ALLOWED_ORIGINS_KEY, FRONTEND_URL_KEY},
    csrf::ORIGIN_BLOCKED_REASON,
    platform_state::variables,
    test_support::migration_history::build_admin_before_edit_tracking,
};
use impresspress_native::InfraConfig;
use impresspress_password::pepper::PasswordPeppers;
use impresspress_server::{build_native_runtime, AppHooks, NativeBootHooks};
use wafer_block::{http_codec, InputStream};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_run::Wafer;

const ADMIN_EMAIL: &str = "admin@example.com";
const ADMIN_PASSWORD: &str = "correct-horse-battery-staple";
/// An origin the deployment lists in `WAFER_RUN_SHARED__CORS_ALLOWED_ORIGINS`.
const PARTNER_ORIGIN: &str = "https://partner.example";
/// The database, among the files of a [`Site`].
const DATABASE: &str = "session_issuance.sqlite3";

fn infra_for(db_path: &Path, storage_root: &Path) -> InfraConfig {
    InfraConfig {
        listen: "127.0.0.1:0".to_string(),
        db_type: wafer_sql_utils::Backend::Sqlite,
        db_path: db_path
            .to_str()
            .expect("db path is valid utf-8")
            .to_string(),
        db_url: None,
        storage_type: "local".to_string(),
        storage_root: storage_root
            .to_str()
            .expect("storage root is valid utf-8")
            .to_string(),
        model_cache_dir: "data/models".to_string(),
        listener: Default::default(),
    }
}

/// A booted runtime with a bootstrapped admin, signups open and
/// [`PARTNER_ORIGIN`] allowed by CORS.
struct Site {
    wafer: Arc<Wafer>,
    database: Arc<dyn DatabaseService>,
    files: tempfile::TempDir,
}

async fn start() -> Site {
    start_over(tempfile::tempdir().expect("tempdir"), &[]).await
}

/// Start `site` again on the files it left, with `env` exported as well.
async fn restart(site: Site, env: &[(&str, &str)]) -> Site {
    let Site {
        wafer,
        database,
        files,
    } = site;
    drop((wafer, database));
    start_over(files, env).await
}

/// Start the site whose files are in `tmp`, with `env` exported on top of
/// what every site here exports.
async fn start_over(tmp: tempfile::TempDir, env: &[(&str, &str)]) -> Site {
    let db_path = tmp.path().join(DATABASE);
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let infra = infra_for(&db_path, &storage_root);

    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    let mut app_env = HashMap::from([
        (
            BOOTSTRAP_ADMIN_EMAIL_KEY.to_string(),
            ADMIN_EMAIL.to_string(),
        ),
        (
            BOOTSTRAP_ADMIN_PASSWORD_KEY.to_string(),
            ADMIN_PASSWORD.to_string(),
        ),
        (
            CORS_ALLOWED_ORIGINS_KEY.to_string(),
            PARTNER_ORIGIN.to_string(),
        ),
    ]);
    app_env.extend(
        env.iter()
            .map(|(key, value)| (key.to_string(), value.to_string())),
    );
    let mut wafer = build_native_runtime(
        &infra,
        database.clone(),
        &app_env,
        PasswordPeppers::default(),
        AppHooks::none(),
    )
    .await
    .expect("build impresspress runtime");
    let report = boot(
        &mut wafer,
        &NativeBootHooks,
        GrantSource::PreInstalled(
            "build_native_runtime loads them from the platform database into \
             ImpresspressBuilder::wrap_grants before build()",
        ),
        InitPolicy::Reported,
    )
    .await
    .expect("seal");
    assert!(report.ok, "boot must succeed: {report:?}");
    wafer
        .run_start_lifecycle()
        .await
        .expect("every block starts");
    Site {
        wafer: wafer.bind_all(),
        database,
        files: tmp,
    }
}

/// What came back: status, headers (lower-cased names) and the body.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    fn sets_session_cookie(&self) -> bool {
        self.session_cookie().is_some()
    }

    fn session_cookie(&self) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| value.as_str())
            .find(|value| value.starts_with("auth_token="))
    }

    fn header(&self, wanted: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
    }

    /// The origin refusal: a 403 giving [`ORIGIN_BLOCKED_REASON`], with no
    /// session cookie.
    fn assert_origin_refusal(&self) {
        assert_eq!(self.status, 403, "body: {}", self.body);
        assert_eq!(
            self.json()["message"],
            ORIGIN_BLOCKED_REASON,
            "refused for where it came from, nothing else: {}",
            self.body
        );
        assert!(
            !self.sets_session_cookie(),
            "a refused request sets no session cookie: {:?}",
            self.headers
        );
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("a JSON body ({e}): {}", self.body))
    }
}

/// The headers a browser on this site sends with a `fetch` POST of JSON.
const SAME_ORIGIN_JSON: &[(&str, &str)] = &[
    ("origin", "http://localhost"),
    ("sec-fetch-site", "same-origin"),
    ("content-type", "application/json"),
];

/// The headers a cross-site `<form enctype="text/plain">` POST carries.
const CROSS_SITE_FORM: &[(&str, &str)] = &[
    ("origin", "https://evil.example"),
    ("sec-fetch-site", "cross-site"),
    ("content-type", "text/plain"),
];

/// POST `body` to `path` through `site-main`, from `127.0.0.1` to `localhost`,
/// with `headers` on top of `Host` and `Accept: application/json`.
async fn post(site: &Site, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
    post_to("localhost", site, path, headers, body).await
}

/// [`post`] to the site as `host`.
async fn post_to(
    host: &str,
    site: &Site,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let mut all: Vec<(&str, &str)> = vec![("host", host), ("accept", "application/json")];
    all.extend_from_slice(headers);
    let msg = http_codec::build_http_message("POST", path, "", "127.0.0.1", all);
    let parts = http_codec::collect_http_response(
        site.wafer
            .run(
                "site-main",
                msg,
                InputStream::from_bytes(body.as_bytes().to_vec()),
            )
            .await,
    )
    .await;
    Answer {
        status: parts.status,
        headers: parts
            .headers
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect(),
        body: String::from_utf8_lossy(&parts.body).into_owned(),
    }
}

fn admin_credentials() -> String {
    serde_json::json!({ "email": ADMIN_EMAIL, "password": ADMIN_PASSWORD }).to_string()
}

async fn rows(site: &Site, table: &str) -> i64 {
    site.database
        .count(table, &[])
        .await
        .unwrap_or_else(|e| panic!("count {table}: {e}"))
}

/// The review's reproduction: a cross-site `text/plain` form whose body is
/// valid JSON (`x` soaks up the `=` a form inserts) posts the attacker's
/// credentials. It is refused before the password is checked: no cookie, no
/// session.
#[tokio::test]
async fn a_cross_site_text_plain_login_is_refused_and_signs_no_one_in() {
    let site = start().await;
    let before = rows(&site, sessions::TABLE).await;

    let body = format!(r#"{{"email":"{ADMIN_EMAIL}","password":"{ADMIN_PASSWORD}","x":"="}}"#);
    let answer = post(&site, "/b/auth/api/login", CROSS_SITE_FORM, &body).await;

    answer.assert_origin_refusal();
    assert_eq!(
        rows(&site, sessions::TABLE).await,
        before,
        "a refused login starts no session"
    );
}

/// Without Fetch Metadata, an `Origin` naming another site is cross-origin.
#[tokio::test]
async fn a_login_from_a_foreign_origin_without_fetch_metadata_is_refused() {
    let site = start().await;
    let answer = post(
        &site,
        "/b/auth/api/login",
        &[
            ("origin", "https://evil.example"),
            ("content-type", "application/json"),
        ],
        &admin_credentials(),
    )
    .await;
    answer.assert_origin_refusal();
}

/// This site's own page signs in as it always has.
#[tokio::test]
async fn a_same_origin_json_login_signs_in() {
    let site = start().await;
    let answer = post(
        &site,
        "/b/auth/api/login",
        SAME_ORIGIN_JSON,
        &admin_credentials(),
    )
    .await;
    assert_eq!(answer.status, 200, "body: {}", answer.body);
    assert!(answer.sets_session_cookie(), "{:?}", answer.headers);
}

/// An API client, the CLI or `curl` sends no browser headers at all. There
/// is no victim's browser to forge such a request from, so it is admitted.
#[tokio::test]
async fn a_json_login_with_no_browser_headers_signs_in() {
    let site = start().await;
    let answer = post(
        &site,
        "/b/auth/api/login",
        &[("content-type", "application/json")],
        &admin_credentials(),
    )
    .await;
    assert_eq!(answer.status, 200, "body: {}", answer.body);
    assert!(answer.json()["access_token"].is_string(), "{}", answer.body);
}

/// CORS lets an allowlisted origin read responses; it does not let that
/// origin obtain this site's session (user decision 5).
#[tokio::test]
async fn a_login_from_a_cors_allowlisted_origin_is_refused() {
    let site = start().await;
    let answer = post(
        &site,
        "/b/auth/api/login",
        &[
            ("origin", PARTNER_ORIGIN),
            ("sec-fetch-site", "cross-site"),
            ("content-type", "application/json"),
        ],
        &admin_credentials(),
    )
    .await;
    assert_eq!(
        answer.header("access-control-allow-origin"),
        Some(PARTNER_ORIGIN),
        "precondition: the deployment's CORS step allows this origin: {:?}",
        answer.headers
    );
    answer.assert_origin_refusal();
}

/// Defence in depth: even from this site, a body not declared as JSON is not
/// decoded as JSON. A `text/plain` body is what a cross-site form can send
/// without a preflight.
#[tokio::test]
async fn a_same_origin_text_plain_login_is_a_415_and_signs_no_one_in() {
    let site = start().await;
    let before = rows(&site, sessions::TABLE).await;
    let answer = post(
        &site,
        "/b/auth/api/login",
        &[
            ("origin", "http://localhost"),
            ("sec-fetch-site", "same-origin"),
            ("content-type", "text/plain"),
        ],
        &admin_credentials(),
    )
    .await;
    assert_eq!(answer.status, 415, "body: {}", answer.body);
    assert!(!answer.sets_session_cookie(), "{:?}", answer.headers);
    assert_eq!(rows(&site, sessions::TABLE).await, before);
}

/// A cross-site signup is refused before the account is written, so it
/// creates nothing, not merely no session.
#[tokio::test]
async fn a_cross_site_signup_creates_no_account() {
    let site = start().await;
    let before = rows(&site, users::TABLE).await;
    let answer = post(
        &site,
        "/b/auth/api/signup",
        &[
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("content-type", "application/json"),
        ],
        r#"{"email":"planted@example.com","password":"correct-horse-battery"}"#,
    )
    .await;
    answer.assert_origin_refusal();
    assert_eq!(
        rows(&site, users::TABLE).await,
        before,
        "a refused signup writes no account"
    );
}

/// A cross-site refresh is refused before the presented token is looked at:
/// it is not rotated away or treated as a replay, so the client that holds it
/// can still refresh with it.
#[tokio::test]
async fn a_cross_site_refresh_leaves_the_presented_token_live() {
    let site = start().await;
    let signed_in = post(
        &site,
        "/b/auth/api/login",
        SAME_ORIGIN_JSON,
        &admin_credentials(),
    )
    .await;
    assert_eq!(signed_in.status, 200, "body: {}", signed_in.body);
    let refresh_token = signed_in.json()["refresh_token"]
        .as_str()
        .expect("login hands out a refresh token")
        .to_string();
    let body = serde_json::json!({ "refresh_token": refresh_token }).to_string();

    let refused = post(
        &site,
        "/b/auth/api/refresh",
        &[
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("content-type", "application/json"),
        ],
        &body,
    )
    .await;
    refused.assert_origin_refusal();

    let rotated = post(&site, "/b/auth/api/refresh", SAME_ORIGIN_JSON, &body).await;
    assert_eq!(
        rotated.status, 200,
        "the token the refused refresh presented is still live: {}",
        rotated.body
    );
    assert!(rotated.sets_session_cookie(), "{:?}", rotated.headers);
}

/// What an older release stored as the address of every site that set none.
const OLD_DEFAULT_ADDRESS: &str = "http://localhost:5173";

/// The files of a site that a release from before edit tracking ran, with
/// `address` stored and marked `updated_by`.
async fn older_site(address: &str, updated_by: &str) -> tempfile::TempDir {
    let files = tempfile::tempdir().expect("tempdir");
    let infra = infra_for(&files.path().join(DATABASE), files.path());
    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    build_admin_before_edit_tracking(&database, infra.db_type)
        .await
        .expect("build the older database");
    variables::set(
        &database,
        FRONTEND_URL_KEY,
        address,
        "Frontend URL",
        "",
        None,
    )
    .await
    .expect("store the address");
    let row = variables::find_by_key(&database, FRONTEND_URL_KEY)
        .await
        .expect("read the address")
        .expect("the address is stored");
    let marked = HashMap::from([("updated_by".to_string(), serde_json::json!(updated_by))]);
    database
        .update(variables::TABLE, &row.id, marked)
        .await
        .expect("mark the address");
    files
}

/// A site in a home or office network sets its address in the environment and
/// starts again. The address takes the place of a stored one that serves
/// nobody, and people sign in over plain http: of the old default, which
/// nobody chose, and of one the site cannot use, whoever saved it. An address
/// that works and that an administrator has saved stays, the value of the old
/// default included, and the refusal says where it is changed.
#[tokio::test]
async fn an_address_from_the_environment_replaces_one_that_serves_nobody() {
    const ADDRESS: &str = "http://192.168.1.5:8090";
    const WITH_A_PATH: &str = "http://192.168.1.5:8090/app";
    const ADMINISTRATOR: &str = "the-administrators-id";
    for (address, updated_by, replaced) in [
        (OLD_DEFAULT_ADDRESS, "", true),
        (OLD_DEFAULT_ADDRESS, variables::PRE_UPGRADE_SENTINEL, true),
        (WITH_A_PATH, "", true),
        (WITH_A_PATH, variables::PRE_UPGRADE_SENTINEL, true),
        (WITH_A_PATH, ADMINISTRATOR, true),
        (OLD_DEFAULT_ADDRESS, ADMINISTRATOR, false),
    ] {
        let case = format!("{address}, {updated_by:?}");
        let files = older_site(address, updated_by).await;
        let site = start_over(files, &[(FRONTEND_URL_KEY, ADDRESS)]).await;

        let answer = post_to(
            "192.168.1.5:8090",
            &site,
            "/b/auth/api/login",
            &[("origin", ADDRESS), ("content-type", "application/json")],
            &admin_credentials(),
        )
        .await;
        let stored = variables::find_by_key(&site.database, FRONTEND_URL_KEY)
            .await
            .expect("read the address")
            .expect("the address is stored");

        if replaced {
            assert_eq!(answer.status, 200, "{case}: {}", answer.body);
            let cookie = answer.session_cookie().expect("a session cookie");
            assert!(!cookie.contains("Secure"), "{case}: {cookie}");
            assert_eq!(stored.value, ADDRESS, "{case}");
            assert!(!variables::is_pinned(&stored), "{case}");
        } else {
            assert_eq!(answer.status, 400, "{case}: {}", answer.body);
            assert_eq!(
                answer.json()["message"],
                "Signing in over http needs this site's address. Set \
                 WAFER_RUN_SHARED__FRONTEND_URL=http://192.168.1.5:8090 in the server's \
                 environment and start it again, or open the site over https. An address that an \
                 administrator has saved in the settings stays: change it there, as \"Site \
                 address\", on the server's own machine at http://localhost:<port>.",
                "{case}"
            );
            assert_eq!(stored.value, address, "{case}");
        }
    }
}

/// The headers a browser sends with a `fetch` POST of JSON from a page on
/// plain http, with `session` as its cookie.
fn from_page<'a>(page: &'a str, session: &'a str) -> [(&'a str, &'a str); 3] {
    [
        ("origin", page),
        ("cookie", session),
        ("content-type", "application/json"),
    ]
}

/// A proxy in front of the site may put a name of its own in `Host`. On plain
/// http a browser then says only which page a request comes from, and a page
/// at the site's address is the site's own: somebody signs in there, saves
/// something and signs out, and a page of another site does none of it. Until
/// the address is set, signing in says to set it.
#[tokio::test]
async fn behind_a_proxy_the_page_at_the_sites_address_is_its_own() {
    const ADDRESS: &str = "http://nas.lan";
    const ANOTHER_SITE: &str = "http://evil.example";
    const LOGIN: &str = "/b/auth/api/login";
    const ROLES: &str = "/b/admin/api/iam/roles";
    const LOGOUT: &str = "/b/auth/api/logout";
    /// What the proxy puts in `Host`: its own address, or the name it knows
    /// the server by.
    const PROXIED_AS: [&str; 2] = ["127.0.0.1:8090", "app:8090"];
    let credentials = admin_credentials();
    let signed_out = from_page(ADDRESS, "");

    let site = start().await;
    for host in PROXIED_AS {
        let refused = post_to(host, &site, LOGIN, &signed_out, &credentials).await;
        assert_eq!(refused.status, 400, "{host}: {}", refused.body);
        assert_eq!(
            refused.json()["message"],
            "Signing in over http needs this site's address. Set WAFER_RUN_SHARED__FRONTEND_URL \
             to it in the server's environment and start it again, or open the site over https.",
            "{host}"
        );
    }

    let site = restart(site, &[(FRONTEND_URL_KEY, ADDRESS)]).await;
    for host in PROXIED_AS {
        let elsewhere = from_page(ANOTHER_SITE, "");
        let refused = post_to(host, &site, LOGIN, &elsewhere, &credentials).await;
        refused.assert_origin_refusal();
        let answer = post_to(host, &site, LOGIN, &signed_out, &credentials).await;
        assert_eq!(answer.status, 200, "{host}: {}", answer.body);
        let cookie = answer.session_cookie().expect("a session cookie");
        assert!(!cookie.contains("Secure"), "{host}: {cookie}");
        let session = cookie.split(';').next().expect("the cookie's value");

        let signed_in = from_page(ADDRESS, session);
        let elsewhere = from_page(ANOTHER_SITE, session);
        let role = serde_json::json!({ "name": format!("editor at {host}") }).to_string();
        let refused = post_to(host, &site, ROLES, &elsewhere, &role).await;
        refused.assert_origin_refusal();
        let saved = post_to(host, &site, ROLES, &signed_in, &role).await;
        assert_eq!(saved.status, 200, "{host}: {}", saved.body);

        let refused = post_to(host, &site, LOGOUT, &elsewhere, "").await;
        refused.assert_origin_refusal();
        let answer = post_to(host, &site, LOGOUT, &signed_in, "").await;
        assert_eq!(answer.status, 303, "{host}: {}", answer.body);
        let after = post_to(host, &site, ROLES, &signed_in, &role).await;
        assert_eq!(after.status, 401, "{host}: {}", after.body);
    }
}
