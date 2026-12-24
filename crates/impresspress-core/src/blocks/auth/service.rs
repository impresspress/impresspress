//! AuthServiceImpl — implements the wafer-core `AuthService` trait.
//!
//! Authenticates the credential impresspress actually issues. Every signed-in
//! request carries an access JWT, as an `auth_token` cookie or as an
//! `Authorization: Bearer` header; a token
//! [`crate::crypto::verify_access_token`] accepts resolves to its `sub`. Any
//! other token is looked up as a personal access token in
//! `wafer_run__auth__personal_access_tokens` (whose `last_used_at` is bumped),
//! and a request carrying neither is unauthenticated. A bootstrap token is not
//! a credential here: it is redeemed for the first administrator's account
//! (`auth_ui::api::bootstrap`), and that account signs in like every other.
//!
//! The session table holds no credential a request presents. A row there is a
//! login family (B12): a device on the userportal list, and the liveness every
//! access token is checked against — a token whose family has no live row is
//! refused ([`crate::crypto::verify_access_token`], SEC-02).
//!
//! No document states the cross-block contract; code does.
//! [`crate::blocks::register_auth`] installs this impl behind wafer-core's
//! framework `AuthBlock`, which is what other blocks reach, and
//! [`auth_grants`] enumerates every OTHER block allowed to touch this block's
//! `wafer_run__auth__*` tables and `WAFER_RUN__AUTH__*` config keys.

use wafer_core::interfaces::auth::service::{
    AuthError, AuthService, Role, TokenScope, UserId, UserProfile,
};
use wafer_run::{context::Context, ErrorCode, Message, WaferError};

use super::repo::{pats, users};
use crate::{
    blocks::crud::{classify_db_error, DbFailure},
    crypto::JwtSecret,
};

/// A failed lower-level call under an auth check, as the [`AuthError`] the
/// caller gets.
///
/// The auth handler passes a `Backend` error to the calling block
/// untouched, and the HTTP boundary writes its message into the response
/// body — while a raw WRAP refusal names the grant and the table. So the
/// error goes through the database-error classifier every block uses
/// ([`classify_db_error`]): a refusal arrives as `Backend(PermissionDenied
/// "Access denied")`, `Backend(ResourceExhausted)` or, for a duplicate key,
/// `Backend(AlreadyExists)`, with its detail logged under `context`.
///
/// A call the runtime refused because the request it serves was cancelled or
/// ran out of time keeps its code ([`super::request_ended`]): `Cancelled`
/// (499) or `DeadlineExceeded` (504). The service runs in the request's own
/// frame, so these are the request's fate, not a verdict on its credential —
/// never `Unauthorized`, and not the 503 of a backend that is down.
///
/// Of the rest, an unreachable backend (`Unavailable`) is
/// [`AuthError::ProviderDown`], which the auth handler answers `Unavailable`
/// (503) so the client keeps its retry signal; any other failure is a
/// genuine fault, logged here and sent on as a generic `Internal`.
fn backend_error(error: WaferError, context: &str) -> AuthError {
    if let Some(ended) = super::request_ended(&error, context) {
        return AuthError::Backend(ended);
    }
    match classify_db_error(error, None, context) {
        // Logged by the classifier, which replaced the backend's text.
        DbFailure::Refused(refusal) if refusal.code() == ErrorCode::Unavailable => {
            AuthError::ProviderDown("Authentication is temporarily unavailable".to_string())
        }
        DbFailure::Refused(refusal) => AuthError::Backend(refusal.into_error()),
        DbFailure::Internal(fault) => {
            tracing::error!(context = %context, error = %fault, "auth backend call failed");
            AuthError::Backend(WaferError::new(
                ErrorCode::Internal,
                "Authentication is unavailable",
            ))
        }
    }
}

/// An `Init` step's failure, for the runtime rather than a client: the cause
/// as it stands — its code and detail code, which decide whether the runtime
/// retries the block (`wafer_run::init_failure_is_transient`) — named by
/// `context`.
///
/// Not [`backend_error`]: that is the handler mapping, which seals a fault as
/// a generic `Internal` and turns an unreachable backend into
/// [`AuthError::ProviderDown`] for a client to be told. Neither reaches the
/// runtime with its class — `wafer-core`'s auth block answers every
/// `AuthError` but `Internal` and `Backend` as `Internal` at `Init` — so an
/// outage read at `Init` (a stored-config read during a D1 outage) would fail
/// the block permanently, and with it a whole request-path build.
fn init_error(error: WaferError, context: &str) -> AuthError {
    let mut error = error;
    error.message = format!("{context}: {}", error.message);
    AuthError::Backend(error)
}

/// `AuthService` implementation backed by the auth block's repo layer.
///
/// It holds nothing. Every method reaches the database through the `ctx` of
/// the call it serves — the auth block's own frame for that message, with the
/// request's deadline, cancellation and per-call config. A context kept here
/// would own every registered block, the framework `AuthBlock` that owns this
/// service among them: a reference cycle, and the runtime would never be
/// freed (`Context::clone_arc`; `scripts/grep-guard-stored-context.sh`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AuthServiceImpl;

/// sha256 of a raw token string. Exposed so tests and the (future) session
/// issuance helper in Plan A2 agree on the hash format. Thin wrapper over
/// [`crate::util::sha256`] — there is one canonical sha256
/// implementation in `crate::util` (re-exported from `wafer_block::hash`).
pub fn hash_token(raw: &str) -> Vec<u8> {
    crate::util::sha256(raw.as_bytes()).to_vec()
}

/// Extract a Bearer token from the `Authorization` header.
fn bearer_from(msg: &Message) -> Option<String> {
    let v = msg.header("authorization");
    if v.is_empty() {
        return None;
    }
    v.strip_prefix("Bearer ").map(str::to_owned)
}

/// The credential the request presents: the `Authorization: Bearer` token, or
/// failing that the `auth_token` cookie.
///
/// The cookie fallback is the same one `blocks::router` applies
/// (`router.rs:97-107`), and it has to be repeated here because the router
/// resolves the cookie into a Bearer *value it passes to `handle_request`* —
/// it does not restamp the header onto the `Message`. Without this, a service
/// method reached on a cookie-authenticated request would find no credential
/// at all and answer `Unauthorized` to the one credential the browser
/// actually sends.
///
/// Accepting it here adds no trust: the token still has to pass
/// [`crate::crypto::verify_access_token`] or match a PAT row. The CSRF concern
/// the router documents about cookie-sourced credentials — that a cross-site
/// page can ride them ambiently — is answered before dispatch by
/// `csrf::enforce_origin_policy`, and this path is reached from another
/// block's `auth.*` message rather than from a browser navigation.
fn presented_token(msg: &Message) -> Option<String> {
    if let Some(bearer) = bearer_from(msg).filter(|t| !t.is_empty()) {
        return Some(bearer);
    }
    let cookie = msg.cookie("auth_token");
    (!cookie.is_empty()).then(|| cookie.to_owned())
}

/// Returns `true` iff `expires_at` parses as an RFC3339 timestamp earlier
/// than now. Parsing the timestamp avoids the mixed-format trap of string
/// comparison (`+00:00` vs `Z`) — the auth tables intermix both because
/// some repo helpers write `…Z` and others use `to_rfc3339()`.
///
/// Unparseable inputs are treated as "expired" — a malformed expiry on a
/// session row is safer to reject than silently grant.
fn is_expired(expires_at: &str) -> bool {
    match chrono::DateTime::parse_from_rfc3339(expires_at) {
        Ok(exp) => chrono::Utc::now() >= exp.with_timezone(&chrono::Utc),
        Err(_) => true,
    }
}

/// Internal credential classification used by all three require_* methods.
enum Creds {
    /// A verified access JWT; the payload is its `sub`, already checked
    /// against the signature, `type`, issuer, login-family and
    /// `auth_version` rules by [`crate::crypto::verify_access_token`].
    Jwt(String),
    /// A presented token that is not an access JWT, as the sha256 of the raw
    /// token — the lookup key in `wafer_run__auth__personal_access_tokens`.
    Pat(Vec<u8>),
}

/// Classify the credential on `msg`.
///
/// A token that verifies as an access JWT is that; any other token is a
/// candidate PAT; no token at all is unauthenticated. A token whose
/// verification could not be completed (a failed login-family or
/// `auth_version` read) is neither: it is `AuthError::Backend` with the
/// error [`crate::crypto::verify_access_token`] classified. The token is whichever
/// of the `Authorization: Bearer` header and the `auth_token` cookie the
/// request carries ([`presented_token`]). The `wafer_session` cookie this used
/// to accept in a branch of its own was issued by nothing.
///
/// The secret comes from [`JwtSecret::from_ctx`] (as in `csrf.rs`) and
/// the issuer from `crypto::expected_issuer`, so this service applies exactly
/// the deployment's own token policy — the same two values `pipeline.rs`
/// passes to `extract_auth_meta`. Without a usable secret no token can be
/// checked: the log says what is wrong with it, and the caller gets
/// [`backend_error`]'s general answer. `ctx` is the frame of the call being
/// served, so `config_get` reads the caller's per-call config layer over the
/// runtime's config: a flow step whose `config` sets the JWT secret key
/// changes the secret this check verifies against. Flow config is
/// operator-authored, so that is the operator's choice, not a caller's.
async fn extract_creds(ctx: &dyn Context, msg: &Message) -> Result<Creds, AuthError> {
    let Some(bearer) = presented_token(msg) else {
        return Err(AuthError::Unauthorized);
    };
    let secret =
        JwtSecret::from_ctx(ctx).map_err(|e| backend_error(e, "auth: read the token secret"))?;
    let expected_iss = crate::crypto::expected_issuer(ctx)
        .await
        .map_err(|e| backend_error(e, "auth: read the token issuer"))?;
    // A check that could not be completed is already classified for the
    // client (`credential_check_failed`), so it is passed on as it stands
    // rather than through `backend_error`, which would classify it twice.
    if let Some(claims) = crate::crypto::verify_access_token(ctx, &bearer, &secret, &expected_iss)
        .await
        .map_err(AuthError::Backend)?
    {
        return Ok(Creds::Jwt(claims.sub));
    }
    Ok(Creds::Pat(hash_token(&bearer)))
}

/// Static WRAP grants for the framework `wafer-run/auth` block: every other
/// block allowed to reach this block's `wafer_run__auth__*` tables and
/// `WAFER_RUN__AUTH__*` config keys.
///
/// Returned by [`AuthService::grants`], which `AuthBlock::info()` consumes so
/// the runtime registers them at startup — that is the only non-test caller.
/// `test_support::TestContext` collects it the same way, through a real
/// `Wafer` registration of the auth block, so WRAP tests enforce against the
/// real list rather than re-listed literals.
///
/// This vec is the source of truth: no document mirrors it, and nothing
/// derives it. `scripts/audit-wrap-grants.sh` is what keeps it honest — it
/// walks the typed `db::*` callsites under `blocks/` and fails CI when the
/// table's OWNING block declares no grant covering one, which for every
/// `wafer_run__auth__*` table is this vec. Its own header states what it does
/// not reach: raw SQL, `call_block_buffered`, the dev guest templates, and
/// sites carrying an `audit-allow` pragma.
pub fn auth_grants() -> Vec<wafer_block::types::ResourceGrant> {
    // String literals are used (instead of repo::*::TABLE consts) so the
    // static WRAP-grant audit script (scripts/audit-wrap-grants.sh) can
    // resolve every grant target — its const-resolver only follows
    // top-level `super::NAME` paths, not nested module paths like
    // `repo::users::TABLE`. Each literal must stay in sync with the
    // corresponding `pub const TABLE` in repo/*.rs.
    vec![
        // auth-ui owns the SSR / JSON / OAuth handlers and writes every
        // auth table during login, signup, OAuth callback, etc. The
        // wildcard covers users / sessions / pats / provider_links /
        // bootstrap_tokens / orgs / api_keys without enumerating each.
        wafer_run::ResourceGrant::read_write("impresspress/auth-ui", "wafer_run__auth__*"),
        // P2c: the pipeline router (ImpresspressRouterBlock, id
        // `impresspress/router`) checks every access JWT during request
        // preprocessing — `crate::crypto::verify_access_token`, through
        // `extract_auth_meta` — and that check calls
        // `blocks::auth::current_auth_version()`, which reads the users row
        // through `repo::users::auth_version()`, in the router's context.
        // Without this grant WRAP denies the users-table read and every
        // request bearing an access JWT is refused with 403 "Access denied"
        // (`blocks::auth::credential_check_failed`).
        wafer_run::ResourceGrant::read("impresspress/router", "wafer_run__auth__users"),
        // [SEC-02] The same step asks whether the token's login family is
        // still signed in (`repo::sessions::is_live`), reading its session
        // row in the router's context on every request bearing an access
        // JWT. Without this grant WRAP denies the read and every such request
        // is refused with 403 "Access denied", the same as the read above.
        wafer_run::ResourceGrant::read("impresspress/router", "wafer_run__auth__sessions"),
        // The API-key half of the same step: `blocks::auth::authenticate_api_key`
        // looks the key up in the router's context on every request bearing
        // `Authorization: ApiKey …`. Without this grant WRAP denies the read
        // and every such request is refused with 403 "Access denied".
        wafer_run::ResourceGrant::read("impresspress/router", "wafer_run__auth__api_keys"),
        // Admin block reads auth tables for the admin dashboards. The
        // wildcard mirrors the legacy AuthBlock grant — admin/pages/users
        // reads users, sessions, AND api_keys (the API-key tab) so the
        // narrower per-table list would regress.
        wafer_run::ResourceGrant::read("impresspress/admin", "wafer_run__auth__*"),
        // Userportal `/b/userportal/sessions` page lists the caller's
        // sessions and revokes individual rows. Read+write because revoke
        // deletes the row; reads are scoped to the caller's user_id by
        // the repo helper.
        wafer_run::ResourceGrant::read_write(
            "impresspress/userportal",
            "wafer_run__auth__sessions",
        ),
        // [B12] The same revoke burns the family's refresh rows before
        // deleting the session row — that is what actually signs the device
        // out. Without this grant every revoke would 500 (or, worse under a
        // swallowing handler, report success while the device kept
        // refreshing). Read+write: `revoke_family` updates the rows, and the
        // ownership check that precedes it reads the session row, not this
        // table.
        wafer_run::ResourceGrant::read_write("impresspress/userportal", "wafer_run__auth__tokens"),
        // Userportal `/b/userportal/security` lists the caller's linked OAuth
        // providers and removes individual ones. Read+write because the
        // unlink deletes the row; both the list and the delete are scoped to
        // the caller's user_id in the repo helper.
        wafer_run::ResourceGrant::read_write(
            "impresspress/userportal",
            "wafer_run__auth__provider_links",
        ),
        // The same unlink refuses to remove an account's last way in, which
        // means asking whether it has a password at all. Read-only: the
        // userportal never writes a credential — the change-password form on
        // that page posts to the auth block.
        wafer_run::ResourceGrant::read(
            "impresspress/userportal",
            "wafer_run__auth__local_credentials",
        ),
        wafer_run::ResourceGrant::read_write("impresspress/userportal", "wafer_run__auth__users"),
        wafer_run::ResourceGrant::read("impresspress/products", "wafer_run__auth__users"),
        // Wave 3: rate_limit.rs (called from products + files blocks) writes to
        // wafer_run__auth__rate_limits on the wasm32 (Cloudflare Workers) path.
        // Native uses an in-memory Mutex<HashMap> counter and never touches the DB.
        // auth-ui is already covered by the wildcard grant above.
        wafer_run::ResourceGrant::read_write(
            "impresspress/products",
            "wafer_run__auth__rate_limits",
        ),
        wafer_run::ResourceGrant::read_write("impresspress/files", "wafer_run__auth__rate_limits"),
        // Public ticket submissions fail closed around this durable counter;
        // maintenance also prunes rows older than the bounded retention window.
        wafer_run::ResourceGrant::read_write(
            "impresspress/tickets",
            "wafer_run__auth__rate_limits",
        ),
        // The contact form's limits, counted in the same table on wasm32.
        wafer_run::ResourceGrant::read_write(
            "impresspress/contact",
            "wafer_run__auth__rate_limits",
        ),
        // The two limits on outgoing mail, counted in the same table on wasm32.
        wafer_run::ResourceGrant::read_write("impresspress/email", "wafer_run__auth__rate_limits"),
        // Signalling's limit, counted in the same table on wasm32.
        wafer_run::ResourceGrant::read_write("impresspress/signal", "wafer_run__auth__rate_limits"),
        // auth-ui's login / signup / refresh handlers read the auth-policy
        // config vars declared by `auth::config` (owned by this block). These
        // are CONFIG resources (uppercase `WAFER_RUN__AUTH__*`), a different
        // namespace from the lowercase `wafer_run__auth__*` DATABASE grant
        // above — so the DB wildcard does not cover them. Without these
        // config-typed grants WRAP denies the reads and auth-ui silently
        // falls back to defaults, so an operator's REQUIRE_VERIFICATION /
        // ALLOWED_EMAIL_DOMAINS / ACCESS_TOKEN_LIFETIME_SECS settings are
        // ignored. `allows_config_key` is an exact-match check, so each key is
        // granted explicitly (no wildcard).
        wafer_run::ResourceGrant::read(
            "impresspress/auth-ui",
            super::config::REQUIRE_VERIFICATION_KEY,
        )
        .typed(wafer_run::ResourceType::Config),
        wafer_run::ResourceGrant::read(
            "impresspress/auth-ui",
            super::config::ALLOWED_EMAIL_DOMAINS_KEY,
        )
        .typed(wafer_run::ResourceType::Config),
        wafer_run::ResourceGrant::read(
            "impresspress/auth-ui",
            super::config::ACCESS_TOKEN_LIFETIME_SECS_KEY,
        )
        .typed(wafer_run::ResourceType::Config),
    ]
}

/// Reject a resolved user id whose account is disabled or soft-deleted.
/// The single lifecycle-state gate shared by every `require_*` credential
/// path — session cookies and PATs resolve a user id without otherwise
/// loading the user row, so without this they would authenticate a
/// deactivated account.
async fn ensure_active(ctx: &dyn Context, user_id: &str) -> Result<(), AuthError> {
    let user = users::find_by_id(ctx, user_id)
        .await
        .map_err(|e| backend_error(e, "auth: user lookup"))?
        .ok_or(AuthError::Unauthorized)?;
    if !user.is_active() {
        return Err(AuthError::Unauthorized);
    }
    Ok(())
}

#[wafer_block::wafer_async_trait]
impl AuthService for AuthServiceImpl {
    /// Apply auth migrations and run the bootstrap admin step where
    /// [`super::bootstrap::should_run`] says so. Invoked by the
    /// framework `AuthBlock::lifecycle(Init)` (wafer-run #41/#45) once at
    /// startup. Mirrors the body of the custom impresspress `AuthBlock::lifecycle`
    /// so the framework block has a self-sufficient service to delegate to.
    async fn init(&self, ctx: &dyn Context) -> Result<(), AuthError> {
        // Auth's migrations run here (not in a `Block::lifecycle`) because the
        // service `init` needs an `AuthError` return shape, not the
        // `WaferError` that `migration_helper::lifecycle_init` produces — so
        // this calls the shared `apply_migrations` directly with the block's
        // single-source migration consts. Its error already names the block,
        // and goes back as the `WaferError` `lifecycle_init` would have made,
        // code included: a refusal stays `FailedPrecondition`, an unavailable
        // database `Unavailable`, so the runtime retries only what may clear.
        let outcome =
            crate::migration_helper::apply_migrations(ctx, &super::migrations::MIGRATIONS)
                .await
                .map_err(|e| AuthError::Backend(e.to_wafer_error()))?;
        crate::site_address::log_unusable_address(ctx)
            .await
            .map_err(|e| init_error(e, "auth init: the site's address"))?;
        let cfg = super::config::AuthConfig::from_ctx(ctx)
            .await
            .map_err(|e| init_error(e, "auth init: config"))?;
        if !super::bootstrap::should_run(ctx, outcome, &cfg) {
            return Ok(());
        }
        super::bootstrap::run(ctx, &cfg)
            .await
            .map_err(|e| match e {
                // The operator's to fix, so in its own words: the boot that
                // refuses to start says which key is missing.
                super::bootstrap::RunError::Misconfigured(refusal) => AuthError::Backend(refusal),
                super::bootstrap::RunError::Failed(e) => {
                    init_error(e, "auth init: bootstrap admin")
                }
            })?;
        Ok(())
    }

    /// WRAP grants the auth block declares for downstream consumers. The
    /// framework `AuthBlock::info()` embeds these into `BlockInfo::grants`
    /// (wafer-run #45) so the runtime registers them at startup.
    ///
    /// Delegates to the [`auth_grants`] free function, which is where the list
    /// actually lives, so it can be read without instantiating the framework
    /// block. This method is the only caller that is not a test; see
    /// [`auth_grants`] for who reads it the other way and why.
    fn grants(&self) -> Vec<wafer_block::types::ResourceGrant> {
        auth_grants()
    }

    async fn require_user(&self, ctx: &dyn Context, msg: &Message) -> Result<UserId, AuthError> {
        match extract_creds(ctx, msg).await? {
            // The token's own expiry, issuer, login family and
            // `auth_version` were checked by `verify_access_token`; what is
            // left is the account lifecycle, which no token can carry.
            Creds::Jwt(sub) => {
                ensure_active(ctx, &sub).await?;
                Ok(UserId(sub))
            }
            Creds::Pat(h) => {
                let row = pats::find_by_token_hash(ctx, &h)
                    .await
                    .map_err(|e| backend_error(e, "auth: personal access token lookup"))?
                    .ok_or(AuthError::Unauthorized)?;
                if let Some(exp) = row.expires_at.as_deref() {
                    if is_expired(exp) {
                        return Err(AuthError::Unauthorized);
                    }
                }
                pats::touch_last_used(ctx, &h)
                    .await
                    .map_err(|e| backend_error(e, "auth: personal access token touch"))?;
                ensure_active(ctx, &row.user_id).await?;
                Ok(UserId(row.user_id))
            }
        }
    }

    async fn require_token(
        &self,
        ctx: &dyn Context,
        msg: &Message,
        scope: TokenScope,
    ) -> Result<UserId, AuthError> {
        let creds = extract_creds(ctx, msg).await?;
        // Scopes live exclusively on PATs. A session access JWT presented here
        // is a category error — treat it as Forbidden so the caller knows the
        // credentials are valid but wrong type, not just missing.
        let h = match creds {
            Creds::Pat(h) => h,
            Creds::Jwt(_) => return Err(AuthError::Forbidden),
        };
        let row = pats::find_by_token_hash(ctx, &h)
            .await
            .map_err(|e| backend_error(e, "auth: personal access token lookup"))?
            .ok_or(AuthError::Unauthorized)?;
        if let Some(exp) = row.expires_at.as_deref() {
            if is_expired(exp) {
                return Err(AuthError::Unauthorized);
            }
        }
        let needed = match scope {
            TokenScope::Publish => "publish",
        };
        if !row.scopes.iter().any(|s| s == needed) {
            return Err(AuthError::Forbidden);
        }
        pats::touch_last_used(ctx, &h)
            .await
            .map_err(|e| backend_error(e, "auth: personal access token touch"))?;
        ensure_active(ctx, &row.user_id).await?;
        Ok(UserId(row.user_id))
    }

    async fn require_role(
        &self,
        ctx: &dyn Context,
        msg: &Message,
        role: Role,
    ) -> Result<UserId, AuthError> {
        let uid = self.require_user(ctx, msg).await?;
        // Admin is determined by the account's `user_roles` grants, the one
        // representation of a role, read through the same `get_user_roles`
        // the HTTP `is_admin` path's tokens are minted from. So a user granted
        // admin through the IAM UI is admin to trait consumers too, not only
        // to `/b/admin` routes. [F19]
        let has = match role {
            Role::Admin => crate::blocks::auth::helpers::get_user_roles(ctx, &uid.0)
                .await
                .map_err(|e| backend_error(e, "auth: role lookup"))?
                .iter()
                .any(|r| r == "admin"),
            Role::User => true, // any authenticated user
        };
        if has {
            Ok(uid)
        } else {
            Err(AuthError::Forbidden)
        }
    }

    async fn user_profile(
        &self,
        ctx: &dyn Context,
        user: UserId,
    ) -> Result<UserProfile, AuthError> {
        let row = users::find_by_id(ctx, &user.0)
            .await
            .map_err(|e| backend_error(e, "auth: profile lookup"))?
            .ok_or(AuthError::NotFound)?;
        // The account's grants decide it, exactly as they decide
        // `require_role(Admin)`: the profile of an account an admin demoted
        // must not still say admin.
        let is_admin = crate::blocks::auth::helpers::get_user_roles(ctx, &row.id)
            .await
            .map_err(|e| backend_error(e, "auth: profile role lookup"))?
            .iter()
            .any(|r| r == "admin");
        let role = if is_admin { Role::Admin } else { Role::User };
        Ok(UserProfile {
            id: UserId(row.id),
            email: row.email,
            display_name: row.display_name,
            avatar_url: row.avatar_url,
            role,
            orgs: Vec::new(), // populated by Plan C
        })
    }
}

#[cfg(test)]
mod tests {
    //! Trait-level dispatch tests for `init` + `grants`. The underlying
    //! `migrations::apply` and `bootstrap::run` helpers have their own
    //! integration tests in `tests/auth/` — what we exercise here is that
    //! `<AuthServiceImpl as AuthService>::init` actually calls them, and
    //! that `grants()` returns the expected consumer set.
    use std::sync::Arc;

    use super::*;
    use crate::{
        platform_state::user_roles,
        test_support::{access_token_for, TestContext},
    };

    /// A `Message` presenting `token` the way the router presents the
    /// `auth_token` cookie: as an `Authorization: Bearer` header.
    fn bearer_msg(token: &str) -> Message {
        let mut msg = Message::new("auth.require_role");
        msg.set_meta("http.header.authorization", format!("Bearer {token}"));
        msg
    }

    /// `TestContext::with_admin` in the auth block's frame. Its config
    /// snapshot holds the token secret, which `extract_creds` reads
    /// synchronously to verify the access token the request carries.
    async fn with_admin_as_auth() -> TestContext {
        TestContext::with_admin()
            .await
            .running_as(crate::blocks::auth::AUTH_BLOCK_ID)
    }

    /// `ctx` with the framework `wafer-run/auth` block over [`AuthServiceImpl`]
    /// registered, as the runtime registers it: a caller reaches it through
    /// `call_block`, and the service reaches the database through the callee
    /// frame the dispatch builds — so a database refusal the test installs
    /// with `TestContext::refuse_database_op` is what the service meets.
    fn refused_under_auth(mut ctx: TestContext) -> TestContext {
        ctx.register_block(
            "wafer-run/auth",
            Arc::new(wafer_core::service_blocks::auth::AuthBlock::new(Arc::new(
                AuthServiceImpl,
            ))),
        );
        ctx
    }

    /// The response a caller route renders for `require_user` on `request`:
    /// the typed client's error handed straight back, through the HTTP
    /// boundary's `collect_http_response` — the shape every `auth@v1`
    /// consumer has.
    async fn require_user_response(ctx: &TestContext, request: &Message) -> (u16, String) {
        let out = match wafer_core::clients::auth::require_user(ctx, request).await {
            Ok(id) => panic!("a failed credential check must not authenticate {id}"),
            Err(e) => wafer_run::OutputStream::error(e),
        };
        let response = wafer_block::http_codec::collect_http_response(out).await;
        let body = String::from_utf8(response.body).expect("UTF-8 body");
        (response.status, body)
    }

    #[tokio::test]
    async fn init_applies_migrations_and_runs_bootstrap_on_fresh_ctx() {
        // Admin migrations are pre-applied so the `block_settings` tracking
        // table exists — `apply_pending` requires it to upsert the
        // `current_hash` row. In production `register_all_static_blocks`
        // registers admin first, so its Init runs before auth's.
        let ctx = Arc::new(
            TestContext::with_admin()
                .await
                .running_as(crate::blocks::auth::AUTH_BLOCK_ID),
        );
        let service = AuthServiceImpl;

        service
            .init(&*ctx)
            .await
            .expect("init applies migrations and runs bootstrap");

        // Migrations applied → users table exists and is queryable.
        // No bootstrap admin env vars → bootstrap no-ops, table stays empty.
        assert_eq!(
            users::count(&*ctx)
                .await
                .expect("users table exists after init"),
            0
        );
    }

    #[tokio::test]
    async fn init_is_idempotent() {
        // Running init twice must be safe — migrations track applied
        // versions and bootstrap does nothing without a configured credential.
        // Admin pre-applied for the same reason as above.
        let ctx = Arc::new(
            TestContext::with_admin()
                .await
                .running_as(crate::blocks::auth::AUTH_BLOCK_ID),
        );
        let service = AuthServiceImpl;

        service.init(&*ctx).await.expect("first init");
        service
            .init(&*ctx)
            .await
            .expect("second init is idempotent");
    }

    /// An email-only first boot fails `Init` with the refusal's own words,
    /// not the masked "Authentication is unavailable" a backend fault gets:
    /// this is the message the operator reads when the server refuses to
    /// start, and it has to say which key is missing.
    #[tokio::test]
    async fn init_reports_an_email_only_first_boot_in_its_own_words() {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::auth::AUTH_BLOCK_ID);
        ctx.set_config(
            crate::blocks::auth::config::BOOTSTRAP_ADMIN_EMAIL_KEY,
            "root@example.com",
        );

        let err = AuthServiceImpl
            .init(&ctx)
            .await
            .expect_err("an email-only first boot must fail Init");
        let AuthError::Backend(refusal) = err else {
            panic!("expected the refusal itself, got {err:?}");
        };
        assert_eq!(refusal.code, ErrorCode::InvalidArgument);
        assert!(
            refusal
                .message
                .contains(crate::blocks::auth::config::BOOTSTRAP_ADMIN_PASSWORD_KEY),
            "the boot error names the missing key: {}",
            refusal.message
        );
    }

    /// Auth's `Init` as a settled Cloudflare cold isolate runs it: the
    /// schema is applied and the snapshot says so (the fast path), and the
    /// build does not carry `IMPRESSPRESS_RUN_MIGRATIONS`.
    async fn settled_request_path_ctx() -> TestContext {
        let mut ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::auth::AUTH_BLOCK_ID);
        crate::blocks::auth::migrations::apply(&ctx)
            .await
            .expect("apply auth migrations");
        let auth = &crate::blocks::auth::migrations::MIGRATIONS;
        ctx.set_config(
            crate::features::BLOCK_SETTINGS_CONFIG_KEY,
            &serde_json::json!({
                auth.block: { "migration": {
                    "current_hash": crate::migration_helper::migration_set_hash(auth.sqlite)
                } }
            })
            .to_string(),
        );
        assert!(!crate::migration_helper::is_provisioning_build(&ctx));
        ctx
    }

    /// The read the bootstrap starts with, refused: whether there is an
    /// administrator. An `Init` that runs the bootstrap fails on it.
    ///
    /// Names `user_roles::TABLE` only to aim the fault injector.
    fn refusing_the_bootstrap_read(ctx: &TestContext) -> crate::test_support::FailingDbOpContext {
        crate::test_support::FailingDbOpContext::new(
            ctx.clone(),
            vec![
                ("database.list", user_roles::TABLE),
                ("database.count", user_roles::TABLE),
            ],
        )
    }

    /// A settled cold isolate with no bootstrap key does not ask whether there
    /// is an administrator: the bootstrap is provisioning, not every-build
    /// work. The refused read would fail `Init` if sent.
    #[tokio::test]
    async fn a_settled_request_path_init_without_a_bootstrap_key_runs_no_bootstrap() {
        let ctx = settled_request_path_ctx().await;
        AuthServiceImpl
            .init(&refusing_the_bootstrap_read(&ctx))
            .await
            .expect("nothing is asked, so nothing is refused");
    }

    /// The same build on a provisioning build, or with auth's schema fresh,
    /// does run the bootstrap: the refused read fails `Init`. Each case also
    /// boots with the read allowed, so the only thing that fails it is that
    /// read (the error itself is masked, as every backend fault is).
    #[tokio::test]
    async fn a_provisioning_or_freshly_migrated_init_runs_the_bootstrap() {
        let mut provisioning = settled_request_path_ctx().await;
        provisioning.set_config(crate::migration_helper::RUN_MIGRATIONS_KEY, "1");
        AuthServiceImpl
            .init(&refusing_the_bootstrap_read(&provisioning))
            .await
            .expect_err("a provisioning build asks whether there is an administrator");
        AuthServiceImpl
            .init(&provisioning)
            .await
            .expect("with the read allowed, the same Init succeeds");

        let fresh = || async {
            TestContext::with_admin()
                .await
                .running_as(crate::blocks::auth::AUTH_BLOCK_ID)
        };
        let refused = fresh().await;
        assert!(!crate::migration_helper::is_provisioning_build(&refused));
        AuthServiceImpl
            .init(&refusing_the_bootstrap_read(&refused))
            .await
            .expect_err(
                "an Init that applied auth's schema asks too, even off a provisioning build",
            );
        AuthServiceImpl
            .init(&fresh().await)
            .await
            .expect("with the read allowed, the same Init succeeds");
    }

    /// An email left configured after the bootstrap is not a credential that
    /// can create an admin, so a settled cold isolate asks nothing because of
    /// it. Neither for a password alone, nor for a token that is too short.
    #[tokio::test]
    async fn a_value_that_creates_nobody_runs_no_bootstrap_on_a_cold_isolate() {
        let short = &crate::test_support::bootstrap_token("short")[1..];
        for (key, value) in [
            (
                crate::blocks::auth::config::BOOTSTRAP_ADMIN_EMAIL_KEY,
                "left-over@example.com",
            ),
            (
                crate::blocks::auth::config::BOOTSTRAP_ADMIN_PASSWORD_KEY,
                "left-over",
            ),
            (
                crate::blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY,
                short,
            ),
        ] {
            let mut ctx = settled_request_path_ctx().await;
            ctx.set_config(key, value);
            AuthServiceImpl
                .init(&refusing_the_bootstrap_read(&ctx))
                .await
                .unwrap_or_else(|e| panic!("{key} alone sends no read: {e:?}"));
        }
    }

    /// A bootstrap credential bound after the first deploy — on Cloudflare,
    /// forwarded by a consumer's `request_config` — still bootstraps on the
    /// next cold isolate, which is not a provisioning build.
    #[tokio::test]
    async fn a_bound_bootstrap_credential_bootstraps_on_a_request_path_build() {
        let mut ctx = settled_request_path_ctx().await;
        let token = crate::test_support::bootstrap_token("forwarded-after-deploy");
        ctx.set_config(
            crate::blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY,
            &token,
        );
        AuthServiceImpl.init(&ctx).await.expect("init");
        assert!(
            super::super::repo::bootstrap_tokens::is_valid(&ctx, &hash_token(&token))
                .await
                .expect("read"),
            "the bound credential installed its token"
        );
    }

    #[test]
    fn grants_declares_expected_consumers() {
        // grants() needs no context: the service holds none.
        let grants = AuthServiceImpl.grants();

        // The grant struct exposes grantee + resource as public fields;
        // we just check coverage of the four consumers.
        let consumers: Vec<&str> = grants.iter().map(|g| g.grantee.as_str()).collect();
        assert!(
            consumers.contains(&"impresspress/admin"),
            "grants must include admin: {consumers:?}"
        );
        assert!(
            consumers.contains(&"impresspress/userportal"),
            "grants must include userportal: {consumers:?}"
        );
        assert!(
            consumers.contains(&"impresspress/products"),
            "grants must include products: {consumers:?}"
        );
        // The pipeline router (impresspress/router) reads the login
        // family's session row and the account's auth_version from
        // verify_access_token. Without a grant, WRAP denies the read and
        // every signed-in request is refused with a 403.
        assert!(
            consumers.contains(&"impresspress/router"),
            "grants must include router (access-token check reads): {consumers:?}"
        );
        // Sanity: at least one grant exists per consumer (non-empty list).
        assert!(
            grants.len() >= 5,
            "expected ≥5 grants, got {}",
            grants.len()
        );
    }

    #[tokio::test]
    async fn get_user_roles_reads_every_grant() {
        // F19: a user granted admin through IAM resolves to admin through the
        // resolver `require_role` uses, alongside the `user` grant the account
        // was created with.
        use crate::platform_state::user_roles;

        let ctx = Arc::new(
            TestContext::with_admin()
                .await
                .running_as(crate::blocks::auth::AUTH_BLOCK_ID),
        );
        // Apply auth migrations so the `users` table exists.
        AuthServiceImpl
            .init(&*ctx)
            .await
            .expect("auth init applies user-table migrations");

        let user = crate::test_support::seed_user("roletable@e.co")
            .display_name("RT")
            .insert(&*ctx)
            .await;

        // Staged as the fixture: the auth block may append an account's own
        // grant and read grants, as in production, where every later grant
        // is admin's IAM's to write.
        user_roles::assign(&ctx.fixture(), &user.id, "admin", "")
            .await
            .expect("assign admin via roles table");

        let mut roles = crate::blocks::auth::helpers::get_user_roles(&*ctx, &user.id)
            .await
            .expect("get_user_roles reads the grants");
        roles.sort_unstable();
        assert_eq!(
            roles,
            ["admin", "user"],
            "the account's own grant and the IAM one"
        );
    }

    /// A grant row is the whole of an account's role: an account created with
    /// the `admin` grant — the role `bootstrap::create_admin` gives the first
    /// admin, through the same `insert_with_ops` — satisfies
    /// `require_role(Admin)` with a token that claims no roles, and stops
    /// satisfying it the moment the grant is removed. Before auth migration
    /// 016 a bootstrapped admin's role was an inline column IAM could not
    /// touch, so the second half failed.
    #[tokio::test]
    async fn a_grant_alone_decides_require_role() {
        use crate::{blocks::auth::repo::users::InitialRole, platform_state::user_roles};

        let ctx = Arc::new(with_admin_as_auth().await);
        let service = AuthServiceImpl;
        service
            .init(&*ctx)
            .await
            .expect("auth init applies user-table migrations");

        let user = crate::test_support::seed_user("granted-admin@e.co")
            .display_name("Granted")
            .role(InitialRole::Admin)
            .insert(&*ctx)
            .await;
        let grants = user_roles::list_for_user(&*ctx, &user.id)
            .await
            .expect("list grants");
        assert_eq!(
            grants.iter().map(|g| g.role.as_str()).collect::<Vec<_>>(),
            ["admin"],
            "the account is created with exactly its admin grant"
        );

        // The token claims no roles at all; the grant is what decides.
        let msg = bearer_msg(&access_token_for(&ctx, &user.id, &[]).await);
        let got = service
            .require_role(&*ctx, &msg, Role::Admin)
            .await
            .expect("a granted admin satisfies Role::Admin");
        assert_eq!(got.0, user.id);

        user_roles::remove(&ctx.fixture(), &grants[0].id)
            .await
            .expect("revoke the admin grant");
        assert!(
            matches!(
                service.require_role(&*ctx, &msg, Role::Admin).await,
                Err(AuthError::Forbidden)
            ),
            "with its grant removed the account is no admin"
        );
    }

    #[tokio::test]
    async fn require_role_admin_grants_via_roles_table_only() {
        // End-to-end version of the resolver test above: a real access-JWT
        // Message for an account created as a `user` and later granted admin
        // in user_roles::TABLE must satisfy `require_role(Role::Admin)`.
        use crate::platform_state::user_roles;

        let ctx = Arc::new(with_admin_as_auth().await);
        let service = AuthServiceImpl;
        service
            .init(&*ctx)
            .await
            .expect("auth init applies user-table migrations");

        let user = crate::test_support::seed_user("roletable-e2e@e.co")
            .display_name("RT2")
            .insert(&*ctx)
            .await;

        // Staged as the fixture: every grant after the account's own is
        // admin's IAM's to write.
        user_roles::assign(&ctx.fixture(), &user.id, "admin", "")
            .await
            .expect("assign admin via roles table");

        let got = service
            .require_role(
                &*ctx,
                &bearer_msg(&access_token_for(&ctx, &user.id, &[]).await),
                Role::Admin,
            )
            .await
            .expect("roles-table-only admin must satisfy Role::Admin");
        assert_eq!(got.0, user.id);
    }

    #[tokio::test]
    async fn ensure_active_rejects_disabled_and_deleted() {
        use crate::test_support::TestContext;

        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");

        let live = crate::test_support::seed_user("live@e.co")
            .display_name("Live")
            .insert(&ctx)
            .await;
        // Active user → Ok.
        assert!(ensure_active(&ctx, &live.id).await.is_ok());

        // Disabled → Unauthorized.
        users::set_disabled(&ctx, &live.id, true).await.unwrap();
        assert!(matches!(
            ensure_active(&ctx, &live.id).await,
            Err(AuthError::Unauthorized)
        ));

        // Missing user → Unauthorized (not a 500).
        assert!(matches!(
            ensure_active(&ctx, "does-not-exist").await,
            Err(AuthError::Unauthorized)
        ));
    }

    /// A database refusal under the auth service reaches a block that asked
    /// `wafer-run/auth` who its caller is as a 403 whose body says "Access
    /// denied" — not a 500, and not the refusal's own text, which names the
    /// grant and the table.
    ///
    /// The credential is a personal access token, so the refused call is the
    /// PAT lookup `require_user` makes itself. (An access JWT would not get
    /// that far: `crypto::verify_access_token` reads the account's
    /// `auth_version` first, and a failed read refuses the request there.)
    ///
    /// The route is the shape every `auth@v1` consumer has: the typed
    /// client's `require_user`, its error handed straight back as the
    /// response, rendered by the HTTP boundary's `collect_http_response`.
    #[tokio::test]
    async fn a_refused_token_lookup_reaches_the_caller_route_as_access_denied() {
        const REFUSAL: &str =
            "WRAP: impresspress/probe may not read wafer_run__auth__personal_access_tokens";

        let ctx = with_admin_as_auth().await;
        AuthServiceImpl
            .init(&ctx)
            .await
            .expect("auth init applies the auth migrations");
        let ctx = refused_under_auth(ctx.refuse_database_op(
            "database.list",
            pats::TABLE,
            WaferError::new(ErrorCode::PermissionDenied, REFUSAL),
        ));

        let mut request = Message::new("retrieve");
        request.set_meta("http.header.authorization", "Bearer wafer_pat_refused");
        let out = match wafer_core::clients::auth::require_user(&ctx, &request).await {
            Ok(id) => panic!("a refused token lookup must not authenticate {id}"),
            Err(e) => wafer_run::OutputStream::error(e),
        };
        let response = wafer_block::http_codec::collect_http_response(out).await;
        let body = String::from_utf8(response.body).expect("UTF-8 body");

        assert_eq!(response.status, 403, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).expect("a JSON error body");
        assert_eq!(
            json["message"],
            serde_json::json!("Access denied"),
            "{body}"
        );
        assert!(
            !body.contains("personal_access_tokens") && !body.contains("impresspress/probe"),
            "the refusal's grant and table must not reach the body: {body}"
        );
    }

    /// An unreachable backend under the same PAT lookup reaches the caller
    /// route as a 503 — the retry signal — with a generic message, while any
    /// other fault stays a 500. Neither carries the backend's text. (A call
    /// refused because the request was cancelled or timed out keeps its own
    /// code; see `a_request_that_ends_under_an_auth_check_keeps_its_code`.)
    #[tokio::test]
    async fn an_unavailable_token_lookup_reaches_the_caller_route_as_503() {
        const DETAIL: &str = "d1 unreachable while reading wafer_run__auth__personal_access_tokens";

        for (code, want_status) in [(ErrorCode::Unavailable, 503), (ErrorCode::Internal, 500)] {
            let ctx = with_admin_as_auth().await;
            AuthServiceImpl
                .init(&ctx)
                .await
                .expect("auth init applies the auth migrations");
            let ctx = refused_under_auth(ctx.refuse_database_op(
                "database.list",
                pats::TABLE,
                WaferError::new(code, DETAIL),
            ));

            let mut request = Message::new("retrieve");
            request.set_meta("http.header.authorization", "Bearer wafer_pat_down");
            let out = match wafer_core::clients::auth::require_user(&ctx, &request).await {
                Ok(id) => panic!("{code:?}: a failed token lookup must not authenticate {id}"),
                Err(e) => wafer_run::OutputStream::error(e),
            };
            let response = wafer_block::http_codec::collect_http_response(out).await;
            let body = String::from_utf8(response.body).expect("UTF-8 body");

            assert_eq!(response.status, want_status, "{code:?}: {body}");
            assert!(
                !body.contains("personal_access_tokens") && !body.contains("d1 unreachable"),
                "{code:?}: the backend's text must not reach the body: {body}"
            );
        }
    }

    /// An access JWT whose `auth_version` read fails reaches the caller route
    /// as a 503 — not the 401 a missing credential gets. The token used to be
    /// refused as unverifiable, fall through to the PAT lookup, find no row
    /// and answer `Unauthorized`: every `auth@v1` consumer saw its signed-in
    /// caller as signed out for as long as the database was down.
    #[tokio::test]
    async fn a_failed_auth_version_read_reaches_the_caller_route_as_503() {
        let ctx = with_admin_as_auth().await;
        AuthServiceImpl
            .init(&ctx)
            .await
            .expect("auth init applies the auth migrations");
        // A fresh user, so the verify-side `auth_version` cache holds no entry
        // for it that would answer the read this test makes fail.
        let user = crate::test_support::seed_user("down@e.co")
            .display_name("Down")
            .email_verified(true)
            .insert(&ctx)
            .await;
        let token = crate::test_support::access_token_for(&ctx, &user.id, &["user"]).await;
        let ctx = refused_under_auth(ctx.refuse_database_op(
            "database.get",
            users::TABLE,
            WaferError::new(ErrorCode::Internal, "simulated database outage"),
        ));

        let mut request = Message::new("retrieve");
        request.set_meta("http.header.authorization", format!("Bearer {token}"));
        let out = match wafer_core::clients::auth::require_user(&ctx, &request).await {
            Ok(id) => panic!("a failed auth_version read must not authenticate {id}"),
            Err(e) => wafer_run::OutputStream::error(e),
        };
        let response = wafer_block::http_codec::collect_http_response(out).await;
        let body = String::from_utf8(response.body).expect("UTF-8 body");

        assert_eq!(response.status, 503, "{body}");
        assert!(
            !body.contains("simulated database outage"),
            "the fault's own text must not reach the body: {body}"
        );
    }

    /// Without a usable token secret no token can be checked. The caller route
    /// answers a 500 that says no more than any other fault's, and the log says
    /// what is wrong with the secret, once.
    #[tokio::test]
    async fn an_unusable_token_secret_is_logged_and_reaches_the_caller_route_as_500() {
        use crate::{blocks::auth::JWT_SECRET_KEY, test_support::CapturedEvents};

        for configured in [None, Some("0123456789")] {
            let mut ctx = with_admin_as_auth().await;
            match configured {
                None => ctx.unset_config(JWT_SECRET_KEY),
                Some(value) => ctx.set_config(JWT_SECRET_KEY, value),
            }
            let ctx = refused_under_auth(ctx);

            let captured = CapturedEvents::install();
            let (status, body) = require_user_response(&ctx, &bearer_msg("any token")).await;
            let events = captured.events();
            drop(captured);

            assert_eq!(status, 500, "{configured:?}: {body}");
            let json: serde_json::Value = serde_json::from_str(&body).expect("a JSON error body");
            assert_eq!(
                json["message"],
                serde_json::json!("Authentication is unavailable"),
                "{configured:?}: {body}"
            );
            let said: Vec<_> = events
                .iter()
                .filter(|event| event.level == tracing::Level::ERROR)
                .filter_map(|event| event.fields.get("error"))
                .filter(|error| error.contains(JWT_SECRET_KEY))
                .collect();
            assert_eq!(said.len(), 1, "{configured:?}: {events:?}");
            assert!(
                said[0].contains("need at least 32"),
                "{configured:?}: {}",
                said[0]
            );
        }
    }

    /// A request that is cancelled or runs out of time while its credential
    /// is being checked keeps that fate: `Cancelled` (499) or
    /// `DeadlineExceeded` (504), with a message of impresspress's own —
    /// never the 401 that tells a signed-in client it has been signed out,
    /// and not the 503 of a backend that is down.
    ///
    /// The service reaches the database through the request's own frame, so
    /// the runtime refuses its calls with exactly these codes once the request
    /// is cancelled or late (`call_gates::admit_call`). Both credential paths
    /// are covered: a personal access token, whose lookup goes through
    /// `backend_error`, and an access JWT, whose `auth_version` read goes
    /// through `credential_check_failed`.
    #[tokio::test]
    async fn a_request_that_ends_under_an_auth_check_keeps_its_code() {
        const DETAIL: &str = "admit_call refused wafer_run__auth__users for impresspress/probe";

        for (code, want_status) in [
            (ErrorCode::Cancelled, 499),
            (ErrorCode::DeadlineExceeded, 504),
        ] {
            // PAT: the token lookup is the refused call.
            let ctx = with_admin_as_auth().await;
            AuthServiceImpl
                .init(&ctx)
                .await
                .expect("auth init applies the auth migrations");
            let ctx = refused_under_auth(ctx.refuse_database_op(
                "database.list",
                pats::TABLE,
                WaferError::new(code, DETAIL),
            ));
            let mut request = Message::new("retrieve");
            request.set_meta("http.header.authorization", "Bearer wafer_pat_ended");
            let (status, body) = require_user_response(&ctx, &request).await;
            assert_eq!(status, want_status, "PAT, {code:?}: {body}");
            assert!(!body.contains(DETAIL), "PAT, {code:?}: {body}");

            // Access JWT: the `auth_version` read is the refused call.
            let ctx = with_admin_as_auth().await;
            AuthServiceImpl
                .init(&ctx)
                .await
                .expect("auth init applies the auth migrations");
            let user = crate::test_support::seed_user(&format!("ended-{status}@e.co"))
                .display_name("Ended")
                .email_verified(true)
                .insert(&ctx)
                .await;
            let token = crate::test_support::access_token_for(&ctx, &user.id, &["user"]).await;
            let ctx = refused_under_auth(ctx.refuse_database_op(
                "database.get",
                users::TABLE,
                WaferError::new(code, DETAIL),
            ));
            let mut request = Message::new("retrieve");
            request.set_meta("http.header.authorization", format!("Bearer {token}"));
            let (status, body) = require_user_response(&ctx, &request).await;
            assert_eq!(status, want_status, "JWT, {code:?}: {body}");
            assert!(!body.contains(DETAIL), "JWT, {code:?}: {body}");
        }
    }
}
