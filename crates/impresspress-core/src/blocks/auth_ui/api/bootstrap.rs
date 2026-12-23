//! POST /b/auth/api/bootstrap — bootstrap admin token redemption.
//!
//! The first-boot bootstrap flow can install a sha256(token) row into
//! `wafer_run__auth__bootstrap_tokens` (24h expiry) instead of creating an
//! admin user directly — see [`crate::blocks::auth::bootstrap`]. This
//! handler is the redemption side: holder posts the raw token + chosen
//! email/password, we check the token row, hash the password, consume the
//! token row, create the admin user through the same write the env-var
//! bootstrap uses, and mint a session cookie identical to the one
//! [`super::login`] would issue.
//!
//! Request body is `application/x-www-form-urlencoded` (the GET page
//! submits a plain HTML form — no JS).

use wafer_run::{context::Context, InputStream, Message, OutputStream};

use crate::{
    blocks::{
        auth::{
            bootstrap, hash_new_password,
            helpers::{issue_tokens_and_cookie, Rotation, SessionLifetime, TokenGrant},
            repo::{bootstrap_tokens, users},
            service::hash_token,
        },
        auth_ui::redirect::{configured_admin_default, default_post_login_redirect},
        crud,
        errors::error_response,
    },
    http::{
        err_bad_request, err_forbidden, err_internal_no_cause, err_unauthorized, ResponseBuilder,
    },
    util::parse_form_body,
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

    // 1. Refuse an unknown or expired token before the password is hashed,
    //    so a caller without one cannot spend the crypto service's work.
    //    This read decides nothing on its own: step 3 is the atomic consume.
    match bootstrap_tokens::is_valid(ctx, &token_hash).await {
        Ok(true) => {}
        Ok(false) => return err_unauthorized("invalid or expired bootstrap token"),
        Err(e) => return crud::db_error_internal(e, "bootstrap_tokens lookup"),
    }

    // 2. Hash the password while the token is still unspent: a crypto
    //    service that cannot be reached is a 503 the holder can retry with
    //    the same token.
    let password_hash = match hash_new_password(ctx, &password).await {
        Ok(hash) => hash,
        Err(response) => return response,
    };

    // 3. Atomically validate AND consume the token in a single
    //    `DELETE ... RETURNING` round trip (`take_valid_by_hash`), *before*
    //    creating the admin account. Two concurrent requests presenting the
    //    same raw token can both pass step 1, but the read and the delete
    //    here are one SQL statement, so the database serializes the two
    //    attempts — only one caller can ever observe `true` here, so only
    //    one can proceed past this point.
    match bootstrap_tokens::take_valid_by_hash(ctx, &token_hash).await {
        Ok(true) => {}
        Ok(false) => return err_unauthorized("invalid or expired bootstrap token"),
        Err(e) => return crud::db_error_internal(e, "bootstrap_tokens lookup"),
    }

    // 4. Create the admin user through the same write bootstrap-on-init
    //    uses, which keeps the legacy companion columns (`name`, `disabled`,
    //    `deleted_at`), the local_credentials row and the address proof
    //    (`proof::BOOTSTRAP`) consistent with the env-var path. The token is
    //    already consumed (step 3), so a failure here just means the caller
    //    needs a fresh token from an operator — it can't reopen the
    //    single-use race.
    if let Err(e) = bootstrap::create_admin(ctx, &email, &password_hash).await {
        return crud::db_error_internal(e, "create admin");
    }

    // 5. Look up the just-created user so we have its id for session minting.
    let user = match users::find_by_email(ctx, &email).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return err_internal_no_cause(
                "bootstrap created admin but find_by_email returned no row",
            )
        }
        Err(e) => return crud::db_error_internal(e, "users::find_by_email after bootstrap"),
    };

    // 6. Mint a session — same shared token-issuance tail as login/signup,
    //    for the roles the account holds and the `auth_version` of the row
    //    step 5 read (see `TokenGrant`).
    let grant = match TokenGrant::resolve(ctx, &user).await {
        Ok(grant) => grant,
        Err(e) => return crud::db_error_internal(e, "Failed to resolve user roles"),
    };
    let issued = match issue_tokens_and_cookie(
        ctx,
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

    // 7. Set the auth cookie + redirect to a real post-login destination. The
    //    form is a plain HTML POST (no JS), so a 302 with Set-Cookie is the
    //    right completion signal. Honor WAFER_RUN_SHARED__POST_LOGIN_REDIRECT
    //    (validated) like login/oauth, defaulting to the admin home — the old
    //    `/b/auth/dashboard` target is not a registered route (404).
    let admin_default = match configured_admin_default(ctx).await {
        Ok(admin_default) => admin_default,
        Err(e) => return crud::db_error_internal(e, "Could not read the post-login redirect"),
    };
    // Bootstrap redemption always creates the admin account (step 4 above),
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

#[cfg(test)]
mod tests {

    use super::*;
    use crate::test_support::TestContext;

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

    #[tokio::test]
    async fn redeems_valid_token_creates_admin_and_consumes_row() {
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        // Seed a bootstrap token row (sha256 of "test-token-xyz").
        let raw = "test-token-xyz";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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

        let raw = "no-csrf-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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

        let raw = "wrong-csrf-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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

        let raw = "unconfigured-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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

        let raw = "cross-site-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        // `take_valid_by_hash`'s atomic consume is actually wired into the
        // handler in the "consume before create" order.
        let ctx = ctx_with_crypto().await;
        let msg = bootstrap_msg();

        let raw = "single-use-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        // `bootstrap_with_email_password`.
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

        let raw = "concurrent-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        let raw = "another-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        let raw = "common-pw-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        let raw = "redirect-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();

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
        let raw = "outage-token";
        let hash = hash_token(raw);
        let expires = (chrono::Utc::now() + chrono::Duration::hours(24))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        bootstrap_tokens::insert_if_absent(&ctx, &hash, &expires)
            .await
            .unwrap();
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
