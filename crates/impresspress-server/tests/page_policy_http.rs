//! The content policy the ticket form's page is served under, over HTTP and
//! the `site-main` flow: what every page has, plus the challenge's host.

use std::{collections::HashMap, path::Path, sync::Arc};

use impresspress_core::{
    blocks::{
        auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        page_policy,
        tickets::config as tickets,
    },
    config_vars::CSP_DIRECTIVES_KEY,
    flows::site_main,
    test_support::CapturedEvents,
};
use impresspress_native::InfraConfig;
use impresspress_server::{start_native, AppHooks, IMPRESSPRESS_LISTENER_FLOW};
use reqwest::Method;
use serde_json::{json, Value};
use wafer_run::Wafer;

const FORM: &str = "/b/tickets/submit";
const CHALLENGE: &str = "https://challenges.cloudflare.com";
const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "correct-horse-battery-staple";

struct Site {
    wafer: Arc<Wafer>,
    logged: CapturedEvents,
    address: String,
    client: reqwest::Client,
    token: String,
}

impl Site {
    /// A new site with the tickets block on.
    async fn start(folder: &Path, settings: &[(&str, &str)]) -> Self {
        Self::start_on(
            folder,
            settings,
            IMPRESSPRESS_LISTENER_FLOW,
            AppHooks::none(),
        )
        .await
    }

    /// The same behind the flow `flow`.
    async fn start_on(
        folder: &Path,
        settings: &[(&str, &str)],
        flow: &str,
        hooks: AppHooks,
    ) -> Self {
        let storage_root = folder.join("storage");
        std::fs::create_dir_all(&storage_root).expect("create storage root");
        let infra = InfraConfig {
            listen: "127.0.0.1:0".to_string(),
            db_type: wafer_sql_utils::Backend::Sqlite,
            db_path: folder.join("site.sqlite3").display().to_string(),
            db_url: None,
            storage_type: "local".to_string(),
            storage_root: storage_root.display().to_string(),
            model_cache_dir: "data/models".to_string(),
            listener: Default::default(),
        };
        let database =
            impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
                .await
                .expect("construct sqlite database service");
        let app_env: HashMap<String, String> = [
            (BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL),
            (BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD),
        ]
        .iter()
        .chain(settings)
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
        let logged = CapturedEvents::install();
        let wafer = start_native(&infra, database, &app_env, Default::default(), flow, hooks)
            .await
            .expect("the server starts");
        let mut site = Self {
            wafer,
            address: format!(
                "http://{}",
                logged.listening_address().expect("the server listens")
            ),
            logged,
            client: reqwest::Client::new(),
            token: String::new(),
        };
        let session = site
            .send(
                Method::POST,
                "/b/auth/api/login",
                json!({ "email": EMAIL, "password": PASSWORD }),
            )
            .await;
        site.token = session["access_token"]
            .as_str()
            .expect("an access token")
            .to_string();
        site.toggle_tickets().await;
        site
    }

    async fn toggle_tickets(&self) {
        self.send(
            Method::POST,
            "/b/admin/blocks/impresspress--tickets/toggle",
            Value::Null,
        )
        .await;
    }

    /// How often the log said that the form's challenge does not load.
    fn said_blocked(&self) -> usize {
        self.logged
            .events()
            .iter()
            .filter_map(|event| event.fields.get("message"))
            .filter(|message| message.contains("nobody can send the form"))
            .count()
    }

    /// Send `body` as the admin; the answer, `Null` when it is not JSON.
    async fn send(&self, method: Method, path: &str, body: Value) -> Value {
        let answer = self
            .client
            .request(method, format!("{}{path}", self.address))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .expect("the server answers");
        let status = answer.status();
        let text = answer.text().await.expect("read the answer");
        assert!(status.is_success(), "{path}: {status} {text}");
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Everything the form needs to take reports.
    async fn open_the_form(&self) {
        for (key, value) in [
            (tickets::PUBLIC_ENABLED, "true"),
            (tickets::TURNSTILE_SITE_KEY, "site-key"),
            (tickets::TURNSTILE_SECRET_KEY, "turnstile-secret"),
            (tickets::IDENTITY_SECRET, "independent-identity-secret"),
        ] {
            self.send(
                Method::PATCH,
                &format!("/b/admin/api/settings/{key}"),
                json!({ "value": value }),
            )
            .await;
        }
        self.send(
            Method::POST,
            "/b/tickets/api/admin/types",
            json!({ "key": "content", "title": "Content issue", "sort_order": 1, "public_visible": true }),
        )
        .await;
    }

    /// The policy `path` is served under, and its body.
    async fn policy(&self, method: Method, path: &str) -> (String, String) {
        let answer = self
            .client
            .request(method, format!("{}{path}", self.address))
            .header("accept", "text/html")
            .send()
            .await
            .expect("the server answers");
        let policies: Vec<_> = answer
            .headers()
            .get_all("content-security-policy")
            .iter()
            .map(|value| value.to_str().expect("a text").to_string())
            .collect();
        (
            policies.join(", "),
            answer.text().await.expect("read the answer"),
        )
    }

    /// The policy of a page that declares nothing.
    async fn site_policy(&self) -> String {
        self.policy(Method::GET, "/b/auth/login").await.0
    }
}

/// `policy`'s directives by name.
fn directives(policy: &str) -> HashMap<&str, Vec<&str>> {
    policy
        .split(';')
        .filter_map(|directive| {
            let mut words = directive.split_ascii_whitespace();
            Some((words.next()?, words.collect()))
        })
        .collect()
}

#[tokio::test]
async fn the_ticket_form_alone_may_load_its_challenge() {
    let folder = tempfile::tempdir().expect("tempdir");
    let site = Site::start(folder.path(), &[]).await;
    let everywhere = site.site_policy().await;
    assert!(
        !everywhere.is_empty() && !everywhere.contains(CHALLENGE),
        "{everywhere}"
    );

    // Without the form the policy of every page is enforced as well.
    let (policy, page) = site.policy(Method::GET, FORM).await;
    assert!(
        page.contains("Reporting is temporarily unavailable"),
        "{page}"
    );
    assert!(
        policy.split(", ").any(|enforced| enforced == everywhere),
        "{policy}"
    );

    site.open_the_form().await;
    let mut expected = directives(&everywhere);
    for name in ["script-src", "frame-src"] {
        expected
            .get_mut(name)
            .unwrap_or_else(|| panic!("{name} in {everywhere}"))
            .push(CHALLENGE);
    }
    let (policy, page) = site.policy(Method::GET, FORM).await;
    assert!(page.contains("cf-turnstile"), "{page}");
    assert!(!policy.contains(','), "one policy: {policy}");
    assert_eq!(directives(&policy), expected);
    assert_eq!(site.policy(Method::HEAD, FORM).await.0, policy);

    for (method, path) in [
        (Method::GET, "/b/tickets/submit/"),
        (Method::GET, "/b/tickets/Submit"),
        (Method::GET, "/b/tickets/submitted"),
        (Method::POST, FORM),
        (Method::POST, "/b/tickets/api/submissions"),
        (Method::GET, "/b/auth/login"),
        (Method::GET, "/"),
    ] {
        let (policy, page) = site.policy(method.clone(), path).await;
        assert_eq!(policy, everywhere, "{method} {path}");
        assert!(!page.contains("cf-turnstile"), "{method} {path}: {page}");
    }

    assert_eq!(site.said_blocked(), 0, "the flow has the step");

    // A block that is off has no pages.
    site.toggle_tickets().await;
    let (policy, page) = site.policy(Method::GET, FORM).await;
    assert!(!page.contains("cf-turnstile"), "{page}");
    assert!(
        policy.split(", ").any(|enforced| enforced == everywhere),
        "{policy}"
    );
    site.wafer.shutdown().await;
}

/// The site's own directives that a browser reads before, or instead of, the
/// ones the page names.
#[tokio::test]
async fn the_challenge_is_allowed_beside_what_the_site_allows() {
    let elem = "script-src-elem 'self' 'unsafe-inline' https://cdn.test";
    for (own, name, sources) in [
        (
            elem,
            "script-src-elem",
            &["'self'", "'unsafe-inline'", "https://cdn.test", CHALLENGE][..],
        ),
        (elem, "frame-src", &["'self'", CHALLENGE]),
        (
            "child-src https://video.test",
            "frame-src",
            &["https://video.test", CHALLENGE],
        ),
        (
            "default-src https://widgets.test",
            "frame-src",
            &["'self'", "https://widgets.test", CHALLENGE],
        ),
        (
            "default-src https://widgets.test",
            "script-src",
            &["'self'", "'unsafe-inline'", CHALLENGE],
        ),
    ] {
        let folder = tempfile::tempdir().expect("tempdir");
        let site = Site::start(folder.path(), &[(CSP_DIRECTIVES_KEY, own)]).await;
        site.open_the_form().await;
        let (policy, page) = site.policy(Method::GET, FORM).await;
        assert!(page.contains("cf-turnstile"), "{page}");
        assert_eq!(directives(&policy)[name], sources, "{own}: {policy}");
        site.wafer.shutdown().await;
    }
}

#[tokio::test]
async fn a_site_that_allows_the_challenge_everywhere_names_it_once() {
    let folder = tempfile::tempdir().expect("tempdir");
    let by_hand = format!("script-src {CHALLENGE}; frame-src {CHALLENGE}");
    let site = Site::start(folder.path(), &[(CSP_DIRECTIVES_KEY, &by_hand)]).await;
    site.open_the_form().await;

    let everywhere = site.site_policy().await;
    assert_eq!(everywhere.matches(CHALLENGE).count(), 2, "{everywhere}");
    let (policy, page) = site.policy(Method::GET, FORM).await;
    assert!(page.contains("cf-turnstile"), "{page}");
    assert_eq!(policy, everywhere);
    site.wafer.shutdown().await;
}

/// A consumer's flow from before the step is told so by the first form that is
/// served without its challenge, and by no other page.
#[tokio::test]
async fn a_flow_without_the_step_is_named_once() {
    const FLOW: &str = "own-flow";
    let hooks = AppHooks {
        register_blocks: Box::new(Ok),
        register_post_build: Box::new(|wafer, _storage| {
            let mut flow: Value = serde_json::from_str(site_main::JSON)?;
            flow["id"] = FLOW.into();
            flow["steps"]
                .as_array_mut()
                .expect("steps")
                .retain(|step| step["block"] != page_policy::BLOCK_NAME);
            wafer.add_flow_json(&flow.to_string())?;
            Ok(())
        }),
        ..AppHooks::none()
    };
    let folder = tempfile::tempdir().expect("tempdir");
    let site = Site::start_on(folder.path(), &[], FLOW, hooks).await;
    site.policy(Method::GET, FORM).await;
    assert_eq!(site.said_blocked(), 0, "there is no form yet");

    site.open_the_form().await;
    for _ in 0..2 {
        let (policy, page) = site.policy(Method::GET, FORM).await;
        assert!(page.contains("cf-turnstile"), "{page}");
        assert!(!policy.contains(CHALLENGE), "{policy}");
    }
    assert_eq!(site.said_blocked(), 1);
    site.wafer.shutdown().await;
}
