//! The first administrator of a site, set up by the `wafer-run/auth` block.
//!
//! On `Init`, while the site has no administrator
//! ([`user_roles::admin_exists`]), [`run`] picks one of these paths based on
//! which bootstrap vars are set:
//!
//! 1. `BOOTSTRAP_ADMIN_EMAIL` + `BOOTSTRAP_ADMIN_PASSWORD` — hash the password
//!    via `wafer-run/crypto` and create the admin account, its `admin`
//!    grant, its `local_credentials` row and its address proof
//!    ([`create_admin`]). It is always a new account: one that already has
//!    the address keeps its role, and the log says to choose another address
//!    or to use a token.
//! 2. `BOOTSTRAP_ADMIN_TOKEN` — store sha256(token) in `bootstrap_tokens`
//!    with a 24h expiry, unless that token's row is already there, and log
//!    where to enter the token. The holder redeems it at
//!    `POST /b/auth/api/bootstrap` (`auth_ui::api::bootstrap`), which creates
//!    the admin through [`create_admin`] too.
//! 3. A value that creates nobody: `BOOTSTRAP_ADMIN_EMAIL` alone, since no
//!    sign-in grants a role from it, or a token its rule refuses
//!    ([`check_bootstrap_admin_token`]) — log an error that says what to set.
//!    The site starts without an administrator: nobody can become one until
//!    then. Such a token gets here from the environment, a native process's
//!    own or a Worker's secrets, or from a row an earlier version stored:
//!    nothing stores one now ([`crate::config_vars::is_first_admin_secret`]).
//! 4. Nothing set, or a password without an email — do nothing, and log how
//!    to get an administrator, with a token.
//!
//! 1 and 2 are the only ways an admin is created without an admin: no
//! signup, login, refresh or OAuth sign-in reads the bootstrap email.
//!
//! Ordinary accounts do not end this, an administrator does: from then on
//! [`run`] is a no-op regardless of config, and every one of these values is
//! spent. None of them fails an `Init`.
//!
//! # When it runs
//!
//! Auth's `Init` calls [`run`] when [`should_run`] says so:
//!
//! - on a **provisioning build** (`migration_helper::is_provisioning_build`):
//!   each native start, each browser build, Cloudflare's deploy funnel;
//! - when auth's own migrations ran at this `Init`
//!   (`MigrationOutcome::Applied`): no recorded migration state for auth,
//!   even on Cloudflare's request path;
//! - and on **any** build while a credential that can create the first
//!   admin is configured — an email and a password, or a token its rule
//!   accepts ([`AuthConfig::can_bootstrap_an_admin`]). That is how a
//!   credential configured after the first deploy still bootstraps. A key
//!   counts wherever `CONFIG_GET` finds it:
//!   - the map native fills from its environment, and the browser from the app
//!     it ships ([`crate::config_vars::is_first_admin_secret`]);
//!   - a row of the variables table: the email's, or a secret's that an earlier
//!     version or a hand put there;
//!   - on Cloudflare, a Worker secret of the key's name. The Worker hands
//!     [`crate::config_vars::FIRST_ADMIN_KEYS`] on as request config
//!     (`builder::request_path::add_request_config`), which lands on the
//!     request's boot map and not in the snapshot an isolate keeps.
//!
//!   It costs every cold isolate one read of `user_roles`
//!   ([`user_roles::admin_exists`], plus the table's column introspection on
//!   a cold schema cache) for as long as the credential stays configured.
//!   While the site has no administrator it costs, on top of that, the token
//!   row's `INSERT … ON CONFLICT DO NOTHING`, or the lookup of an address
//!   that somebody else has. The next deploy takes a stored secret out
//!   ([`crate::builder::DeployBootHooks`]); a Worker's own goes with
//!   `wrangler secret delete`.
//!
//! An email alone is not such a credential, and neither is a token that is
//! too short. While the site has no administrator each is a misconfiguration
//! that [`run`] names, and every provisioning build reports it. The email is
//! also the normal leftover afterwards (it may stay set, and the dev sandbox
//! reads it), so it must not cost a cold isolate anything.
//!
//! A Cloudflare cold isolate with no such credential configured asks nothing
//! about administrators. "Has the bootstrap happened" is not stamped
//! anywhere: the `admin` grant is the fact, and a stamp written from the
//! request path would bump the fleet's config version.
//!
//! The token step installs a token once, on the first `Init` that sees it
//! while the site has no administrator, and every later one finds that row
//! and leaves it alone ([`bootstrap_tokens::insert_if_absent`]). The token
//! stays redeemable for 24 hours from that first install, however often the
//! runtime is rebuilt; a token that expired unredeemed stays expired, and the
//! operator configures a different one. A provisioning build looks for that and
//! logs it. Cloudflare's request path logs what is true of either, so that no
//! cold isolate pays for the lookup.
//!
//! Configuring a different token installs a row of its own and leaves the
//! earlier one: an isolate still on the old config during a rollout would
//! otherwise delete the new row and re-install its own. Whichever token is
//! redeemed first creates the administrator and takes every other live one
//! with it ([`bootstrap_tokens::take_all_live`]), and the redemption refuses
//! a token once there is an administrator.

use std::{collections::HashMap, sync::Arc};

use serde::{Deserialize, Serialize};
use wafer_core::{
    clients::crypto,
    interfaces::{config::service::ConfigService, database::service::DatabaseService},
};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::{
    config::{
        check_bootstrap_admin_token, AuthConfig, BOOTSTRAP_ADMIN_EMAIL_KEY,
        BOOTSTRAP_ADMIN_PASSWORD_KEY, BOOTSTRAP_ADMIN_TOKEN_HOURS, BOOTSTRAP_ADMIN_TOKEN_KEY,
        BOOTSTRAP_ADMIN_TOKEN_MIN_LEN,
    },
    repo::{bootstrap_tokens, local_credentials, users},
    service::hash_token,
};
use crate::{
    config_vars::FIRST_ADMIN_KEYS,
    migration_helper::{self, MigrationOutcome},
    // audit-allow: `why_no_administrator` runs outside every block, in the deploy funnel, over the platform database itself
    platform_state::{user_roles, variables},
};

/// What the configuration gives a site its first administrator with: what
/// [`run`] acts on, and what [`why_no_administrator`] explains.
enum Configured<'a> {
    /// An address and a password, which go before a token.
    Login {
        email: &'a str,
        password: &'a str,
    },
    Token(&'a str),
    /// A token its rule refuses, and why.
    RefusedToken(String),
    AddressAlone,
    PasswordAlone,
    Nothing,
}

impl<'a> Configured<'a> {
    fn of(cfg: &'a AuthConfig) -> Self {
        match (
            cfg.bootstrap_admin_email.as_deref(),
            cfg.bootstrap_admin_password.as_deref(),
            cfg.bootstrap_admin_token.as_deref(),
        ) {
            (Some(email), Some(password), _) => Self::Login { email, password },
            (_, _, Some(token)) => match check_bootstrap_admin_token(token) {
                Ok(()) => Self::Token(token),
                Err(why) => Self::RefusedToken(why),
            },
            (Some(_), None, None) => Self::AddressAlone,
            (None, Some(_), None) => Self::PasswordAlone,
            (None, None, None) => Self::Nothing,
        }
    }
}

/// Why a site that started has no administrator. A deploy reports it
/// ([`crate::builder::BootReport::no_administrator`]) and the CLI says what to
/// do about it: a reason, never a configured value.
///
/// A CLI cannot read a reason it does not know, so a new one takes a new
/// [`crate::builder::DEPLOY_RESPONSE_SCHEMA_VERSION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoAdministrator {
    /// None of the settings has a value.
    NothingSet,
    /// There is an address, and its password has no value.
    PasswordMissing,
    /// There is a password, and its address has no value.
    AddressMissing,
    /// The address belongs to an account.
    AddressTaken,
    /// The address belongs to an account, and it is the one stored in the
    /// settings, which goes before the one the deployment has.
    StoredAddressTaken,
    /// The token is too short to be used.
    TokenTooShort,
    /// The token can be entered, or its hours have passed.
    TokenNotEntered,
}

/// Why the site over `db` has no administrator after a start in which every
/// `Init` succeeded, or `None` when it has one. `config` is what the
/// deployment itself configures; a stored setting goes before it, as in
/// `CONFIG_GET`'s read order.
pub(crate) async fn why_no_administrator(
    db: &Arc<dyn DatabaseService>,
    config: &dyn ConfigService,
) -> Result<Option<NoAdministrator>, String> {
    if user_roles::admin_exists_via_service(db)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    let stored: HashMap<String, String> = variables::read_unfiltered(db)
        .await
        .map_err(|e| e.to_string())?
        .rows
        .into_iter()
        .filter(|row| !row.value.is_empty() && FIRST_ADMIN_KEYS.contains(&row.key.as_str()))
        .map(|row| (row.key, row.value))
        .collect();
    let address_is_stored = stored.contains_key(BOOTSTRAP_ADMIN_EMAIL_KEY);
    let mut settings: HashMap<String, String> = FIRST_ADMIN_KEYS
        .iter()
        .filter_map(|key| Some(((*key).to_string(), config.get(key)?)))
        .collect();
    settings.extend(stored);
    Ok(Some(
        match Configured::of(&AuthConfig::from_map(&settings)) {
            // `run` creates the administrator with these unless the address has an
            // account, and fails the `Init` when it cannot.
            Configured::Login { .. } if address_is_stored => NoAdministrator::StoredAddressTaken,
            Configured::Login { .. } => NoAdministrator::AddressTaken,
            Configured::Token(_) => NoAdministrator::TokenNotEntered,
            Configured::RefusedToken(_) => NoAdministrator::TokenTooShort,
            Configured::AddressAlone => NoAdministrator::PasswordMissing,
            Configured::PasswordAlone => NoAdministrator::AddressMissing,
            Configured::Nothing => NoAdministrator::NothingSet,
        },
    ))
}

/// Whether auth's `Init` runs [`run`] at all: on a provisioning build or an
/// `Init` whose migrations ran now (`migration_helper::provisions`), or
/// whenever a credential that can create the first admin is configured
/// (module docs, "When it runs").
pub fn should_run(ctx: &dyn Context, outcome: MigrationOutcome, cfg: &AuthConfig) -> bool {
    migration_helper::provisions(ctx, outcome) || cfg.can_bootstrap_an_admin()
}

/// Run the bootstrap step. Idempotent: returns `Ok(())` without side-effects
/// when the site has an administrator, which it asks with one read
/// ([`user_roles::admin_exists`]).
pub async fn run(ctx: &dyn Context, cfg: &AuthConfig) -> Result<(), WaferError> {
    if user_roles::admin_exists(ctx)
        .await
        .map_err(bootstrap_failed)?
    {
        tracing::debug!("auth: bootstrap skipped, the site has an administrator");
        return Ok(());
    }

    match Configured::of(cfg) {
        Configured::Login { email, password } => {
            create_configured_admin(ctx, email, password).await?;
        }
        Configured::RefusedToken(why) => {
            tracing::error!(
                "auth: the site has no administrator. {BOOTSTRAP_ADMIN_TOKEN_KEY} {why}, so it is \
                 not used. Set another one, which the next start reads"
            );
        }
        Configured::Token(token) => {
            if bootstrap_with_token(ctx, token).await? {
                tracing::info!(
                    "auth: the site has no administrator. Whoever enters the value of \
                     {BOOTSTRAP_ADMIN_TOKEN_KEY} at /b/auth/bootstrap within \
                     {BOOTSTRAP_ADMIN_TOKEN_HOURS} hours of the start that first read it becomes \
                     the administrator. After those hours, set another value"
                );
            } else {
                tracing::info!(
                    "auth: the site has no administrator. The value of \
                     {BOOTSTRAP_ADMIN_TOKEN_KEY} was read more than {BOOTSTRAP_ADMIN_TOKEN_HOURS} \
                     hours ago and can no longer be entered. Set another random text of at least \
                     {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters, which the next start reads"
                );
            }
        }
        Configured::AddressAlone => {
            tracing::error!(
                "auth: the site has no administrator. {BOOTSTRAP_ADMIN_EMAIL_KEY} alone creates \
                 none. Set {BOOTSTRAP_ADMIN_PASSWORD_KEY} too, and the next start creates it; or \
                 set {BOOTSTRAP_ADMIN_TOKEN_KEY} to a random text of at least \
                 {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters, and whoever enters it at \
                 /b/auth/bootstrap within {BOOTSTRAP_ADMIN_TOKEN_HOURS} hours becomes the \
                 administrator"
            );
        }
        Configured::PasswordAlone | Configured::Nothing => {
            tracing::info!(
                "auth: the site has no administrator. To get one, set \
                 {BOOTSTRAP_ADMIN_TOKEN_KEY} to a random text of at least \
                 {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters: the next start reads it, and \
                 whoever enters it at /b/auth/bootstrap within {BOOTSTRAP_ADMIN_TOKEN_HOURS} \
                 hours becomes the administrator"
            );
        }
    }
    Ok(())
}

/// Create the configured admin, unless `email` belongs to an account.
///
/// The first administrator is always a new account: whoever has the address
/// already keeps the role they have, and one logged error names the address
/// for the operator to change. The lookup comes before the hash, so that a
/// start which creates nobody does not pay for one.
///
/// Two starts at once over one database (two Cloudflare isolates, two native
/// processes) both get here. The second one meets the account the first one
/// created, at the lookup or at the insert, and there is nothing to report:
/// the site has its administrator.
async fn create_configured_admin(
    ctx: &dyn Context,
    email: &str,
    password: &str,
) -> Result<(), WaferError> {
    let email = users::normalize_email(email);
    let account = users::find_by_email(ctx, &email)
        .await
        .map_err(bootstrap_failed)?;
    if account.is_none() {
        match bootstrap_with_email_password(ctx, &email, password).await {
            Ok(()) => {
                tracing::info!("auth: bootstrapped admin user: {email}");
                return Ok(());
            }
            // The address got its account since the lookup.
            Err(e) if e.code == ErrorCode::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    if user_roles::admin_exists(ctx)
        .await
        .map_err(bootstrap_failed)?
    {
        tracing::debug!("auth: another start created the bootstrap admin");
    } else {
        tracing::error!(
            "auth: {email}, the address in {BOOTSTRAP_ADMIN_EMAIL_KEY}, belongs to an existing \
             account, so the site still has no administrator; choose another address, or take \
             {BOOTSTRAP_ADMIN_PASSWORD_KEY} out and set {BOOTSTRAP_ADMIN_TOKEN_KEY}"
        );
    }
    Ok(())
}

pub(crate) async fn bootstrap_with_email_password(
    ctx: &dyn Context,
    email: &str,
    password: &str,
) -> Result<(), WaferError> {
    let hash = crypto::hash(ctx, password).await?;
    create_admin(ctx, email, &hash).await
}

/// Create the verified admin account `email` whose password hashes to
/// `password_hash`: the account, its credential and its address proof
/// (`proof::BOOTSTRAP`) in one write; `AlreadyExists` when an account has the
/// address. The redemption route (`auth_ui::api::bootstrap`) hashes first
/// itself, so a crypto outage is answered before the single-use token is
/// spent.
pub(crate) async fn create_admin(
    ctx: &dyn Context,
    email: &str,
    password_hash: &str,
) -> Result<(), WaferError> {
    // Stored as signup stores it. `BOOTSTRAP_ADMIN_EMAIL` is whatever the
    // operator typed, and a mixed-case row is one no login finds (they look
    // the normalized address up) and one signup does not see as taken.
    let email = users::normalize_email(email);

    // The account, its `admin` grant, its password and its proof in one
    // atomic write. As separate writes, a failure between them would leave an
    // admin with no password, which ends the bootstrap (`run` asks for an
    // administrator), or an account that is no admin and holds the address
    // the next start needs. The grant is an ordinary `user_roles` row, so
    // another admin can remove it through IAM like any other.
    //
    // A bootstrapped admin is inherently trusted: the operator chose this
    // address in config, or the holder of the operator's single-use token
    // typed it. So it is verified on creation (without that,
    // /b/userportal/security would show them unverified on first login), and
    // its address counts as proven, naming the act (`proof::BOOTSTRAP`). The
    // proof is what lets the admin later sign in with a provider that asserts
    // this address: the OAuth callback adopts only a proven account. A
    // provider that does not assert it is still refused there.
    users::insert_with_ops(
        ctx,
        users::NewUser {
            email,
            display_name: "Admin".to_string(),
            avatar_url: None,
            email_verified: true,
            verification_token_hash: None,
        },
        users::InitialRole::Admin,
        |id| {
            vec![
                local_credentials::create_op(id, password_hash, false),
                users::record_email_proof_op(id, users::proof::BOOTSTRAP),
            ]
        },
    )
    .await
    .map_err(bootstrap_failed)?;
    Ok(())
}

/// Install `token` for [`BOOTSTRAP_ADMIN_TOKEN_HOURS`] from now, unless it is
/// installed already. `false` for one that was installed and has expired, which
/// only a provisioning build looks up (module docs).
async fn bootstrap_with_token(ctx: &dyn Context, token: &str) -> Result<bool, WaferError> {
    let hash = hash_token(token);
    let expires = chrono::Utc::now() + chrono::Duration::hours(BOOTSTRAP_ADMIN_TOKEN_HOURS);
    let expires_iso = expires.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let installed = bootstrap_tokens::insert_if_absent(ctx, &hash, &expires_iso)
        .await
        .map_err(bootstrap_failed)?;
    if installed || !migration_helper::is_provisioning_build(ctx) {
        return Ok(true);
    }
    bootstrap_tokens::is_valid(ctx, &hash)
        .await
        .map_err(bootstrap_failed)
}

/// `error` prefixed with this step, keeping its code: a WRAP denial on the
/// redemption route (`auth_ui::api::bootstrap`) is a 403 there, not a 500.
fn bootstrap_failed(error: WaferError) -> WaferError {
    crate::blocks::errors::db_failed("auth bootstrap", error)
}

#[cfg(test)]
mod tests {
    use wafer_core::interfaces::auth::service::AuthService as _;

    use super::*;
    use crate::{
        blocks::auth::{
            repo::{
                self, local_credentials,
                test_faults::{drop_trigger, fail_inserts_into, fail_updates_of},
            },
            service::AuthServiceImpl,
        },
        platform_state::user_roles,
        test_support::{
            bootstrap_token, seed_user, AfterDbOpContext, CapturedEvents, FailingDbOpContext,
            TestContext,
        },
    };

    /// A site in auth's own frame, whose next `Init` is a server's start, with
    /// `settings` configured.
    async fn site(settings: &[(&str, &str)]) -> TestContext {
        let mut ctx = TestContext::with_auth_and_crypto()
            .await
            .running_as(crate::blocks::auth::AUTH_BLOCK_ID);
        ctx.set_config(migration_helper::RUN_MIGRATIONS_KEY, "1");
        for (key, value) in settings {
            ctx.set_config(key, value);
        }
        ctx
    }

    /// The lines logged at ERROR so far, each with its fields.
    fn error_lines(events: &CapturedEvents) -> Vec<String> {
        events
            .events()
            .iter()
            .filter(|event| event.level == tracing::Level::ERROR)
            .map(|event| format!("{:?}", event.fields))
            .collect()
    }

    /// A deploy tells why there is no administrator, from the same settings the
    /// start used: a stored one goes before the deployment's, and an empty one
    /// is none.
    #[tokio::test]
    async fn a_deploy_knows_why_there_is_no_administrator() {
        const EMAIL: (&str, &str) = (BOOTSTRAP_ADMIN_EMAIL_KEY, "root@x.test");
        const PASSWORD: (&str, &str) = (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery");
        const NO_EMAIL: (&str, &str) = (BOOTSTRAP_ADMIN_EMAIL_KEY, "");
        const NO_PASSWORD: (&str, &str) = (BOOTSTRAP_ADMIN_PASSWORD_KEY, "");
        const SHORT: (&str, &str) = (BOOTSTRAP_ADMIN_TOKEN_KEY, "short");
        let long = "a".repeat(BOOTSTRAP_ADMIN_TOKEN_MIN_LEN);
        let token = (BOOTSTRAP_ADMIN_TOKEN_KEY, long.as_str());

        for (stored, configured, why) in [
            (vec![], vec![], NoAdministrator::NothingSet),
            (vec![], vec![EMAIL], NoAdministrator::PasswordMissing),
            (
                vec![],
                vec![EMAIL, NO_PASSWORD],
                NoAdministrator::PasswordMissing,
            ),
            (vec![EMAIL], vec![], NoAdministrator::PasswordMissing),
            (vec![], vec![PASSWORD], NoAdministrator::AddressMissing),
            (
                vec![],
                vec![NO_EMAIL, PASSWORD],
                NoAdministrator::AddressMissing,
            ),
            (vec![], vec![EMAIL, PASSWORD], NoAdministrator::AddressTaken),
            (
                vec![],
                vec![EMAIL, PASSWORD, token],
                NoAdministrator::AddressTaken,
            ),
            (
                vec![NO_EMAIL],
                vec![EMAIL, PASSWORD],
                NoAdministrator::AddressTaken,
            ),
            (
                vec![EMAIL],
                vec![EMAIL, PASSWORD],
                NoAdministrator::StoredAddressTaken,
            ),
            (
                vec![EMAIL],
                vec![PASSWORD],
                NoAdministrator::StoredAddressTaken,
            ),
            (vec![], vec![SHORT], NoAdministrator::TokenTooShort),
            (vec![], vec![token], NoAdministrator::TokenNotEntered),
            (vec![EMAIL], vec![token], NoAdministrator::TokenNotEntered),
        ] {
            let ctx = site(&[]).await;
            let db = ctx.database_service();
            for (key, value) in &stored {
                variables::set(&db, key, value, "", "", None)
                    .await
                    .expect("store a setting");
            }
            let config = wafer_core::service_blocks::config::EnvConfigService::new();
            for (key, value) in &configured {
                config.set(key, value);
            }
            assert_eq!(
                why_no_administrator(&db, &config).await,
                Ok(Some(why)),
                "stored {stored:?}, configured {configured:?}"
            );
            user_roles::grant_admin_via_service(&db).await;
            assert_eq!(why_no_administrator(&db, &config).await, Ok(None));
        }
    }

    /// The roles `user_id` holds.
    async fn roles_of(ctx: &TestContext, user_id: &str) -> Vec<String> {
        user_roles::list_for_user(ctx, user_id)
            .await
            .expect("list grants")
            .into_iter()
            .map(|grant| grant.role)
            .collect()
    }

    /// A first administrator is a new account. When the configured address has
    /// an account already, or gets one while the server starts, that account
    /// stays what it is, the server starts, and one error names the address to
    /// change.
    ///
    /// Names `users::TABLE` only to aim the interleaving.
    #[tokio::test]
    async fn a_configured_address_that_is_taken_is_not_promoted() {
        for taken_before in [true, false] {
            let ctx = site(&[
                (BOOTSTRAP_ADMIN_EMAIL_KEY, " Root@X.test "),
                (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery"),
            ])
            .await;
            let account = ctx.clone();
            let sign_up = async move {
                seed_user("root@x.test").insert(&account).await;
            };
            let events = CapturedEvents::install();

            let started = if taken_before {
                sign_up.await;
                AuthServiceImpl.init(&ctx).await
            } else {
                let after_lookup =
                    AfterDbOpContext::new(ctx.clone(), "database.list", users::TABLE, sign_up);
                AuthServiceImpl.init(&after_lookup).await
            };
            started.unwrap_or_else(|e| panic!("taken before: {taken_before}: {e:?}"));

            let user = users::find_by_email(&ctx, "root@x.test")
                .await
                .expect("lookup")
                .expect("the account");
            assert_eq!(roles_of(&ctx, &user.id).await, ["user"]);
            assert!(!local_credentials::has_password(&ctx, &user.id)
                .await
                .expect("credentials lookup"));
            assert_eq!(users::count(&ctx).await.expect("count"), 1);
            let errors = error_lines(&events);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(
                errors[0].contains("root@x.test") && errors[0].contains("choose another address"),
                "{errors:?}"
            );
        }
    }

    /// Two servers starting at once over one database both see a site without
    /// an administrator, and one of them creates the account. The other one
    /// meets it when it looks the address up, or when it inserts its own, and
    /// starts like the first.
    ///
    /// Names the two tables only to aim the interleaving.
    #[tokio::test]
    async fn losing_the_race_to_create_the_administrator_is_not_an_error() {
        const EMAIL: &str = "root@x.test";
        const PASSWORD: &str = "correct-horse-battery";
        for read in [users::TABLE, user_roles::TABLE] {
            let ctx = site(&[
                (BOOTSTRAP_ADMIN_EMAIL_KEY, EMAIL),
                (BOOTSTRAP_ADMIN_PASSWORD_KEY, PASSWORD),
            ])
            .await;
            let other = ctx.clone();
            let racing = AfterDbOpContext::new(ctx.clone(), "database.list", read, async move {
                bootstrap_with_email_password(&other, EMAIL, PASSWORD)
                    .await
                    .expect("the other server creates the administrator");
            });
            let events = CapturedEvents::install();

            AuthServiceImpl
                .init(&racing)
                .await
                .unwrap_or_else(|e| panic!("after the read of {read}: {e:?}"));

            assert!(racing.fired(), "the start reads {read}");
            assert_eq!(error_lines(&events), [""; 0], "after the read of {read}");
            assert_eq!(users::count(&ctx).await.expect("count"), 1);
        }
    }

    /// What a start says about the administrator that the site does not have.
    async fn hint_at_a_start(ctx: &dyn Context) -> Option<String> {
        let events = CapturedEvents::install();
        AuthServiceImpl.init(ctx).await.expect("the site starts");
        let mut hints = events.events();
        hints.retain(|event| format!("{:?}", event.fields).contains(BOOTSTRAP_ADMIN_TOKEN_KEY));
        assert!(hints.len() < 2, "{hints:?}");
        let hint = hints.pop()?;
        assert_eq!(hint.level, tracing::Level::INFO);
        let hint = &hint.fields["message"];
        assert!(
            hint.starts_with("auth: the site has no administrator. "),
            "{hint}"
        );
        Some(hint.clone())
    }

    /// A site without an administrator says how to get one: which setting, what
    /// to put there, where it is entered and for how long. A site that has one
    /// says nothing of it.
    #[tokio::test]
    async fn a_site_without_an_administrator_says_how_to_get_one() {
        let ctx = site(&[]).await;
        let hint = hint_at_a_start(&ctx).await.expect("the hint");
        for part in [
            format!("at least {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters"),
            "/b/auth/bootstrap".to_string(),
            format!("within {BOOTSTRAP_ADMIN_TOKEN_HOURS} hours"),
        ] {
            assert!(hint.contains(&part), "{hint}");
        }

        create_admin(&ctx, "root@x.test", "not used")
            .await
            .expect("an administrator");
        assert_eq!(hint_at_a_start(&ctx).await, None);
    }

    /// With a token that is set, it says where to enter it and for how long, at
    /// every start. Once that time is over, a start asks for another one.
    ///
    /// The request path of a Worker, which every cold isolate runs, does not
    /// look which of the two it is.
    #[tokio::test]
    async fn a_site_says_for_how_long_its_token_is_good() {
        let token = bootstrap_token("how-long");
        let settings = [(BOOTSTRAP_ADMIN_TOKEN_KEY, token.as_str())];

        let ctx = site(&settings).await;
        let good = hint_at_a_start(&ctx).await.expect("the hint");
        for part in [
            "/b/auth/bootstrap".to_string(),
            format!("within {BOOTSTRAP_ADMIN_TOKEN_HOURS} hours of the start that first read it"),
        ] {
            assert!(good.contains(&part), "{good}");
        }
        assert!(!good.contains(&token), "never the token itself: {good}");
        assert_eq!(hint_at_a_start(&ctx).await.as_ref(), Some(&good));

        let mut ctx = site(&settings).await;
        let an_hour_ago = repo::iso(chrono::Utc::now() - chrono::Duration::hours(1));
        bootstrap_tokens::insert_if_absent(&ctx, &hash_token(&token), &an_hour_ago)
            .await
            .expect("a start that read it long ago");
        let over = hint_at_a_start(&ctx).await.expect("the hint");
        for part in [
            "can no longer be entered".to_string(),
            format!("at least {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters"),
        ] {
            assert!(over.contains(&part), "{over}");
        }

        ctx.unset_config(migration_helper::RUN_MIGRATIONS_KEY);
        let request_path =
            FailingDbOpContext::new(ctx, vec![("database.list", bootstrap_tokens::TABLE)]);
        assert_eq!(hint_at_a_start(&request_path).await, Some(good));
    }

    /// What `Init` says about a setting that creates nobody. The site starts,
    /// without an account and with one, and says the same one thing. With an
    /// administrator there is nothing to say.
    async fn said_about(key: &str, value: &str) -> String {
        let ctx = site(&[(key, value)]).await;
        let mut said = Vec::new();
        for accounts in [0_u64, 1] {
            if accounts == 1 {
                seed_user("someone@x.test").insert(&ctx).await;
            }
            let events = CapturedEvents::install();
            AuthServiceImpl.init(&ctx).await.expect("the site starts");
            said.extend(error_lines(&events));
            assert_eq!(said.len() as u64, accounts + 1, "{said:?}");
            assert_eq!(users::count(&ctx).await.expect("count"), accounts);
            assert!(!user_roles::admin_exists(&ctx).await.expect("grants"));
            assert!(!bootstrap_tokens::is_valid(&ctx, &hash_token(value))
                .await
                .expect("token lookup"));
        }
        assert_eq!(said[0], said[1]);

        create_admin(&ctx, "admin@x.test", "not used")
            .await
            .expect("an administrator");
        let events = CapturedEvents::install();
        AuthServiceImpl.init(&ctx).await.expect("the site starts");
        assert_eq!(error_lines(&events), [""; 0]);
        assert_eq!(users::count(&ctx).await.expect("count"), 2);
        said.remove(0)
    }

    #[tokio::test]
    async fn an_email_alone_starts_and_says_what_is_missing() {
        let said = said_about(BOOTSTRAP_ADMIN_EMAIL_KEY, "root@x.test").await;
        for key in [
            BOOTSTRAP_ADMIN_EMAIL_KEY,
            BOOTSTRAP_ADMIN_PASSWORD_KEY,
            BOOTSTRAP_ADMIN_TOKEN_KEY,
        ] {
            assert!(said.contains(key), "names {key}: {said}");
        }
    }

    /// A value from the environment reaches `Init` past the routes that check
    /// what they store, so `Init` asks the setting's own rule.
    #[tokio::test]
    async fn a_token_that_is_too_short_is_not_installed() {
        let short = &bootstrap_token("short")[1..];
        let said = said_about(BOOTSTRAP_ADMIN_TOKEN_KEY, short).await;
        assert!(said.contains(BOOTSTRAP_ADMIN_TOKEN_KEY), "{said}");
        assert!(
            said.contains(&format!(
                "at least {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters"
            )),
            "{said}"
        );
        assert!(!said.contains(short), "never the token itself: {said}");
    }

    /// The admin and its password are one write. As two, a failure between
    /// them would leave an admin with no password — and `run` bootstraps only
    /// a site without an administrator, so no later boot could repair it.
    #[tokio::test]
    async fn a_failed_password_write_leaves_the_table_empty_for_the_next_boot() {
        let ctx = TestContext::with_auth_and_crypto().await;
        let trigger = fail_inserts_into(&ctx, local_credentials::TABLE).await;

        bootstrap_with_email_password(&ctx, "admin@example.com", "correct-horse-battery")
            .await
            .expect_err("the password write fails");
        assert_eq!(
            users::count(&ctx).await.expect("count users"),
            0,
            "no admin row may outlive its failed password write"
        );

        drop_trigger(&ctx, &trigger).await;
        bootstrap_with_email_password(&ctx, "admin@example.com", "correct-horse-battery")
            .await
            .expect("the next attempt bootstraps");
        let admin = users::find_by_email(&ctx, "admin@example.com")
            .await
            .expect("lookup")
            .expect("the admin exists");
        assert!(
            local_credentials::has_password(&ctx, &admin.id)
                .await
                .expect("credentials lookup"),
            "and it has its password"
        );
    }

    /// The address proof is part of the same write: a bootstrapped admin
    /// without it could never be adopted by an OAuth provider that asserts
    /// its address, and since `run` bootstraps only a site without an
    /// administrator, no later boot would add it. The proof is the batch's
    /// last statement, an update of the row the first one created, so failing
    /// it must undo the account and its password too.
    #[tokio::test]
    async fn a_failed_proof_write_leaves_the_table_empty_for_the_next_boot() {
        let ctx = TestContext::with_auth_and_crypto().await;
        let trigger = fail_updates_of(&ctx, users::TABLE).await;

        bootstrap_with_email_password(&ctx, "admin@example.com", "correct-horse-battery")
            .await
            .expect_err("the proof write fails");
        assert_eq!(
            users::count(&ctx).await.expect("count users"),
            0,
            "no admin row may outlive its failed proof write"
        );

        drop_trigger(&ctx, &trigger).await;
        bootstrap_with_email_password(&ctx, "admin@example.com", "correct-horse-battery")
            .await
            .expect("the next attempt bootstraps");
        let admin = users::find_by_email(&ctx, "admin@example.com")
            .await
            .expect("lookup")
            .expect("the admin exists");
        assert_eq!(
            admin.email_verified_by.as_deref(),
            Some(users::proof::BOOTSTRAP),
            "and its address is proven by the bootstrap"
        );
        assert!(
            local_credentials::has_password(&ctx, &admin.id)
                .await
                .expect("credentials lookup"),
            "and it has its password"
        );
    }

    /// `BOOTSTRAP_ADMIN_EMAIL` as the operator typed it, mixed case and
    /// padded: the admin is stored under the normalized address, so the
    /// login (which normalizes what it is given) finds it and signup sees
    /// the address as taken.
    #[tokio::test]
    async fn a_mixed_case_bootstrap_address_is_stored_normalized() {
        let ctx = TestContext::with_auth_and_crypto().await;
        bootstrap_with_email_password(&ctx, " Admin@Example.COM ", "correct-horse-battery")
            .await
            .expect("bootstrap");

        assert!(
            users::find_by_email(&ctx, "admin@example.com")
                .await
                .expect("lookup")
                .is_some(),
            "the admin is stored under the normalized address"
        );
        let login = serde_json::json!({
            "email": "Admin@Example.COM",
            "password": "correct-horse-battery",
        });
        let signed_in = crate::test_support::output_json(
            crate::blocks::auth_ui::api::login::handle(
                &ctx,
                &crate::test_support::json_post_msg("/b/auth/api/login"),
                wafer_run::InputStream::from_bytes(serde_json::to_vec(&login).expect("body")),
            )
            .await,
        )
        .await;
        assert!(
            signed_in["access_token"].is_string(),
            "the bootstrapped admin can sign in: {signed_in}"
        );
    }
}
