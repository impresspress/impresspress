//! `AuthServiceImpl::require_user` — the credential production actually
//! issues.
//!
//! Every authenticated request reaching impresspress carries an `auth_token`
//! cookie that `blocks::router` turns into `Authorization: Bearer <access
//! JWT>`. So a Bearer that verifies as an access JWT resolves to its `sub`,
//! any other Bearer is looked up as a personal access token, and a request
//! with no Bearer is unauthenticated. The `wafer_session` cookie this service
//! used to accept was issued by nothing in the repository.

use std::{sync::Arc, time::Duration};

use impresspress_core::{
    blocks::auth::{
        migrations,
        repo::{pats, sessions, users},
        service::{hash_token, AuthServiceImpl},
        AUTH_BLOCK_ID, JWT_SECRET_KEY,
    },
    test_support::{access_token_signed_with, seed_user, TestContext},
};
use sha2::{Digest, Sha256};
use wafer_core::interfaces::auth::service::{AuthError, AuthService};
use wafer_run::{context::Context, ErrorCode, Message};

use crate::common::{
    auth_fixture, sign_access_token_expired, MintAccessToken, TEST_ISSUER, TEST_MASTER_SECRET,
};

fn msg_with_bearer(token: &str) -> Message {
    let mut m = Message::new("auth.require_user");
    m.set_meta("http.header.authorization", format!("Bearer {token}"));
    m
}

/// A seeded account's id — every case here identifies its user by id, never
/// by profile.
async fn seed_user_id(ctx: &dyn Context, email: &str) -> String {
    seed_user(email).display_name("R").insert(ctx).await.id
}

async fn fixture() -> (Arc<TestContext>, Arc<dyn Context>) {
    let raw = Arc::new(auth_fixture(AUTH_BLOCK_ID).await);
    let ctx: Arc<dyn Context> = raw.clone();
    migrations::apply(ctx.as_ref()).await.expect("migrations");
    (raw, ctx)
}

#[tokio::test]
async fn require_user_accepts_an_access_jwt_and_a_pat_and_rejects_missing_creds() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "r@example.com").await;

    let access = raw
        .mint_access_token(&uid, &[], Duration::from_secs(3600))
        .await;

    // PAT — no expiry.
    let pat_raw = "wafer_pat_abc";
    let pat_hash = hash_token(pat_raw);
    pats::insert(
        ctx.as_ref(),
        pats::NewPat {
            token_hash: pat_hash.clone(),
            user_id: uid.clone(),
            name: "ci".into(),
            scopes: vec!["publish".into()],
            expires_at: None,
        },
    )
    .await
    .expect("seed pat");

    let svc = AuthServiceImpl;

    // Access JWT → user.
    let got = svc
        .require_user(&*ctx, &msg_with_bearer(&access))
        .await
        .expect("access jwt auth");
    assert_eq!(got.0, uid);

    // Bearer that is not a JWT → PAT lookup → user.
    let got = svc
        .require_user(&*ctx, &msg_with_bearer(pat_raw))
        .await
        .expect("bearer pat auth");
    assert_eq!(got.0, uid);

    // No creds → Unauthorized.
    let err = svc
        .require_user(&*ctx, &Message::new("x"))
        .await
        .expect_err("missing creds should fail");
    assert!(
        matches!(err, AuthError::Unauthorized),
        "expected Unauthorized, got {err:?}"
    );

    // Unknown bearer → not a JWT, no PAT row → Unauthorized.
    let err = svc
        .require_user(&*ctx, &msg_with_bearer("not-a-token"))
        .await
        .expect_err("unknown bearer");
    assert!(matches!(err, AuthError::Unauthorized));

    // Sanity: hash_token is sha256(raw).
    let expected = Sha256::digest(pat_raw.as_bytes()).to_vec();
    assert_eq!(pat_hash, expected);
}

/// The credential a browser actually sends is the `auth_token` cookie.
/// `blocks::router` resolves it into a Bearer *value it hands
/// `pipeline::handle_request`* and does not restamp the header on the
/// `Message`, so a service method reached on a cookie-authenticated request
/// sees no `Authorization` header at all. Without the cookie fallback this
/// service would answer `Unauthorized` to the one credential every signed-in
/// browser request carries — the trap the spec's "why route rather than stub"
/// paragraph warns about, just moved one layer down.
#[tokio::test]
async fn require_user_accepts_the_auth_token_cookie() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "cookie-jwt@example.com").await;
    let access = raw
        .mint_access_token(&uid, &[], Duration::from_secs(3600))
        .await;

    let mut msg = Message::new("auth.require_user");
    msg.set_meta("http.header.cookie", format!("auth_token={access}"));

    let svc = AuthServiceImpl;
    let got = svc
        .require_user(&*ctx, &msg)
        .await
        .expect("the auth_token cookie is the credential a browser sends");
    assert_eq!(got.0, uid);
}

/// The cookie is a *source* for the token, not a bypass: it goes through the
/// same verification, so a refresh token in the cookie authenticates nobody.
#[tokio::test]
async fn the_auth_token_cookie_is_still_verified() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "cookie-refresh@example.com").await;
    let refresh = raw
        .mint_access_token(
            &uid,
            &[("type", serde_json::json!("refresh"))],
            Duration::from_secs(3600),
        )
        .await;

    let mut msg = Message::new("auth.require_user");
    msg.set_meta("http.header.cookie", format!("auth_token={refresh}"));

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg)
        .await
        .expect_err("a refresh token in the cookie must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// A `wafer_session` cookie is not a credential. Nothing in the repository
/// ever issued one; this pins that presenting one authenticates nobody, so a
/// future re-introduction has to be deliberate.
#[tokio::test]
async fn require_user_ignores_a_wafer_session_cookie() {
    let (_raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "cookie@example.com").await;
    let svc = AuthServiceImpl;

    let mut msg = Message::new("auth.require_user");
    msg.set_meta("http.header.cookie", format!("wafer_session={uid}"));

    let err = svc
        .require_user(&*ctx, &msg)
        .await
        .expect_err("a session cookie must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// The allow-list on `type`: a refresh JWT is a valid signature over valid
/// claims and still must not authenticate. It falls through to the PAT
/// lookup, finds nothing, and is refused.
#[tokio::test]
async fn require_user_rejects_a_refresh_jwt() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "refresh@example.com").await;

    let refresh = raw
        .mint_access_token(
            &uid,
            &[("type", serde_json::json!("refresh"))],
            Duration::from_secs(3600),
        )
        .await;

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&refresh))
        .await
        .expect_err("a refresh token must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

#[tokio::test]
async fn require_user_rejects_an_expired_access_jwt() {
    let (_raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "expired@example.com").await;

    let expired = sign_access_token_expired(&uid, chrono::Utc::now().timestamp() - 60);

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&expired))
        .await
        .expect_err("an expired token must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// P2c: a password change, disable, soft-delete or role change bumps
/// `auth_version`, which invalidates every already-issued access JWT.
#[tokio::test]
async fn require_user_rejects_a_stale_auth_version() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "stale@example.com").await;

    let token = raw
        .mint_access_token(
            &uid,
            &[(users::AUTH_VERSION_FIELD, serde_json::json!(0))],
            Duration::from_secs(3600),
        )
        .await;
    users::bump_auth_version(ctx.as_ref(), &uid)
        .await
        .expect("bump auth_version");

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a token behind the user's auth_version must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// [SEC-038] A token minted against another deployment's issuer does not
/// authenticate here even when the signing secret matches.
#[tokio::test]
async fn require_user_rejects_a_foreign_issuer() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "iss@example.com").await;
    assert_eq!(
        TEST_ISSUER, "http://localhost:5173",
        "the fixture issuer must be `expected_issuer`'s declared default"
    );

    let token = raw
        .mint_access_token(
            &uid,
            &[("iss", serde_json::json!("https://elsewhere.example"))],
            Duration::from_secs(3600),
        )
        .await;

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a foreign issuer must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// `ensure_active` runs on the JWT path too: a token minted before the
/// account was disabled must stop working, exactly as it does for a PAT.
#[tokio::test]
async fn require_user_rejects_a_disabled_account_on_the_jwt_path() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "disabled@example.com").await;

    let token = raw
        .mint_access_token(&uid, &[], Duration::from_secs(3600))
        .await;
    users::set_disabled(ctx.as_ref(), &uid, true)
        .await
        .expect("disable the account");

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a disabled account must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

#[tokio::test]
async fn require_user_rejects_an_expired_pat() {
    let (_raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "e@example.com").await;

    let expired_pat_raw = "expired-pat";
    pats::insert(
        ctx.as_ref(),
        pats::NewPat {
            token_hash: hash_token(expired_pat_raw),
            user_id: uid.clone(),
            name: "old".into(),
            scopes: vec!["publish".into()],
            expires_at: Some("1970-01-02T00:00:00Z".into()),
        },
    )
    .await
    .expect("seed expired pat");

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(expired_pat_raw))
        .await
        .expect_err("expired pat");
    assert!(matches!(err, AuthError::Unauthorized));
}

/// The verifier is keyed on the deployment's own secret: a well-formed access
/// token signed with a different master secret is not a JWT as far as this
/// service is concerned, so it falls through to the PAT lookup and fails.
#[tokio::test]
async fn require_user_rejects_a_token_signed_with_a_foreign_secret() {
    use wafer_block_crypto::primitives;

    let (_raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "foreign@example.com").await;
    assert_ne!(TEST_MASTER_SECRET, "some-other-deployments-master-secret");

    let derived = primitives::derive_block_key(
        b"some-other-deployments-master-secret",
        impresspress_core::blocks::auth_ui::AUTH_UI_BLOCK_ID,
    );
    let mut claims = std::collections::BTreeMap::new();
    claims.insert("sub".to_string(), serde_json::json!(uid));
    claims.insert("type".to_string(), serde_json::json!("access"));
    claims.insert("iss".to_string(), serde_json::json!(TEST_ISSUER));
    let token = primitives::jwt_sign(claims, Duration::from_secs(3600), derived.as_bytes())
        .expect("sign with a foreign key");

    let svc = AuthServiceImpl;
    let err = svc
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a foreign-secret token must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// The `family` claim of an access JWT, read off its payload.
fn family_claim(token: &str) -> String {
    let payload = token.split('.').nth(1).expect("a JWT has a payload");
    let claims: serde_json::Value = serde_json::from_slice(
        &wafer_block_crypto::primitives::b64url_decode(payload).expect("base64url payload"),
    )
    .expect("JSON claims");
    claims["family"]
        .as_str()
        .expect("the token names a family")
        .to_string()
}

/// Every token `mint_access_token` signs belongs to a login family with its
/// session row, a fresh family or the one the case names, as a real sign-in
/// leaves it. Without the row such a token would be refused for its family
/// once that is checked, whatever the case meant to test.
#[tokio::test]
async fn a_minted_access_token_has_its_familys_session_row() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "family@example.com").await;

    let fresh = raw
        .mint_access_token(&uid, &[], Duration::from_secs(3600))
        .await;
    let chosen = raw
        .mint_access_token(
            &uid,
            &[("family", serde_json::json!("fam-chosen"))],
            Duration::from_secs(3600),
        )
        .await;
    assert_eq!(family_claim(&chosen), "fam-chosen");

    for token in [fresh, chosen] {
        let family = family_claim(&token);
        let row = sessions::find_for_user(ctx.as_ref(), &uid, &family)
            .await
            .expect("read the session row");
        assert!(row.is_some(), "family {family} has its session row");
    }
}

/// SEC-02: an access JWT authenticates only while its login family is
/// signed in. A token with no `family` claim names no family, so it is
/// refused even though everything else about it checks out. No sign-in mints
/// one, so it is signed here by hand, through the same crypto service and
/// caller as [`MintAccessToken::mint_access_token`].
#[tokio::test]
async fn require_user_rejects_an_access_jwt_without_a_family() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "familyless@example.com").await;

    let claims = std::collections::BTreeMap::from([
        ("sub".to_string(), serde_json::json!(uid)),
        ("type".to_string(), serde_json::json!("access")),
        ("iss".to_string(), serde_json::json!(TEST_ISSUER)),
    ]);
    let as_auth_ui = raw
        .fixture()
        .running_as(impresspress_core::blocks::auth_ui::AUTH_UI_BLOCK_ID);
    let token = wafer_core::clients::crypto::sign(&as_auth_ui, &claims, Duration::from_secs(3600))
        .await
        .expect("sign the family-less token");

    let err = AuthServiceImpl
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a token with no family must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// SEC-02: the `auth@v1` surface honours a revocation as the pipeline does.
/// Deleting the family's session row — what every revocation does first —
/// ends a token that authenticated a moment before.
#[tokio::test]
async fn require_user_rejects_a_token_whose_family_has_ended() {
    let (raw, ctx) = fixture().await;
    let uid = seed_user_id(ctx.as_ref(), "ended@example.com").await;
    let token = raw
        .mint_access_token(
            &uid,
            &[("family", serde_json::json!("fam-ended"))],
            Duration::from_secs(3600),
        )
        .await;
    assert_eq!(
        AuthServiceImpl
            .require_user(&*ctx, &msg_with_bearer(&token))
            .await
            .expect("the family is signed in")
            .0,
        uid
    );

    sessions::delete(ctx.as_ref(), "fam-ended")
        .await
        .expect("end the family");
    let err = AuthServiceImpl
        .require_user(&*ctx, &msg_with_bearer(&token))
        .await
        .expect_err("a token whose family has ended must not authenticate");
    assert!(matches!(err, AuthError::Unauthorized), "got {err:?}");
}

/// The service checks a token with the deployment's secret, and only with one
/// of at least 32 bytes. Without it the caller gets a general `Internal`
/// error, whichever token is presented. What is wrong with the secret is for
/// the log (`blocks::auth::service`'s own tests).
#[tokio::test]
async fn require_user_answers_a_general_error_without_a_usable_jwt_secret() {
    for configured in [None, Some("short")] {
        let mut ctx = auth_fixture(AUTH_BLOCK_ID).await;
        match configured {
            None => ctx.unset_config(JWT_SECRET_KEY),
            Some(value) => ctx.set_config(JWT_SECRET_KEY, value),
        }
        migrations::apply(&ctx).await.expect("migrations");
        let uid = seed_user_id(&ctx, "unconfigured@example.com").await;
        let token =
            access_token_signed_with(&ctx, configured.unwrap_or_default(), &uid, &["admin"]).await;

        let err = AuthServiceImpl
            .require_user(&ctx, &msg_with_bearer(&token))
            .await
            .expect_err("no token is checked without a usable secret");
        let AuthError::Backend(err) = err else {
            panic!("{configured:?}: expected the configuration error, got {err:?}");
        };
        assert_eq!(err.code, ErrorCode::Internal, "{configured:?}: {err:?}");
        assert_eq!(
            err.message, "Authentication is unavailable",
            "{configured:?}"
        );
    }
}
