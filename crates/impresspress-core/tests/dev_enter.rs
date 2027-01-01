//! `GET /b/dev/enter` — the sandbox's one-click entry page.
//!
//! What a host test can reach: who may load the page, what it is rendered
//! with, and that those credentials really do open the workspace through the
//! auth block's login route. That an exported site has no such page is
//! `tests/site_runtime.rs`'s to show: a site build has neither the route nor
//! the code. The script's half — the `fetch`, the cookie, the navigation —
//! runs only in a browser, and
//! `crates/impresspress-web/tests/e2e/dev-enter.spec.ts` drives it there.
#![cfg(feature = "block-dev")]

use impresspress_core::{
    blocks::{
        auth::{
            config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
            repo::users::InitialRole,
        },
        dev::{
            self,
            test_support::{dev_with_accounts, dev_with_accounts_offering, FakeControl},
            Offer,
        },
    },
    test_support::{anon_msg, output_html, output_http_header, output_http_status, TestContext},
};
use wafer_run::Message;

/// The sandbox admin a browser build seeds (`impresspress-web/src/config.rs`),
/// under other values so no assertion here can be satisfied by the address
/// the workspace guide prints.
const EMAIL: &str = "sandbox-owner@example.com";
const PASSWORD: &str = "seeded-sandbox-password";

/// A browser navigation, as `dev_page.rs` builds one.
fn navigation(mut msg: Message) -> Message {
    msg.set_meta(
        "http.header.accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    );
    msg
}

/// A workspace whose bootstrap admin exists and is configured, as a booted
/// sandbox's is: the two config keys, and the account they created.
async fn sandbox() -> TestContext {
    sandbox_offering(Offer::Everything).await
}

async fn sandbox_offering(offer: Offer) -> TestContext {
    let mut ctx = dev_with_accounts_offering(FakeControl::new(), offer).await;
    ctx.set_config(BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL);
    ctx.set_config(BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD);
    ctx.seed_account(EMAIL, PASSWORD, InitialRole::Admin).await;
    ctx
}

/// The value of `attribute` on the page, HTML-unescaped enough for the plain
/// values these tests use.
fn attribute<'a>(html: &'a str, attribute: &str) -> &'a str {
    let open = format!("{attribute}=\"");
    let start = html
        .find(&open)
        .unwrap_or_else(|| panic!("no {attribute} in {html}"))
        + open.len();
    let end = html[start..].find('"').expect("unterminated attribute");
    &html[start..start + end]
}

#[tokio::test]
async fn the_entry_page_is_public_uncached_and_carries_the_configured_admin() {
    let ctx = sandbox().await;

    // No session, and no redirect to the login form: this page is what
    // replaces the form.
    assert_eq!(
        output_http_status(
            ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
                .await
        )
        .await,
        200
    );
    // It carries a password, so it is never stored — the block-wide rule.
    assert_eq!(
        output_http_header(
            ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
                .await,
            "cache-control"
        )
        .await
        .as_deref(),
        Some("no-store")
    );

    let html = output_html(
        ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
            .await,
    )
    .await;
    // The credentials are the CONFIGURED ones — read at request time from the
    // keys the auth block reads — not a second copy of the seeded defaults.
    assert_eq!(attribute(&html, "data-email"), EMAIL);
    assert_eq!(attribute(&html, "data-password"), PASSWORD);
    assert!(!html.contains("admin123"), "{html}");
    assert_eq!(attribute(&html, "data-login"), "/b/auth/api/login");
    assert_eq!(attribute(&html, "data-workspace"), "/b/dev");
}

/// The rest of `/b/dev` is exactly as closed as it was: the public row is one
/// path, not a hole in the prefix.
#[tokio::test]
async fn nothing_else_under_the_prefix_became_public() {
    let ctx = sandbox().await;
    for (action, path, expected) in [
        // A page navigation is sent to the login page…
        ("retrieve", "/b/dev", 302),
        // …and an API call is refused outright.
        ("retrieve", "/b/dev/api/status", 401),
        ("retrieve", "/b/dev/api/tools.json", 401),
        ("retrieve", "/b/dev/static/dev.js", 401),
        // Under the entry path there is the page and nothing else.
        ("retrieve", "/b/dev/enter/anything", 404),
        ("create", "/b/dev/enter", 404),
    ] {
        let msg = anon_msg(action, path);
        let msg = if path == "/b/dev" {
            navigation(msg)
        } else {
            msg
        };
        assert_eq!(
            output_http_status(ctx.request(msg).await).await,
            expected,
            "{action} {path}"
        );
    }
}

/// What the page's script does, done by hand: the credentials on the page,
/// posted to the login route the page names, yield a session the workspace
/// accepts. No token is minted anywhere but in the auth block's own login.
#[tokio::test]
async fn the_credentials_on_the_page_open_the_workspace_through_the_login_route() {
    let ctx = sandbox().await;
    let html = output_html(
        ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
            .await,
    )
    .await;
    assert_eq!(attribute(&html, "data-login"), "/b/auth/api/login");

    // `sign_in` posts to `/b/auth/api/login` and asserts the 200.
    let session = ctx
        .sign_in(
            attribute(&html, "data-email"),
            attribute(&html, "data-password"),
        )
        .await;
    assert_eq!(
        output_http_status(
            ctx.request(navigation(
                session.cookie(anon_msg("retrieve", attribute(&html, "data-workspace")))
            ))
            .await
        )
        .await,
        200
    );
}

/// Once the admin's password is changed in the instance, the seeded one the
/// page still carries is refused by the login route with the 401 the script
/// turns into "one-click entry is off" plus a link to the login page.
#[tokio::test]
async fn a_changed_password_is_refused_by_the_login_route() {
    let mut ctx = dev_with_accounts(FakeControl::new()).await;
    ctx.set_config(BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL);
    ctx.set_config(BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD);
    // The account exists under a password that is no longer the seeded one.
    ctx.seed_account(EMAIL, "a-password-the-owner-chose", InitialRole::Admin)
        .await;

    let html = output_html(
        ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
            .await,
    )
    .await;
    let mut login = anon_msg("create", attribute(&html, "data-login"));
    login.set_meta(wafer_block::meta::META_REQ_CLIENT_IP, "203.0.113.51");
    let refused = ctx
        .request_json(
            login,
            &serde_json::json!({
                "email": attribute(&html, "data-email"),
                "password": attribute(&html, "data-password"),
            }),
        )
        .await;
    assert_eq!(output_http_status(refused).await, 401);
    // The fallback the script reveals is already in the document.
    assert!(
        html.contains(r#"id="dev-enter-login""#) && html.contains("/b/auth/login?redirect=/b/dev"),
        "{html}"
    );
}

/// An instance with no bootstrap password configured, as one whose build ships
/// none, renders the fallback alone: nothing to try, so no script and no
/// credential.
#[tokio::test]
async fn without_a_configured_password_the_page_only_offers_the_login_page() {
    let mut ctx = dev_with_accounts(FakeControl::new()).await;
    ctx.set_config(BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL);
    ctx.set_config(BOOTSTRAP_ADMIN_PASSWORD_KEY, "");

    let html = output_html(
        ctx.request(navigation(anon_msg("retrieve", dev::ENTER_PATH)))
            .await,
    )
    .await;
    assert!(!html.contains("data-password"), "{html}");
    assert!(!html.contains("data-email"), "{html}");
    assert!(html.contains("One-click entry is off"), "{html}");
    assert!(html.contains("/b/auth/login?redirect=/b/dev"), "{html}");
}

/// The entry page as `ctx` answers it, asked with `to` where there is one.
async fn entry(ctx: &TestContext, to: Option<&str>) -> String {
    let mut msg = navigation(anon_msg("retrieve", dev::ENTER_PATH));
    if let Some(to) = to {
        msg.set_meta("req.query.to", to);
    }
    output_html(ctx.request(msg).await).await
}

/// The links of the bar over a draft site lead through this page to four
/// places, and the workspace to a fifth. Anything else in `to` is not an address
/// to go to.
#[tokio::test]
async fn to_names_one_of_the_places_and_nothing_else() {
    const WORKSPACE: (&str, &str, &str) = (
        "Opening your workspace",
        "/b/dev",
        "/b/auth/login?redirect=/b/dev",
    );
    let messages = (
        "Opening the messages",
        "/b/dev/messages",
        "/b/auth/login?redirect=/b/dev/messages",
    );
    let online = (
        "Opening &quot;Put it online&quot;",
        "/b/dev/online",
        "/b/auth/login?redirect=/b/dev/online",
    );
    let download = (
        "Opening the download",
        "/b/dev#dev-download",
        // A `#` in an address ends what is sent to the server.
        "/b/auth/login?redirect=/b/dev%23dev-download",
    );

    let open = (
        "Opening &quot;Open a site here&quot;",
        "/b/dev/open",
        "/b/auth/login?redirect=/b/dev/open",
    );

    let change = (
        "Opening your site to change it",
        "/b/dev/change",
        "/b/auth/login?redirect=/b/dev/change",
    );

    let pages = sandbox_offering(Offer::Pages).await;
    for (to, (heading, place, sign_in)) in [
        (Some("messages"), messages),
        (Some("online"), online),
        (Some("download"), download),
        (Some("open"), open),
        (Some("change"), change),
        (None, WORKSPACE),
        (Some(""), WORKSPACE),
        (Some("//evil.example"), WORKSPACE),
        (Some("/b/admin"), WORKSPACE),
        (Some("Messages"), WORKSPACE),
    ] {
        let html = entry(&pages, to).await;
        assert!(html.contains(&format!(">{heading}</h2>")), "{to:?}: {html}");
        assert_eq!(attribute(&html, "data-workspace"), place, "{to:?}");
        // The page that asks for a password leads to the same place, with
        // and without a script.
        assert_eq!(
            html.matches(&format!("href=\"{sign_in}\"")).count(),
            2,
            "{to:?}: {html}"
        );
        assert!(!html.contains("evil.example"), "{to:?}: {html}");
        assert!(!html.contains("/b/admin"), "{to:?}: {html}");
    }

    // A sandbox that offers everything has none of them.
    let everything = sandbox().await;
    let plain = entry(&everything, None).await;
    for to in ["messages", "online", "download", "open", "change"] {
        assert_eq!(entry(&everything, Some(to)).await, plain, "{to}");
    }
}

/// Where one-click entry is off, the link to sign in is all there is. It too
/// leads to what was asked for.
#[tokio::test]
async fn without_a_password_the_login_page_still_leads_to_the_place_asked_for() {
    let mut ctx = sandbox_offering(Offer::Pages).await;
    ctx.set_config(BOOTSTRAP_ADMIN_PASSWORD_KEY, "");
    let html = entry(&ctx, Some("messages")).await;
    assert!(html.contains("no password is set up for it"), "{html}");
    assert!(
        html.contains("href=\"/b/auth/login?redirect=/b/dev/messages\""),
        "{html}"
    );
}

/// Whoever opens a page of a sandbox of pages after the session has ended is
/// signed in again on the way, and asked for no password. An API caller is
/// told so, and a sandbox that offers everything has the login page.
#[tokio::test]
async fn a_reload_without_a_session_comes_back_to_the_same_page() {
    let open = |path: &str| {
        let mut msg = anon_msg("retrieve", path);
        msg.set_meta("http.header.accept", "text/html");
        msg
    };
    let pages = sandbox_offering(Offer::Pages).await;
    let everything = sandbox().await;
    for (path, entry_page, login_page) in [
        (
            "/b/dev",
            "/b/dev/enter",
            "/b/auth/login?redirect=%2Fb%2Fdev",
        ),
        (
            "/b/dev/messages",
            "/b/dev/enter?to=messages",
            "/b/auth/login?redirect=%2Fb%2Fdev%2Fmessages",
        ),
        (
            "/b/dev/online",
            "/b/dev/enter?to=online",
            "/b/auth/login?redirect=%2Fb%2Fdev%2Fonline",
        ),
        (
            "/b/dev/open",
            "/b/dev/enter?to=open",
            "/b/auth/login?redirect=%2Fb%2Fdev%2Fopen",
        ),
        (
            "/b/dev/change",
            "/b/dev/enter?to=change",
            "/b/auth/login?redirect=%2Fb%2Fdev%2Fchange",
        ),
    ] {
        for (ctx, target) in [(&pages, entry_page), (&everything, login_page)] {
            let location = output_http_header(ctx.request(open(path)).await, "Location").await;
            assert_eq!(location.as_deref(), Some(target), "{path}");
        }
    }
    let refused = pages
        .request(anon_msg("retrieve", "/b/dev/api/files"))
        .await;
    assert_eq!(output_http_status(refused).await, 401);
}
