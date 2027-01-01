//! `GET /b/dev/enter` — one-click entry to the workspace.
//!
//! The sandbox is a browser-local instance: every visitor gets a private
//! runtime and database, and the admin account in it is a throwaway whose
//! credentials are public (the workspace page prints them). Making the visitor
//! type them into a form bought nothing and cost a great deal — an agent driving a cloud
//! browser could not get past the form at all — so the welcome page's "Open
//! workspace" link comes here instead (2026-10-02 amendment to design §4,
//! reversing its "no auto sign-in" decision).
//!
//! # How the session is obtained
//!
//! Through the front door. The page is rendered with the bootstrap admin's
//! email and password — read from the same two config keys the auth block
//! reads to create that account ([`BOOTSTRAP_ADMIN_EMAIL_KEY`],
//! [`BOOTSTRAP_ADMIN_PASSWORD_KEY`]), never from a second copy of their
//! values — and its script `POST`s them to the auth block's own login
//! endpoint, exactly as the login form does. Nothing here mints a token, and
//! every rule that endpoint applies (the credential check, the rate limit,
//! the session lifetime) applies to this sign-in too.
//!
//! The script, rather than a redirect carrying `Set-Cookie`, because the
//! sandbox's runtime answers from a service worker and a synthetic response's
//! `Set-Cookie` is not persisted: the login page keeps its session from the
//! login response's JSON for that reason, and this page does the same — with
//! the login page's own functions. `apiPost` and `keepSession`
//! (`auth_ui/assets/api_post.js`) are emitted ahead of the script, so there
//! is one request path and one cookie writer, and a sign-in that fails here
//! says why in the words the login form would use.
//!
//! # Where it leads
//!
//! To the workspace, to one of the places the bar over a site of pages has a
//! link to, or to the page that opens a zip or the one that takes a site which
//! is online ([`Place`]). `?to=` names the place and is no address, so nobody
//! can send a visitor anywhere else with it. Whoever opens one of these without
//! a session comes here first ([`page_for`]).
//!
//! # When it does not work
//!
//! The seeded password stops opening the account the moment somebody changes
//! it in this instance, and the email, ordinary config, can be cleared once
//! the account exists. (The password is not stored: the build publishes it at
//! every boot, `config_vars::is_first_admin_secret`.) Neither is an error: the page says one-click entry is off and offers the
//! normal login page, which still works with whatever the password now is.
//!
//! # Where it exists
//!
//! Only in a sandbox **workspace** — a `block-dev` build, which is always
//! one. Two things make that so: `WORKSPACE_ROUTES`, which only a workspace
//! hands the router, and the build itself — an exported site is built
//! without `block-dev`, so it has neither the route nor this page's code, and
//! its `DevBlock::handle` has no dispatch table to find it in. That boundary
//! is what makes a public page carrying a password acceptable: it is public only to the one
//! visitor whose browser the instance lives in, and the password it carries
//! is the one that instance's own workspace page prints.

use maud::{html, Markup, PreEscaped};
use wafer_core::clients::config;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use super::{
    change, messages, no_store, no_store_db_error_internal, online, open, page, Offer, ENTER_PATH,
    ROUTE_PREFIX,
};
use crate::{
    blocks::auth::{
        check_password,
        config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        repo::{local_credentials, users},
        PasswordCheck,
    },
    ui::{
        self,
        components::{auth_panel, Action, ActionTarget},
        templates::auth_split,
    },
};

/// The auth block's login endpoint — the one the login form posts to.
const LOGIN_API: &str = "/b/auth/api/login";

/// What the script asks first: an endpoint only a signed-in admin is
/// answered by. A 200 means there is already a session to use.
const SESSION_PROBE: &str = "/b/dev/api/status";

/// The page's script: `assets/enter.js`, inlined.
const ENTER_JS: &str = include_str!("assets/enter.js");

/// Where the page leads once the visitor is signed in.
#[derive(Clone, Copy)]
enum Place {
    Workspace,
    Messages,
    Online,
    Download,
    Open,
    Change,
}

impl Place {
    /// The place `to` names in a sandbox that offers `offer`: the workspace,
    /// unless it is one of the others and the sandbox has that.
    fn named(to: &str, offer: Offer) -> Self {
        match to {
            "messages" if offer.frames_site() => Self::Messages,
            "online" if offer.frames_site() => Self::Online,
            "download" if offer.frames_site() => Self::Download,
            "open" if offer.frames_site() => Self::Open,
            "change" if offer.frames_site() => Self::Change,
            _ => Self::Workspace,
        }
    }

    /// What the page says it is doing.
    const fn heading(self) -> &'static str {
        match self {
            Self::Workspace => "Opening your workspace",
            Self::Messages => "Opening the messages",
            Self::Online => "Opening \"Put it online\"",
            Self::Download => "Opening the download",
            Self::Open => "Opening \"Open a site here\"",
            Self::Change => "Opening your site to change it",
        }
    }

    /// The address of the place.
    fn address(self) -> String {
        match self {
            Self::Workspace => ROUTE_PREFIX.to_string(),
            Self::Messages => messages::PATH.to_string(),
            Self::Online => online::PATH.to_string(),
            Self::Open => open::PATH.to_string(),
            Self::Change => change::PATH.to_string(),
            Self::Download => format!("{ROUTE_PREFIX}#{}", page::DOWNLOAD_PANE_ID),
        }
    }

    /// The normal login page, leading to the place afterwards. The `#` of an
    /// address would end this one's query.
    fn login_page(self) -> String {
        let address = self.address().replace('#', "%23");
        format!("/b/auth/login?redirect={address}")
    }
}

/// What the page says beside where it leads. Who builds a site of pages was
/// never told of an account.
struct Says {
    signing_in: &'static str,
    /// When the configured password opens nothing any more.
    refused: &'static str,
    /// When none is configured.
    no_password: &'static str,
}

impl Says {
    const fn in_a_sandbox_that_offers(offer: Offer) -> Self {
        match offer {
            Offer::Everything => Self {
                signing_in: "Signing in as this sandbox's admin…",
                refused: "One-click entry is off for this sandbox: the admin password was changed \
                          here. Sign in with the current password instead.",
                no_password: "One-click entry is off for this sandbox: it has no bootstrap admin \
                              password configured. Sign in with your own account instead.",
            },
            Offer::Pages => Self {
                signing_in: "This takes a moment. There is nothing to type.",
                refused: "This does not open by itself any more, because its password was changed \
                          in this browser. Sign in with the new password.",
                no_password: "This does not open by itself, because no password is set up for it. \
                              Sign in with your own account.",
            },
        }
    }
}

/// The entry page for whoever opens `path` without a session, in a sandbox that
/// offers `offer`.
///
/// A session ends after a while, and the page that is open is opened again. In
/// a sandbox of pages nobody was told a password, so the login page is no way
/// back: this one signs in again. Where everything is offered the workspace
/// says which password it is, and the login page is what it was.
pub fn page_for(path: &str, offer: Offer) -> Option<String> {
    if !offer.frames_site() {
        return None;
    }
    match path {
        ROUTE_PREFIX => Some(ENTER_PATH.to_string()),
        messages::PATH => Some(format!("{ENTER_PATH}?to=messages")),
        online::PATH => Some(format!("{ENTER_PATH}?to=online")),
        open::PATH => Some(format!("{ENTER_PATH}?to=open")),
        change::PATH => Some(format!("{ENTER_PATH}?to=change")),
        _ => None,
    }
}

/// The bootstrap admin's email and password, when this instance has both
/// configured.
///
/// The one place the sandbox's pages learn the credentials: this page signs
/// in with them, and the workspace guide prints them ([`working_credentials`]).
/// Read through the config client, as `AuthConfig::from_ctx` reads them: the
/// same keys, from the same store, at request time.
pub(super) async fn bootstrap_credentials(
    ctx: &dyn Context,
) -> Result<Option<(String, String)>, WaferError> {
    let email = config::get_default(ctx, BOOTSTRAP_ADMIN_EMAIL_KEY, "").await?;
    let password = config::get_default(ctx, BOOTSTRAP_ADMIN_PASSWORD_KEY, "").await?;
    Ok((!email.is_empty() && !password.is_empty()).then_some((email, password)))
}

/// The last password that was compared with a stored hash, and whether it
/// matched. The browser build takes about 180 ms for one comparison
/// (`impresspress-browser`'s `crypto`), too much for each load of the
/// workspace. A changed password has another hash, so its answer is not this
/// one.
#[derive(Default)]
pub(super) struct LoginCheck(std::sync::Mutex<Option<(String, String, bool)>>);

impl LoginCheck {
    async fn matches(
        &self,
        password: &str,
        hash: &str,
        compare: impl std::future::Future<Output = Result<PasswordCheck, WaferError>>,
    ) -> Result<bool, WaferError> {
        if let Some((known_password, known_hash, matched)) = &*self.0.lock().expect("login check") {
            if known_password == password && known_hash == hash {
                return Ok(*matched);
            }
        }
        let matched = matches!(compare.await?, PasswordCheck::Matches);
        *self.0.lock().expect("login check") = Some((password.into(), hash.into(), matched));
        Ok(matched)
    }
}

/// The [`bootstrap_credentials`], if they open an active account. The entry
/// page does not ask: it tries them, and the login answers.
pub(super) async fn working_credentials(
    ctx: &dyn Context,
    login_check: &LoginCheck,
) -> Result<Option<(String, String)>, WaferError> {
    let Some((email, password)) = bootstrap_credentials(ctx).await? else {
        return Ok(None);
    };
    let account = users::find_by_email(ctx, &users::normalize_email(&email)).await?;
    let Some(account) = account.filter(|account| account.is_active()) else {
        return Ok(None);
    };
    let Some(stored) = local_credentials::find_by_user_id(ctx, &account.id).await? else {
        return Ok(None);
    };
    let hash = &stored.password_hash;
    let compare = check_password(ctx, &account.id, &password, hash);
    let matches = login_check.matches(&password, hash, compare).await?;
    Ok(matches.then_some((email, password)))
}

/// Serve the entry page of a sandbox that offers `offer`.
pub async fn handle(ctx: &dyn Context, offer: Offer, msg: &Message) -> OutputStream {
    let place = Place::named(msg.query("to"), offer);
    let site = match ui::SiteConfig::load(ctx, msg).await {
        Ok(site) => site,
        Err(e) => return no_store_db_error_internal(e, "entry page: site config read failed"),
    };
    let credentials = match bootstrap_credentials(ctx).await {
        Ok(credentials) => credentials,
        Err(e) => {
            return no_store_db_error_internal(e, "entry page: admin credentials read failed")
        }
    };
    let markup = ui::layout::page(
        "Open workspace",
        &site,
        auth_split(
            auth_panel(&site, None),
            body(
                credentials
                    .as_ref()
                    .map(|(email, password)| (email.as_str(), password.as_str())),
                place,
                Says::in_a_sandbox_that_offers(offer),
            ),
        ),
    );
    no_store().body(
        markup.into_string().into_bytes(),
        "text/html; charset=utf-8",
    )
}

/// The page body.
///
/// `credentials` is the bootstrap admin's email and password when the
/// instance still has both configured. `None` renders the fallback alone, with
/// no script: there is nothing to try.
///
/// The ids are the contract with `assets/enter.js` and the end-to-end test.
fn body(credentials: Option<(&str, &str)>, place: Place, says: Says) -> Markup {
    let login_page = place.login_page();
    html! {
        div .auth-form {
            h2 .auth-form__title { (place.heading()) }
            @if let Some((email, password)) = credentials {
                div #dev-enter
                    data-login=(LOGIN_API)
                    data-session-probe=(SESSION_PROBE)
                    data-email=(email)
                    data-password=(password)
                    data-workspace=(place.address())
                    data-refused=(says.refused) {
                    p #dev-enter-status .auth-form__subtitle { (says.signing_in) }
                    p #dev-enter-fallback hidden {
                        (Action::primary("Sign in", ActionTarget::Link(&login_page)).id("dev-enter-login").render())
                    }
                }
                noscript {
                    p { "This page needs JavaScript. " a href=(login_page) { "Sign in" } " instead." }
                }
                // The auth forms' own helpers first — `apiPost` and
                // `keepSession` — which the entry script signs in through.
                script { (PreEscaped(crate::blocks::auth_ui::pages::api_post_script())) }
                script { (PreEscaped(ENTER_JS)) }
            } @else {
                div #dev-enter {
                    p #dev-enter-status .auth-form__subtitle { (says.no_password) }
                    p #dev-enter-fallback {
                        (Action::primary("Sign in", ActionTarget::Link(&login_page)).id("dev-enter-login").render())
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every id and attribute the script reads is in the markup it is inlined
    /// into.
    #[test]
    fn the_script_and_the_markup_agree() {
        let html = body(
            Some(("someone@example.com", "a-password")),
            Place::Workspace,
            Says::in_a_sandbox_that_offers(Offer::Everything),
        )
        .into_string();
        for id in ["dev-enter", "dev-enter-status", "dev-enter-fallback"] {
            assert!(ENTER_JS.contains(&format!("'{id}'")), "{id} unused");
            assert!(html.contains(&format!("id=\"{id}\"")), "{id} missing");
        }
        for attribute in [
            "data-login",
            "data-session-probe",
            "data-email",
            "data-password",
            "data-workspace",
            "data-refused",
        ] {
            assert!(ENTER_JS.contains(&format!("'{attribute}'")), "{attribute}");
            assert!(html.contains(&format!("{attribute}=\"")), "{attribute}");
        }
        assert!(html.contains(r#"data-login="/b/auth/api/login""#), "{html}");
        assert!(html.contains(r#"data-workspace="/b/dev""#), "{html}");
        assert!(
            html.contains(r#"data-email="someone@example.com""#),
            "{html}"
        );
        // The fallback link is there from the start, hidden until needed.
        assert!(html.contains(r#"id="dev-enter-fallback" hidden"#), "{html}");
        assert!(
            html.contains(r#"href="/b/auth/login?redirect=/b/dev""#),
            "{html}"
        );
    }

    /// The script signs in through the login endpoint it was handed and sets
    /// the session cookie the way the login page does. Pinned as source
    /// because only a browser can run it (`dev-enter.spec.ts` does).
    #[test]
    fn the_script_uses_the_login_endpoint_and_the_login_pages_cookie() {
        assert!(ENTER_JS.contains("apiPost(root.getAttribute('data-login')"));
        // The helpers it calls are on the page, ahead of it.
        let html = body(
            Some(("a@b.c", "pw")),
            Place::Workspace,
            Says::in_a_sandbox_that_offers(Offer::Everything),
        )
        .into_string();
        let helpers = html
            .find("async function apiPost(path,body){")
            .expect("the page emits the shared auth helpers");
        assert!(html.find("function keepSession(d){").is_some(), "{html}");
        let own = html
            .find("function giveUp(message)")
            .expect("the entry script");
        assert!(
            helpers < own,
            "the helpers must be defined before the script runs"
        );
        // An existing session is used, not replaced: the probe comes first,
        // and it is a route this block serves at `Admin`.
        assert!(ENTER_JS.contains("fetch(root.getAttribute('data-session-probe')"));
        assert!(ENTER_JS.contains("if (!hasKeptSession()) {"));
        assert!(super::super::ROUTES
            .iter()
            .any(|row| row.template == SESSION_PROBE && row.auth == wafer_run::AuthLevel::Admin));
        // …through the forms' one cookie writer, never one of its own.
        assert!(ENTER_JS.contains("keepSession(answer);"));
        assert!(!ENTER_JS.contains("document.cookie"));
        assert!(ENTER_JS.contains("location.replace(root.getAttribute('data-workspace'))"));
        assert!(ENTER_JS.contains("return signedIn ? openWorkspace() : signIn();"));
        // Inlined in a `<script>` element, so it must not be able to end it.
        assert!(!ENTER_JS.contains("</script"));
    }

    /// A credential is an attribute value, so whatever it contains is escaped
    /// rather than allowed to close the attribute.
    #[test]
    fn a_credential_cannot_break_out_of_its_attribute() {
        let html = body(
            Some(("a@b.c", r#"p"><script>alert(1)</script>"#)),
            Place::Workspace,
            Says::in_a_sandbox_that_offers(Offer::Everything),
        )
        .into_string();
        assert!(!html.contains("<script>alert(1)"), "{html}");
        assert!(html.contains("&quot;&gt;&lt;script&gt;"), "{html}");
    }

    /// With no credentials configured there is nothing to try: no script, no
    /// credential attributes, and the fallback visible from the start.
    #[test]
    fn without_credentials_the_page_is_the_fallback_alone() {
        let html = body(
            None,
            Place::Workspace,
            Says::in_a_sandbox_that_offers(Offer::Everything),
        )
        .into_string();
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("data-password"), "{html}");
        assert!(html.contains(r#"<p id="dev-enter-fallback">"#), "{html}");
        assert!(html.contains("One-click entry is off"), "{html}");
        assert!(
            html.contains(r#"href="/b/auth/login?redirect=/b/dev""#),
            "{html}"
        );
    }

    /// A comparison is made once for a password and a hash, and again for
    /// another of either.
    #[tokio::test]
    async fn the_same_login_is_compared_once() {
        let check = LoginCheck::default();
        let compared = std::sync::atomic::AtomicUsize::new(0);
        for (password, hash, answer, times) in [
            ("shipped", "first", true, 1),
            ("shipped", "first", true, 1),
            ("shipped", "second", false, 2),
            ("shipped", "second", false, 2),
            ("other", "second", true, 3),
        ] {
            let compare = async {
                compared.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(if answer {
                    PasswordCheck::Matches
                } else {
                    PasswordCheck::DoesNotMatch
                })
            };
            let matched = check.matches(password, hash, compare).await.unwrap();
            assert_eq!(matched, answer);
            assert_eq!(compared.load(std::sync::atomic::Ordering::SeqCst), times);
        }
    }
}
