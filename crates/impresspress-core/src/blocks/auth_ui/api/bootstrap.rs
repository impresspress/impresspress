//! POST /b/auth/api/bootstrap — bootstrap admin token redemption.
//!
//! While a site has no administrator, auth's `Init` can install a
//! sha256(token) row into `wafer_run__auth__bootstrap_tokens` (24h expiry)
//! instead of creating an admin user directly — see
//! [`crate::blocks::auth::bootstrap`]. This handler is the redemption side:
//! holder posts the raw token + chosen email/password, we check the token
//! row, check that the site still has no administrator and that the address
//! is free, hash the password, take every live token, check for an
//! administrator once more, create the admin user through the same write the
//! env-var bootstrap uses, and mint a session cookie identical to the one
//! [`super::login`] would issue.
//!
//! The token names no account and grants nothing but this one redemption: a
//! redemption that creates nobody leaves every token redeemable for as long
//! as it was, and one that creates the administrator ends them all.
//!
//! Request body is `application/x-www-form-urlencoded` (the GET page
//! submits a plain HTML form — no JS).

use wafer_run::{context::Context, InputStream, Message, OutputStream};

use crate::{
    blocks::{
        auth::{
            bootstrap, hash_new_password,
            helpers::{issue_tokens_and_cookie, Rotation, SessionLifetime, TokenGrant},
            repo::{
                bootstrap_tokens::{self, LiveToken},
                users,
            },
            service::hash_token,
        },
        auth_ui::redirect::{configured_admin_default, default_post_login_redirect},
        crud::{self, TakenKey},
        errors::error_response,
    },
    http::{
        err_bad_request, err_conflict, err_forbidden, err_internal_no_cause, err_unauthorized,
        ResponseBuilder,
    },
    platform_state::user_roles,
    util::{hex_encode, parse_form_body},
};

pub async fn handle(ctx: &dyn Context, msg: &Message, input: InputStream) -> OutputStream {
    // Redemption signs the holder in, so a cross-site page may not drive it
    // (`crate::csrf`, layer 1b). Checked first, before the token is read or
    // spent; the synchronizer token below is a second, independent check.
    let issuance = match crate::csrf::SessionIssuance::verify(ctx, msg).await {
        Ok(issuance) => issuance,
        Err(refused) => return refused,
    };
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let form = parse_form_body(&raw);

    // This is a plain (no-JS) `<form>` POST that runs before any session
    // exists, so the cookie-authenticated layer
    // (`crate::csrf::enforce_origin_policy`) never applies to it, and the
    // origin check above is what keeps a cross-site page from driving it.
    // The token the GET page embedded via `crate::csrf::hidden_field` is a
    // second check on the browser's form post, not a secret: signed out,
    // every visitor gets the same token, and any client can read it from
    // `GET /b/auth/bootstrap`. A client without browser headers that holds a
    // bootstrap token may redeem it, so that is not a gap.
    let submitted_csrf = form
        .get(crate::csrf::FIELD_NAME)
        .map(String::as_str)
        .unwrap_or("");
    match crate::csrf::verify(ctx, msg, submitted_csrf) {
        Ok(true) => {}
        Ok(false) => return err_forbidden("invalid or missing csrf token"),
        Err(e) => return crud::db_error_internal(e, "bootstrap: csrf token check"),
    }

    let token = match form.get("token") {
        Some(t) if !t.is_empty() => t.clone(),
        _ => return err_bad_request("missing token"),
    };
    let email = match form.get("email") {
        Some(e) if !e.is_empty() => users::normalize_email(e),
        _ => return err_bad_request("missing email"),
    };
    let password = match form.get("password") {
        Some(p) if !p.is_empty() => p.clone(),
        _ => return err_bad_request("missing password"),
    };
    match super::password_policy::validate_new_password(ctx, &password).await {
        Ok(Ok(())) => {}
        Ok(Err((code, msg))) => return error_response(code, &msg),
        Err(response) => return response,
    }

    let token_hash = hash_token(&token);

    // 0. Resolve the session lifetime before the token is spent: a
    //    misconfigured one refuses the redemption and leaves the single-use
    //    token redeemable (see `SessionLifetime`).
    let lifetime = match SessionLifetime::resolve_or_error(ctx).await {
        Ok(lifetime) => lifetime,
        Err(r) => return r,
    };

    // 1. Refuse an unknown or expired token before anything else is looked
    //    up or computed: a caller without one gets this answer whatever
    //    accounts the site has, and cannot spend the crypto service's work.
    //    This read decides nothing on its own: step 4 is the atomic take.
    match bootstrap_tokens::is_valid(ctx, &token_hash).await {
        Ok(true) => {}
        Ok(false) => return err_unauthorized("invalid or expired bootstrap token"),
        Err(e) => return crud::db_error_internal(e, "bootstrap_tokens lookup"),
    }

    // 2. A token creates the first administrator, and always as a new
    //    account. Neither refusal touches the token: its holder may choose
    //    another address. This is where a site that has an administrator
    //    ordinarily says so, before the request costs a hash or a write; the
    //    answer that decides is step 5's.
    if let Err(refused) = no_administrator_yet(ctx).await {
        return refused;
    }
    let taken = TakenKey::new("user", "email address", &email);
    match users::find_by_email(ctx, &email).await {
        Ok(None) => {}
        Ok(Some(_)) => return taken.conflict(),
        Err(e) => return crud::db_error_internal(e, "bootstrap: address lookup"),
    }

    // 3. Hash the password while the token is still unspent: a crypto
    //    service that cannot be reached is a 503 the holder can retry with
    //    the same token.
    let password_hash = match hash_new_password(ctx, &password).await {
        Ok(hash) => hash,
        Err(response) => return response,
    };

    // 4. Take every live token in a single `DELETE ... RETURNING` round trip
    //    (`take_all_live`), *before* creating the admin account. Two requests
    //    at once, with the same raw token or with different ones, can both
    //    pass steps 1 and 2, but the read and the delete here are one SQL
    //    statement, so the database serializes the two attempts: a row goes
    //    to one caller only, and only a caller that finds its own token among
    //    its rows proceeds past this point.
    let tokens = match bootstrap_tokens::take_all_live(ctx).await {
        Ok(tokens) => tokens,
        Err(e) => return crud::db_error_internal(e, "bootstrap_tokens take"),
    };
    let own_hash = hex_encode(&token_hash);
    if !tokens.iter().any(|token| token.token_hash == own_hash) {
        put_back(ctx, &tokens).await;
        return err_unauthorized("invalid or expired bootstrap token");
    }

    // 5. Ask for an administrator again, now that this request holds its
    //    token: this answer decides. The hash takes its time, and meanwhile a
    //    start can have created the configured administrator, or another
    //    redemption its own. The token alone does not settle the second: a
    //    start between that redemption's take and its write still finds no
    //    administrator and installs the configured token again
    //    (`auth::bootstrap::run`), and that row is the one taken here.
    if let Err(refused) = no_administrator_yet(ctx).await {
        put_back(ctx, &tokens).await;
        return refused;
    }

    // 6. Create the admin user through the same write bootstrap-on-init
    //    uses, which keeps the legacy companion columns (`name`, `disabled`,
    //    `deleted_at`), the local_credentials row and the address proof
    //    (`proof::BOOTSTRAP`) consistent with the env-var path. When it
    //    creates nobody, the tokens go back as they were and the holder can
    //    redeem again; `AlreadyExists` is an account that took the address
    //    since step 2.
    if let Err(e) = bootstrap::create_admin(ctx, &email, &password_hash).await {
        put_back(ctx, &tokens).await;
        return crud::taken_key_or_db_error(e, taken, "create admin");
    }

    // 7. Look up the just-created user so we have its id for session minting.
    let user = match users::find_by_email(ctx, &email).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return err_internal_no_cause(
                "bootstrap created admin but find_by_email returned no row",
            )
        }
        Err(e) => return crud::db_error_internal(e, "users::find_by_email after bootstrap"),
    };

    // 8. Mint a session — same shared token-issuance tail as login/signup,
    //    for the roles the account holds and the `auth_version` of the row
    //    step 7 read (see `TokenGrant`).
    let grant = match TokenGrant::resolve(ctx, &user).await {
        Ok(grant) => grant,
        Err(e) => return crud::db_error_internal(e, "Failed to resolve user roles"),
    };
    let issued = match issue_tokens_and_cookie(
        ctx,
        msg,
        issuance,
        &lifetime,
        &user.id,
        &email,
        &grant,
        "password",
        Rotation::NewFamily,
    )
    .await
    {
        Ok(i) => i,
        Err(r) => return r,
    };

    // 9. Set the auth cookie + redirect to a real post-login destination. The
    //    form is a plain HTML POST (no JS), so a 302 with Set-Cookie is the
    //    right completion signal. Honor WAFER_RUN_SHARED__POST_LOGIN_REDIRECT
    //    (validated) like login/oauth, defaulting to the admin home — the old
    //    `/b/auth/dashboard` target is not a registered route (404).
    let admin_default = match configured_admin_default(ctx).await {
        Ok(admin_default) => admin_default,
        Err(e) => return crud::db_error_internal(e, "Could not read the post-login redirect"),
    };
    // Bootstrap redemption always creates the admin account (step 6 above),
    // so `is_admin` is always `true` here — routed through the same
    // single-sourced rule as login/OAuth (`redirect::default_post_login_redirect`)
    // for consistency, not because the outcome differs.
    let dest = default_post_login_redirect(true, &admin_default);
    ResponseBuilder::new()
        .status(302)
        .set_cookie(&issued.cookie)
        .set_header("Location", &dest)
        .empty()
}

/// `Ok` while the site has no administrator, or else what a redemption, which
/// only ever creates the first one, answers.
async fn no_administrator_yet(ctx: &dyn Context) -> Result<(), OutputStream> {
    match user_roles::admin_exists(ctx).await {
        Ok(false) => Ok(()),
        Ok(true) => Err(err_conflict("this site already has an administrator")),
        Err(e) => Err(crud::db_error_internal(
            e,
            "bootstrap: administrator lookup",
        )),
    }
}

/// Put back the `tokens` a redemption took when it created nobody. Should
/// that fail as well, the answer is still what the redemption failed with, and
/// the log says how to get a token again.
async fn put_back(ctx: &dyn Context, tokens: &[LiveToken]) {
    if let Err(e) = bootstrap_tokens::put_back(ctx, tokens).await {
        tracing::error!(
            error = %e,
            "auth: a bootstrap redemption that created nobody could not put the tokens back; \
             while the site has no administrator, the next start installs the configured one again"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use wafer_core::interfaces::auth::service::AuthService as _;

    use super::*;
    use crate::{
        blocks::auth::{
            config::{
                BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY, BOOTSTRAP_ADMIN_TOKEN_KEY,
            },
            repo::test_faults::{drop_trigger, fail_inserts_into},
            service::AuthServiceImpl,
        },
        config_vars::FRONTEND_URL_KEY,
        db_read::{self, Bound},
        platform_state::user_roles,
        test_support::{
            bootstrap_token, seed_user, AfterDbOpContext, FailingDbOpContext,
            RendezvousDbOpContext, TestContext,
        },
        util::RecordExt as _,
    };

    /// Register a real crypto block on the test context — bootstrap admin
    /// creation goes through `crypto::hash` for the password, and session
    /// minting goes through `crypto::sign`/`random_bytes`. Without this the
    /// handler trips on `block 'wafer-run/crypto' not registered`.
    async fn ctx_with_crypto() -> TestContext {
        TestContext::with_auth_and_crypto().await
    }

    /// The `Message` the real GET page (`pages::bootstrap::handle_get`)
    /// would build for this POST's matching request — anonymous, no session
    /// yet (that's the whole point of bootstrap redemption). Used both to
    /// call `handle()` (which reads `msg.user_id()` via `crate::csrf::verify`)
    /// and to compute the matching token via [`csrf_field`].
    fn bootstrap_msg() -> Message {
        crate::test_support::anon_msg("create", "/b/auth/api/bootstrap")
    }

    /// The `csrf_token=...` form fragment the GET page would have embedded
    /// via `crate::csrf::hidden_field` for `msg`, computed the same way the
    /// handler validates it.
    fn csrf_field(ctx: &TestContext, msg: &Message) -> String {
        let token = crate::csrf::token(ctx, msg).expect("the fixture has a token secret");
        format!("csrf_token={token}")
    }

    /// `hours` from now, as a token's expiry is stored.
    fn in_hours(hours: i64) -> String {
        (chrono::Utc::now() + chrono::Duration::hours(hours))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    /// Install a token named after `name` for 24 hours, as `Init` does, and
    /// answer the token and its hash.
    async fn install_token(ctx: &TestContext, name: &str) -> (String, Vec<u8>) {
        let raw = bootstrap_token(name);
        let hash = hash_token(&raw);
        bootstrap_tokens::insert_if_absent(ctx, &hash, &in_hours(24))
            .await
            .unwrap();
        (raw, hash)
    }

    /// A site with its database in a file, as a native server has it: reads
    /// run on connections of their own, beside the one that writes.
    async fn site_on_disk() -> TestContext {
        let mut ctx = TestContext::with_auth_on_disk().await;
        ctx.register_block(
            "wafer-run/crypto",
            Arc::new(wafer_core::service_blocks::crypto::CryptoBlock::new(
                Arc::new(crate::test_support::real_crypto_service()),
            )),
        );
        ctx.running_as(crate::blocks::auth_ui::AUTH_UI_BLOCK_ID)
    }

    /// Auth's `Init` on `site`, as a start with `settings` configured runs it.
    fn start(
        site: &TestContext,
        settings: &[(&str, &str)],
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut site = site.clone().running_as(crate::blocks::auth::AUTH_BLOCK_ID);
        for (key, value) in settings {
            site.set_config(key, value);
        }
        async move { AuthServiceImpl.init(&site).await.expect("the site starts") }
    }

    /// Redeem `raw` for an administrator at `email`, and answer the status
    /// and the body.
    async fn redeem(ctx: &dyn Context, csrf: &str, raw: &str, email: &str) -> (u16, String) {
        let form = format!("token={raw}&email={email}&password=test1234&{csrf}");
        let response = post(ctx, &bootstrap_msg(), form).await;
        let body = String::from_utf8(response.body).expect("UTF-8 body");
        (response.status, body)
    }

    /// The answer to the filled-in form, posted as `msg`.
    async fn post(
        ctx: &dyn Context,
        msg: &Message,
        form: String,
    ) -> wafer_block::http_codec::HttpResponseParts {
        let out = handle(ctx, msg, InputStream::from_bytes(form.into_bytes())).await;
        wafer_block::http_codec::collect_http_response(out).await
    }

    /// Redeem `raw` for `admin@example.com` from a browser that has the site
    /// open at `http://{host}`, and answer the status, the body and the
    /// cookie it sets, empty for none.
    async fn redeem_over_http(ctx: &TestContext, host: &str, raw: &str) -> (u16, String, String) {
        let mut msg = bootstrap_msg();
        msg.set_meta("http.header.host", host);
        msg.set_meta("http.header.origin", format!("http://{host}"));
        let csrf = csrf_field(ctx, &msg);
        let form = format!("token={raw}&email=admin@example.com&password=test1234&{csrf}");
        let response = post(ctx, &msg, form).await;
        let cookie = response
            .headers
            .into_iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value)
            .unwrap_or_default();
        let body = String::from_utf8(response.body).expect("UTF-8 body");
        (response.status, body, cookie)
    }

    /// Create an account through the sign-up route's handler.
    async fn sign_up(ctx: &TestContext, email: &str) {
        let (limiter, msg) = crate::blocks::auth_ui::api::test_mail_request();
        let body = serde_json::json!({ "email": email, "password": "test1234" }).to_string();
        let out = crate::blocks::auth_ui::api::signup::handle(
            &limiter,
            ctx,
            &msg,
            InputStream::from_bytes(body.into_bytes()),
        )
        .await;
        let signed_up = crate::test_support::output_json(out).await;
        assert_eq!(signed_up["user"]["email"], email, "{signed_up}");
    }

    /// The roles the account at `email` holds; `None` when there is no such
    /// account.
    async fn roles_of(ctx: &TestContext, email: &str) -> Option<Vec<String>> {
        let user = users::find_by_email(ctx, email).await.unwrap()?;
        let grants = user_roles::list_for_user(ctx, &user.id).await.unwrap();
        Some(grants.into_iter().map(|grant| grant.role).collect())
    }

    /// Every installed token, as its hash and its expiry.
    async fn token_rows(ctx: &TestContext) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = db_read::list_bounded(
            ctx,
            bootstrap_tokens::TABLE,
            Vec::new(),
            Bound::OnePer("token a test installed"),
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.str_field("token_hash").to_string(),
                row.str_field("expires_at").to_string(),
            )
        })
        .collect();
        rows.sort();
        rows
    }

    /// An address that has an account is refused by name. The account stays
    /// what it is, and the same token makes an administrator of another
    /// address.
    #[tokio::test]
    async fn a_taken_address_keeps_the_token() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        sign_up(&ctx, "a@x.test").await;
        let (raw, hash) = install_token(&ctx, "taken-address").await;

        let (status, body) = redeem(&ctx, &csrf, &raw, "a@x.test").await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("a@x.test"), "names the address: {body}");
        assert_eq!(roles_of(&ctx, "a@x.test").await.unwrap(), ["user"]);
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());

        let (status, body) = redeem(&ctx, &csrf, &raw, "b@x.test").await;
        assert_eq!(status, 302, "{body}");
        assert_eq!(roles_of(&ctx, "b@x.test").await.unwrap(), ["admin"]);
    }

    /// A browser drops the session cookie of a site it has open over http,
    /// unless the site's address says so. The holder is told what to set
    /// before the token is spent, and it works there once that is done.
    #[tokio::test]
    async fn over_http_a_token_waits_for_the_sites_address() {
        let ctx = site_on_disk().await;
        let (raw, hash) = install_token(&ctx, "over-http").await;

        let (status, body, cookie) = redeem_over_http(&ctx, "192.168.1.5:8090", &raw).await;
        assert_eq!(status, 400, "{body}");
        assert!(
            body.contains("Set WAFER_RUN_SHARED__FRONTEND_URL=http://192.168.1.5:8090"),
            "{body}"
        );
        assert_eq!(cookie, "");
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());

        ctx.seed_env_vars(&[(FRONTEND_URL_KEY, "http://192.168.1.5:8090")])
            .await;
        let (status, body, cookie) = redeem_over_http(&ctx, "192.168.1.5:8090", &raw).await;
        assert_eq!(status, 302, "{body}");
        assert!(cookie.starts_with("auth_token="), "{cookie}");
        assert!(!cookie.contains("Secure"), "{cookie}");
        assert_eq!(
            roles_of(&ctx, "admin@example.com").await.unwrap(),
            ["admin"]
        );
    }

    /// The same token also works on the server's own machine, which needs no
    /// address.
    #[tokio::test]
    async fn a_token_refused_over_http_works_on_the_own_machine() {
        let ctx = site_on_disk().await;
        let (raw, _) = install_token(&ctx, "own-machine").await;

        let (status, body, _) = redeem_over_http(&ctx, "192.168.1.5:8090", &raw).await;
        assert_eq!(status, 400, "{body}");

        let (status, body, cookie) = redeem_over_http(&ctx, "localhost:8090", &raw).await;
        assert_eq!(status, 302, "{body}");
        assert!(!cookie.contains("Secure"), "{cookie}");
        assert_eq!(
            roles_of(&ctx, "admin@example.com").await.unwrap(),
            ["admin"]
        );
    }

    /// A browser keeps no `Secure` cookie from `http://0.0.0.0` either, so on
    /// an https site the holder is told where to redeem the token, which is
    /// not spent.
    #[tokio::test]
    async fn at_an_https_site_a_token_waits_for_the_https_page() {
        let ctx = site_on_disk().await;
        ctx.seed_env_vars(&[(FRONTEND_URL_KEY, "https://app.example")])
            .await;
        let (raw, hash) = install_token(&ctx, "https-site").await;

        let (status, body, cookie) = redeem_over_http(&ctx, "0.0.0.0:8090", &raw).await;
        assert_eq!(status, 400, "{body}");
        assert!(
            body.contains("Open https://app.example to sign in."),
            "{body}"
        );
        assert_eq!(cookie, "");
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
        assert_eq!(roles_of(&ctx, "admin@example.com").await, None);
    }

    /// A token makes the first administrator, so one that is still installed
    /// when the site has an administrator makes none.
    #[tokio::test]
    async fn a_site_with_an_administrator_refuses_a_token() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        seed_user("root@x.test")
            .role(users::InitialRole::Admin)
            .insert(&ctx)
            .await;
        let (raw, _) = install_token(&ctx, "left-over").await;

        let (status, body) = redeem(&ctx, &csrf, &raw, "b@x.test").await;
        assert_eq!(status, 409, "{body}");
        assert!(
            body.contains("this site already has an administrator"),
            "{body}"
        );
        assert_eq!(roles_of(&ctx, "b@x.test").await, None);
    }

    /// A redemption takes every installed token before it creates the
    /// account. When the account cannot be created they are all back, each
    /// redeemable until the moment it was before.
    ///
    /// Names `users::TABLE` only to aim the failing trigger.
    #[tokio::test]
    async fn a_failed_create_puts_the_token_back() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (raw, hash) = install_token(&ctx, "redeemed").await;
        bootstrap_tokens::insert_if_absent(
            &ctx,
            &hash_token(&bootstrap_token("another")),
            &in_hours(3),
        )
        .await
        .unwrap();
        let before = token_rows(&ctx).await;
        let trigger = fail_inserts_into(&ctx, users::TABLE).await;

        let (status, body) = redeem(&ctx, &csrf, &raw, "admin@example.com").await;
        assert!(status >= 500, "{status} {body}");
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
        assert_eq!(token_rows(&ctx).await, before);

        drop_trigger(&ctx, &trigger).await;
        let (status, body) = redeem(&ctx, &csrf, &raw, "admin@example.com").await;
        assert_eq!(status, 302, "the same token redeems: {body}");
    }

    /// One redemption is the end of every installed token.
    #[tokio::test]
    async fn redeeming_one_token_ends_the_others() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (first, _) = install_token(&ctx, "first").await;
        let (second, _) = install_token(&ctx, "second").await;

        let (status, body) = redeem(&ctx, &csrf, &first, "a@x.test").await;
        assert_eq!(status, 302, "{body}");
        assert_eq!(token_rows(&ctx).await, [], "no token is left");

        let (status, body) = redeem(&ctx, &csrf, &second, "b@x.test").await;
        assert!(matches!(status, 401 | 409), "{status} {body}");
        assert_eq!(roles_of(&ctx, "b@x.test").await, None);
    }

    /// Two tokens redeemed at the same moment make one administrator. Both
    /// redemptions are held at their lookup of the address until the other one
    /// is there too, so each has seen a site without an administrator.
    ///
    /// Names `users::TABLE` only to aim the rendezvous.
    #[tokio::test]
    async fn two_different_tokens_at_once_make_one_administrator() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (first, _) = install_token(&ctx, "first").await;
        let (second, _) = install_token(&ctx, "second").await;
        let together = RendezvousDbOpContext::new(ctx.clone(), "database.list", users::TABLE, 2);

        let (a, b) = tokio::join!(
            redeem(&together, &csrf, &first, "a@x.test"),
            redeem(&together, &csrf, &second, "b@x.test"),
        );

        let made = [&a, &b].iter().filter(|(status, _)| *status == 302).count();
        assert_eq!(made, 1, "one redemption succeeds: {a:?} {b:?}");
        let admins = user_roles::list_by_role(&ctx, "admin").await.unwrap();
        assert_eq!(admins.len(), 1, "{admins:?}");
    }

    /// A start creates the configured administrator while a redemption hashes
    /// its password: that one stays the only administrator, and the token is
    /// back as it was.
    ///
    /// Names `users::TABLE` only to aim the start: the lookup of the address
    /// is the last thing the redemption reads before the hash.
    #[tokio::test]
    async fn an_administrator_created_during_the_hash_stays_the_only_one() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (raw, _) = install_token(&ctx, "during-the-hash").await;
        let before = token_rows(&ctx).await;
        let configured = [
            (BOOTSTRAP_ADMIN_EMAIL_KEY, "root@x.test"),
            (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery"),
        ];
        let racing = AfterDbOpContext::new(
            ctx.clone(),
            "database.list",
            users::TABLE,
            start(&ctx, &configured),
        );

        let (status, body) = redeem(&racing, &csrf, &raw, "b@x.test").await;

        assert_eq!(roles_of(&ctx, "root@x.test").await.unwrap(), ["admin"]);
        assert_eq!(status, 409, "{body}");
        assert!(
            body.contains("this site already has an administrator"),
            "{body}"
        );
        assert_eq!(roles_of(&ctx, "b@x.test").await, None);
        assert_eq!(token_rows(&ctx).await, before);
    }

    /// One token, redeemed twice at the same moment, with a start in between:
    /// after the first redemption took the token and before it created the
    /// administrator, the start still finds none and installs the configured
    /// token again. The second redemption takes that one, and there is still
    /// one administrator.
    ///
    /// Names the two tables only to aim the interleaving.
    #[tokio::test]
    async fn a_token_installed_again_during_a_redemption_makes_no_second_administrator() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let raw = bootstrap_token("configured");
        let configured = [(BOOTSTRAP_ADMIN_TOKEN_KEY, raw.as_str())];
        start(&ctx, &configured).await;
        let first = AfterDbOpContext::new(
            ctx.clone(),
            "database.take_where",
            bootstrap_tokens::TABLE,
            start(&ctx, &configured),
        );
        let during_the_second_ones_hash = {
            let (csrf, raw) = (csrf.clone(), raw.clone());
            async move {
                let (status, body) = redeem(&first, &csrf, &raw, "a@x.test").await;
                assert_eq!(status, 302, "{body}");
                assert!(first.fired(), "a start ran inside the first redemption");
            }
        };
        let second = AfterDbOpContext::new(
            ctx.clone(),
            "database.list",
            users::TABLE,
            during_the_second_ones_hash,
        );

        let (status, body) = redeem(&second, &csrf, &raw, "b@x.test").await;

        assert_eq!(roles_of(&ctx, "a@x.test").await.unwrap(), ["admin"]);
        assert_eq!(status, 409, "{body}");
        assert!(
            body.contains("this site already has an administrator"),
            "{body}"
        );
        assert_eq!(roles_of(&ctx, "b@x.test").await, None);
        assert_eq!(token_rows(&ctx).await.len(), 1, "the token is back");
    }

    /// A token whose time is up between the first look at it and the take is
    /// refused like an unknown one. The redemption took the other token all
    /// the same: that one is back, and makes the administrator.
    ///
    /// Names `users::TABLE` only to aim the moment: the lookup of the address
    /// is the last thing the redemption reads before it takes the tokens.
    #[tokio::test]
    async fn a_token_that_ends_during_its_redemption_leaves_the_other() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (ending, hash) = install_token(&ctx, "ending").await;
        let (other, _) = install_token(&ctx, "other").await;
        let ended = LiveToken {
            token_hash: hex_encode(&hash),
            expires_at: in_hours(-1),
        };
        let time_is_up = {
            let ctx = ctx.clone();
            async move { bootstrap_tokens::put_back(&ctx, &[ended]).await.unwrap() }
        };
        let meanwhile =
            AfterDbOpContext::new(ctx.clone(), "database.list", users::TABLE, time_is_up);

        let (status, body) = redeem(&meanwhile, &csrf, &ending, "a@x.test").await;
        assert!(meanwhile.fired());
        assert_eq!(status, 401, "{body}");
        assert_eq!(roles_of(&ctx, "a@x.test").await, None);

        let (status, body) = redeem(&ctx, &csrf, &other, "b@x.test").await;
        assert_eq!(status, 302, "{body}");
        assert_eq!(roles_of(&ctx, "b@x.test").await.unwrap(), ["admin"]);
    }

    /// When the second look for an administrator fails, nobody is created and
    /// the tokens are back as they were.
    #[tokio::test]
    async fn a_failed_second_look_puts_the_token_back() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let (raw, _) = install_token(&ctx, "second-look").await;
        let before = token_rows(&ctx).await;
        let failing =
            FailingDbOpContext::new(ctx.clone(), vec![("database.list", user_roles::TABLE)])
                .after_passing(1);

        let (status, body) = redeem(&failing, &csrf, &raw, "admin@example.com").await;

        assert!(status >= 500, "{status} {body}");
        assert_eq!(roles_of(&ctx, "admin@example.com").await, None);
        assert_eq!(token_rows(&ctx).await, before);
    }

    /// Without a token that is good now, the answer is the same whatever
    /// accounts the site has.
    #[tokio::test]
    async fn without_a_live_token_the_answer_is_always_the_same() {
        let ctx = site_on_disk().await;
        let csrf = csrf_field(&ctx, &bootstrap_msg());
        let expired = bootstrap_token("expired");
        bootstrap_tokens::insert_if_absent(&ctx, &hash_token(&expired), &in_hours(-1))
            .await
            .unwrap();
        let unknown = bootstrap_token("unknown");

        let mut answers = Vec::new();
        for site in ["no account", "the address taken", "an administrator"] {
            match site {
                "the address taken" => sign_up(&ctx, "a@x.test").await,
                "an administrator" => {
                    seed_user("root@x.test")
                        .role(users::InitialRole::Admin)
                        .insert(&ctx)
                        .await;
                }
                _ => {}
            }
            for token in [&expired, &unknown] {
                answers.push((site, redeem(&ctx, &csrf, token, "a@x.test").await));
            }
        }

        assert_eq!(answers[0].1 .0, 401);
        for (site, answer) in &answers {
            assert_eq!(answer, &answers[0].1, "{site}");
        }
    }

    #[tokio::test]
    async fn redeems_valid_token_creates_admin_and_consumes_row() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let (raw, hash) = install_token(&ctx, "test-token-xyz").await;

        // POST the form.
        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );
        let input = InputStream::from_bytes(form.into_bytes());
        let _ = handle(&ctx, &msg, input).await;

        // Admin user got created.
        let user = users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .expect("admin user created");
        let roles: Vec<String> = crate::platform_state::user_roles::list_for_user(&ctx, &user.id)
            .await
            .expect("read the admin's grants")
            .into_iter()
            .map(|g| g.role)
            .collect();
        assert_eq!(
            roles,
            ["admin"],
            "the redeemed admin is created holding `admin`"
        );

        // Bootstrap-token row consumed.
        assert!(!bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn missing_csrf_token_is_rejected() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let (raw, hash) = install_token(&ctx, "no-csrf-token").await;

        // No `csrf_token` field at all.
        let form = format!("token={raw}&email=admin@example.com&password=test1234");
        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        assert!(
            crate::test_support::output_is_error(out, "PermissionDenied").await,
            "a form POST with no csrf_token must be rejected"
        );
        // The token row must NOT have been consumed — rejection happens
        // before the bootstrap-token lookup.
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn wrong_csrf_token_is_rejected() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let (raw, hash) = install_token(&ctx, "wrong-csrf-token").await;

        let form =
            format!("token={raw}&email=admin@example.com&password=test1234&csrf_token=bogus");
        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        assert!(
            crate::test_support::output_is_error(out, "PermissionDenied").await,
            "a form POST with a wrong csrf_token must be rejected"
        );
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
    }

    /// The form token is computed with the deployment's token secret. While
    /// none is configured the token a form carries cannot be checked: the
    /// redemption is a 500 and spends nothing.
    #[tokio::test]
    async fn a_redemption_without_a_jwt_secret_is_a_500_and_spends_nothing() {
        use wafer_block_crypto::primitives;

        let mut ctx = ctx_with_crypto().await;
        ctx.unset_config(crate::blocks::auth::JWT_SECRET_KEY);
        let msg = bootstrap_msg();

        let (raw, hash) = install_token(&ctx, "unconfigured-token").await;

        let key = primitives::derive_block_key(b"", "impresspress/csrf");
        let csrf_token =
            crate::util::hex_encode(&primitives::hmac_sha256(key.as_bytes(), b"anonymous"));
        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&csrf_token={csrf_token}"
        );
        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;

        assert_eq!(crate::test_support::output_http_status(out).await, 500);
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
        assert!(
            users::find_by_email(&ctx, "admin@example.com")
                .await
                .unwrap()
                .is_none(),
            "no admin is created"
        );
    }

    /// Redemption signs the holder in, so a cross-site page may not drive it
    /// even with a valid synchronizer token in the form: the origin check is
    /// the first gate, and it spends nothing.
    #[tokio::test]
    async fn a_cross_site_redemption_is_refused_and_leaves_the_token_redeemable() {
        let ctx = ctx_with_crypto().await;
        let mut msg = bootstrap_msg();
        msg.set_meta("http.header.sec-fetch-site", "cross-site");
        msg.set_meta("http.header.origin", "https://evil.example");

        let (raw, hash) = install_token(&ctx, "cross-site-token").await;

        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );
        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        match out.collect_buffered().await {
            Err(wafer_run::TerminalNotResponse::Error(e)) => {
                assert_eq!(e.code, wafer_run::ErrorCode::PermissionDenied);
                assert_eq!(e.message, crate::csrf::ORIGIN_BLOCKED_REASON);
            }
            other => panic!("expected the origin refusal, got {other:?}"),
        }
        assert!(
            bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap(),
            "a refused redemption must not spend the single-use token"
        );
        assert!(
            users::find_by_email(&ctx, "admin@example.com")
                .await
                .unwrap()
                .is_none(),
            "and creates no admin"
        );
    }

    #[tokio::test]
    async fn second_redemption_of_same_token_fails_and_does_not_double_create() {
        // Reproduces the single-use race directly (not just the repo-level
        // primitive): the same raw token, redeemed a second time, must be
        // rejected rather than creating a second admin — proving
        // `take_all_live`'s atomic take is actually wired into the handler
        // in the "take before create" order.
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let (raw, _) = install_token(&ctx, "single-use-token").await;

        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );

        let first = handle(
            &ctx,
            &msg,
            InputStream::from_bytes(form.clone().into_bytes()),
        )
        .await;
        assert_eq!(
            crate::test_support::output_status(first).await,
            302,
            "first redemption of a fresh token must succeed"
        );

        // Same raw token again — the row is already gone.
        let second = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        assert!(
            crate::test_support::output_is_error(second, "Unauthenticated").await,
            "a second redemption of an already-consumed token must be rejected"
        );

        // Only one admin user exists — the second attempt never reached
        // `create_admin`.
        let count = crate::blocks::auth::repo::users::count(&ctx).await.unwrap();
        assert_eq!(
            count, 1,
            "the second redemption must not create a second user"
        );
    }

    #[tokio::test]
    async fn concurrent_redemption_of_same_token_creates_at_most_one_admin() {
        // Reproduces the actual race from the finding: two concurrent
        // requests presenting the SAME raw token but DIFFERENT emails. The
        // SQLite backend's write path is a genuine async round trip through
        // a dedicated worker thread (see `wafer-block-sqlite`'s
        // `ConnWorker`), so `tokio::join!`ing two `handle()` calls really
        // does interleave their DB round trips rather than running them
        // back-to-back. A non-atomic validate → create → delete sequence
        // can let both requests observe the token as valid before either
        // deletes it, minting two admin accounts from one single-use token.
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let (raw, _) = install_token(&ctx, "concurrent-token").await;

        let csrf = csrf_field(&ctx, &msg);
        let form_a = format!("token={raw}&email=admin-a@example.com&password=test1234&{csrf}");
        let form_b = format!("token={raw}&email=admin-b@example.com&password=test1234&{csrf}");

        let (out_a, out_b) = tokio::join!(
            handle(&ctx, &msg, InputStream::from_bytes(form_a.into_bytes())),
            handle(&ctx, &msg, InputStream::from_bytes(form_b.into_bytes())),
        );
        // One of the two concurrent redemptions is expected to come back as
        // an error terminal (the loser observes the token already
        // consumed), so this can't use `output_status`/`collect_or_panic` —
        // those panic on an error-shaped `OutputStream`. Collect each
        // outcome as either a status code (success) or an error code
        // (rejection) without asserting per-branch which one it is; the
        // real assertion is the aggregate "exactly one success" below.
        async fn outcome(out: OutputStream) -> Result<u16, String> {
            match out.collect_buffered().await {
                Ok(buf) => Ok(buf
                    .meta
                    .iter()
                    .find(|m| m.key == "resp.status")
                    .and_then(|m| m.value.parse::<u16>().ok())
                    .unwrap_or(200)),
                Err(wafer_run::streams::output::TerminalNotResponse::Error(e)) => {
                    Err(format!("{:?}", e.code))
                }
                Err(other) => panic!("unexpected terminal: {other:?}"),
            }
        }
        let outcome_a = outcome(out_a).await;
        let outcome_b = outcome(out_b).await;

        let successes = [&outcome_a, &outcome_b]
            .iter()
            .filter(|o| matches!(o, Ok(302)))
            .count();
        assert_eq!(
            successes, 1,
            "exactly one concurrent redemption of the same token may succeed \
             (got {outcome_a:?} and {outcome_b:?})"
        );

        let count = crate::blocks::auth::repo::users::count(&ctx).await.unwrap();
        assert_eq!(
            count, 1,
            "a single bootstrap token must create at most one admin account"
        );
    }

    #[tokio::test]
    async fn rejects_invalid_token() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();
        let form = format!(
            "token=wrong&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );
        let input = InputStream::from_bytes(form.into_bytes());
        let _ = handle(&ctx, &msg, input).await;
        // No admin user was created.
        assert!(users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn rejects_short_password() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();
        // Even with a valid token row, the handler must reject password <8 chars.
        let (raw, hash) = install_token(&ctx, "another-token").await;

        let form = format!(
            "token={raw}&email=admin@example.com&password=short&{}",
            csrf_field(&ctx, &msg)
        );
        let input = InputStream::from_bytes(form.into_bytes());
        let _ = handle(&ctx, &msg, input).await;

        // No admin user, token row still valid (not consumed on rejection).
        assert!(users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .is_none());
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn rejects_common_password() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();
        // "admin123" is 8 chars — the old `password.len() < 8` check let it
        // through. It must now be rejected via the shared blocklist
        // (`validate_new_password`) routed through in Task 5.
        let (raw, hash) = install_token(&ctx, "common-pw-token").await;

        let form = format!(
            "token={raw}&email=admin@example.com&password=admin123&{}",
            csrf_field(&ctx, &msg)
        );
        let input = InputStream::from_bytes(form.into_bytes());
        let _ = handle(&ctx, &msg, input).await;

        // No admin user, token row still valid (not consumed on rejection).
        assert!(users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .is_none());
        assert!(bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn redeems_valid_token_redirects_to_a_real_route() {
        use wafer_run::{MetaGet, META_RESP_STATUS};
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();
        let (raw, _) = install_token(&ctx, "redirect-token").await;

        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );
        let buf = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes()))
            .await
            .collect_buffered()
            .await
            .expect("redirect response");
        assert_eq!(MetaGet::get(&buf.meta, META_RESP_STATUS), Some("302"));
        // Defaults to the admin home (no POST_LOGIN_REDIRECT configured); the
        // old `/b/auth/dashboard` target was an unregistered route (404).
        assert_eq!(
            MetaGet::get(&buf.meta, "resp.header.Location"),
            Some("/b/admin/")
        );
    }

    /// A password hasher that cannot be reached is a 503 the holder may
    /// retry with the same token: the password is hashed before the
    /// single-use token is spent, so no admin exists yet, the token is still
    /// redeemable, and once the hasher answers the same token redeems.
    #[tokio::test]
    async fn an_unreachable_password_hasher_is_a_503_and_keeps_the_token() {
        use crate::test_support::{output_http_status, HasherFault};

        let (ctx, hasher) = TestContext::with_auth_and_faulty_hasher().await;
        let msg = bootstrap_msg();
        let (raw, hash) = install_token(&ctx, "outage-token").await;
        let form = format!(
            "token={raw}&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );
        hasher.fail_hash(Some(HasherFault::Unreachable));

        let out = handle(
            &ctx,
            &msg,
            InputStream::from_bytes(form.clone().into_bytes()),
        )
        .await;

        assert_eq!(output_http_status(out).await, 503);
        assert!(users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .is_none());
        assert!(
            bootstrap_tokens::is_valid(&ctx, &hash).await.unwrap(),
            "the token survives an outage"
        );

        hasher.fail_hash(None);
        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;
        assert_eq!(output_http_status(out).await, 302, "the same token redeems");
        assert!(users::find_by_email(&ctx, "admin@example.com")
            .await
            .unwrap()
            .is_some());
    }

    /// An unknown token is refused before the password is hashed: with the
    /// hasher down it is still the 401, not the hasher's 503.
    #[tokio::test]
    async fn an_invalid_token_is_refused_before_hashing() {
        use crate::test_support::{output_http_status, HasherFault};

        let (ctx, hasher) = TestContext::with_auth_and_faulty_hasher().await;
        let msg = bootstrap_msg();
        hasher.fail_hash(Some(HasherFault::Unreachable));
        let form = format!(
            "token=wrong&email=admin@example.com&password=test1234&{}",
            csrf_field(&ctx, &msg)
        );

        let out = handle(&ctx, &msg, InputStream::from_bytes(form.into_bytes())).await;

        assert_eq!(output_http_status(out).await, 401);
    }
}
