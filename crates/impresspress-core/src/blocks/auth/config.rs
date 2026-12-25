//! Config vars and runtime config struct for the `wafer-run/auth` block.
//!
//! Two complementary surfaces:
//!
//! - [`auth_config_vars`] declares the `ConfigVar`s the block contributes to
//!   `BlockInfo::config_keys`, so the admin UI and validator see them. These
//!   are appended to the existing (legacy JWT-based) vars in `mod.rs`.
//! - [`AuthConfig`] is the runtime view — populated from `wafer-run/config` at
//!   `Init` time (or from a `HashMap` in tests via [`AuthConfig::from_env_for_test`]).
//!   Downstream handlers consume it without re-reading config on every call.
//!
//! Naming follows CLAUDE.md's three-tier convention:
//! - `WAFER_RUN_SHARED__AUTH__*` — shared auth config, admin-writable.

use std::collections::HashMap;

use wafer_block_crypto::primitives::MIN_JWT_SECRET_LEN;
use wafer_core::clients::config as config_client;
use wafer_run::{context::Context, ConfigVar, InputType};

use crate::crypto::JwtSecret;

/// `WAFER_RUN_SHARED__AUTH__SESSION_LIFETIME_DAYS` — how many days a login
/// stays valid before the user has to sign in again.
///
/// [B12] The single source for the refresh-token TTL. The refresh token's
/// `exp`, its row's `expires_at` and the session row's `expires_at` are all
/// derived from this one value ([`super::helpers::SessionLifetime`]), so the
/// device list cannot say a session lives longer than the token that keeps it
/// alive. It used to govern only the session row, while the refresh token
/// carried a separate 7-day constant — which is why the list showed devices as
/// live for 30 days that had in fact been signed out for 23.
pub const SESSION_LIFETIME_DAYS_KEY: &str = "WAFER_RUN_SHARED__AUTH__SESSION_LIFETIME_DAYS";

/// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL` — email of the first
/// admin, a new account created together with
/// [`BOOTSTRAP_ADMIN_PASSWORD_KEY`].
///
/// Provisioning reads it while the site has no administrator
/// (`auth::bootstrap::run`); set alone, a site without any account refuses to
/// start. No sign-in reads it, so it grants nothing afterwards and may be
/// cleared. The dev sandbox's one-click entry (`dev::enter`) still reads it
/// to sign in to the seeded account, and offers the login page when it is
/// cleared.
pub const BOOTSTRAP_ADMIN_EMAIL_KEY: &str = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL";

/// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD` — password for the
/// bootstrap admin. Paired with the email key. Never stored
/// ([`crate::config_vars::is_first_admin_secret`]).
pub const BOOTSTRAP_ADMIN_PASSWORD_KEY: &str = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD";

/// `WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN` — one-time token used when
/// no email/password is provided. Never stored itself
/// ([`crate::config_vars::is_first_admin_secret`]); its hash is, in
/// `bootstrap_tokens`;
/// the holder redeems it at `/b/auth/bootstrap` to create the first admin,
/// and it is no credential anywhere else.
pub const BOOTSTRAP_ADMIN_TOKEN_KEY: &str = "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN";

/// The fewest characters a [`BOOTSTRAP_ADMIN_TOKEN_KEY`] value may have
/// ([`check_bootstrap_admin_token`]). Every text a site shows and every test
/// takes the number from here; `README.md` and `RELEASE.md` write it out.
pub const BOOTSTRAP_ADMIN_TOKEN_MIN_LEN: usize = 32;

/// For how many hours a [`BOOTSTRAP_ADMIN_TOKEN_KEY`] value can be redeemed,
/// from the start that first read it. The texts a site shows take the number
/// from here; the documentation writes it out.
pub const BOOTSTRAP_ADMIN_TOKEN_HOURS: i64 = 24;

/// `WAFER_RUN_SHARED__AUTH__PASSWORD_MIN_LENGTH` — minimum password length
/// enforced at signup. Existing accounts are not re-validated.
pub const PASSWORD_MIN_LENGTH_KEY: &str = "WAFER_RUN_SHARED__AUTH__PASSWORD_MIN_LENGTH";

/// `WAFER_RUN__AUTH__ACCESS_TOKEN_LIFETIME_SECS` — how many seconds a freshly
/// issued JWT access token stays valid (SEC-042). 30 min default keeps the
/// post-logout exposure window short while remaining forgiving enough that
/// regular use never hits the natural-expiry path on every request.
pub const ACCESS_TOKEN_LIFETIME_SECS_KEY: &str = "WAFER_RUN__AUTH__ACCESS_TOKEN_LIFETIME_SECS";

/// `WAFER_RUN__AUTH__REQUIRE_VERIFICATION` — when `true`, users must verify
/// their email before they can log in. Read by login/signup/refresh and by
/// the OAuth callback, which counts a provider's own verified-email assertion
/// (`auth_ui::oauth::spec::EmailAssertion`) as the verification.
pub const REQUIRE_VERIFICATION_KEY: &str = "WAFER_RUN__AUTH__REQUIRE_VERIFICATION";

/// `WAFER_RUN__AUTH__ALLOWED_EMAIL_DOMAINS` — comma-separated allowlist of
/// signup email domains. Empty (the default) allows any domain.
pub const ALLOWED_EMAIL_DOMAINS_KEY: &str = "WAFER_RUN__AUTH__ALLOWED_EMAIL_DOMAINS";

/// Default session lifetime when the config var is unset.
///
/// [B12] Seven days, not the previous thirty: this value is now the refresh
/// TTL, and the refresh TTL was a hardcoded 604 800 seconds. Seven days keeps
/// how long a login actually lasts exactly what it was; raising it is a
/// product decision, and it is now one setting rather than two.
pub const SESSION_LIFETIME_DAYS_DEFAULT: u32 = 7;

/// Largest value [`SESSION_LIFETIME_DAYS_KEY`] may hold: ten years.
///
/// The lifetime is added to the current time twice per login — the refresh
/// JWT's `exp` and the refresh and session rows' `expires_at` — and a `u32`
/// of days reaches past the last date `chrono` can represent, where that
/// addition has no answer. Ten years is far beyond any login a deployment
/// means to grant and far below that edge. Every write surface refuses a
/// value past it and both boot seeders skip one from the environment (see
/// [`config_value_rules`]); [`parse_session_lifetime_days`] refuses one
/// already stored.
pub const SESSION_LIFETIME_DAYS_MAX: u32 = 3_650;

/// Default value for [`PASSWORD_MIN_LENGTH_KEY`].
pub const PASSWORD_MIN_LENGTH_DEFAULT: u32 = 8;

/// Default access-token lifetime in seconds (30 min). Reduced from the
/// previous hardcoded 24h to limit the SEC-042 exposure window when a JWT
/// is stolen or a user logs out before the natural expiry.
pub const ACCESS_TOKEN_LIFETIME_SECS_DEFAULT: u64 = 1800;

/// Hard upper bound on [`ACCESS_TOKEN_LIFETIME_SECS_KEY`], enforced by
/// [`super::helpers::access_token_lifetime_secs`] regardless of what an
/// admin configures (P2c: CODE_REVIEW_2026-07-16, "Access JWTs outlive
/// account and role changes"). `auth_version` (see `super::current_auth_version`)
/// is the primary fix for stale-JWT exposure — it invalidates an
/// already-issued token on the next request after a bump, bounded only by
/// the short verify-side cache TTL — but it's still one mechanism, checked
/// on one code path. This cap is the belt-and-suspenders backstop: even if
/// `auth_version` were ever bypassed or buggy for some request path, an
/// admin cannot configure a token that stays valid indefinitely by raw
/// expiry alone. 24h matches the pre-SEC-042 default, so existing "long
/// session" deployments aren't silently clamped tighter than they were
/// before that hardening landed.
pub const ACCESS_TOKEN_LIFETIME_SECS_MAX: u64 = 86_400;

/// Config vars contributed by the Plan A2 auth block additions.
///
/// Appended to the existing legacy `config_keys` list; do not duplicate or
/// re-order with the existing vars.
pub fn auth_config_vars() -> Vec<ConfigVar> {
    vec![
        ConfigVar::new(
            SESSION_LIFETIME_DAYS_KEY,
            &format!(
                "Lifetime of a session cookie in days (applied at issuance). A whole number \
                 from 1 to {SESSION_LIFETIME_DAYS_MAX}."
            ),
            &SESSION_LIFETIME_DAYS_DEFAULT.to_string(),
        )
        .name("Session lifetime (days)"),
        ConfigVar::new(
            BOOTSTRAP_ADMIN_EMAIL_KEY,
            "Email of the first admin: a new account, created together with the bootstrap \
             password while the site has no administrator. Used only then; you may clear it \
             afterwards.",
            "",
        )
        .name("Bootstrap admin email")
        .optional(),
        ConfigVar::new(
            BOOTSTRAP_ADMIN_PASSWORD_KEY,
            "Password of the first admin, used together with the bootstrap email. Set it in the \
             environment of a start while the site has no administrator: it is used once and \
             not kept.",
            "",
        )
        .name("Bootstrap admin password")
        .input_type(InputType::Password)
        .optional(),
        ConfigVar::new(
            BOOTSTRAP_ADMIN_TOKEN_KEY,
            &format!(
                "One-time token that creates the first admin at /b/auth/bootstrap. Set it in the \
                 environment of a start while the site has no administrator. At least \
                 {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters; only its sha256 is kept, and it is \
                 redeemable for {BOOTSTRAP_ADMIN_TOKEN_HOURS} hours."
            ),
            "",
        )
        .name("Bootstrap admin token")
        .input_type(InputType::Password)
        .optional(),
        ConfigVar::new(
            PASSWORD_MIN_LENGTH_KEY,
            "Minimum password length enforced at signup. Existing accounts are not re-validated.",
            &PASSWORD_MIN_LENGTH_DEFAULT.to_string(),
        )
        .name("Password minimum length"),
        ConfigVar::new(
            ACCESS_TOKEN_LIFETIME_SECS_KEY,
            "Lifetime of an issued JWT access token in seconds. Shorter values reduce the SEC-042 exposure window when a JWT leaks; longer values reduce refresh churn. Logout, revoking a device and a password change end the in-flight JWT at once by deleting its session, and disable/role changes end it via auth_version. Hard-capped at 86400 (24h) regardless of this value.",
            &ACCESS_TOKEN_LIFETIME_SECS_DEFAULT.to_string(),
        )
        .name("Access token lifetime (seconds)"),
    ]
}

/// Block-scoped (`WAFER_RUN__AUTH__*`) auth-identity config vars that the
/// auth flows read directly via the config client (verification gate + signup
/// domain allowlist). Declared here as [`ConfigVar`] metadata so the auth_ui
/// admin settings page renders them through `ui::settings_form` instead of a
/// hand-maintained tuple table. They are not contributed to a `BlockInfo`
/// because there is no standalone `wafer-run/auth` Block — `auth/` is a
/// library module consumed by `auth_ui` — but they remain ConfigVar-declared
/// in one place (no-hardcoded-lists rule).
pub fn auth_identity_config_vars() -> Vec<ConfigVar> {
    vec![
        ConfigVar::new(
            REQUIRE_VERIFICATION_KEY,
            "Require users to verify their email before they can log in.",
            "false",
        )
        .name("Require email verification")
        .input_type(InputType::Toggle),
        ConfigVar::new(
            ALLOWED_EMAIL_DOMAINS_KEY,
            "Restrict signup to specific email domains (comma-separated, e.g. \"company.com,org.com\"). Leave empty to allow all.",
            "",
        )
        .name("Allowed email domains")
        .input_type(InputType::Text),
    ]
}

/// Parse a [`SESSION_LIFETIME_DAYS_KEY`] value: the single rule the reader
/// (`super::helpers::session_lifetime_days`) and, through
/// [`config_value_rules`], every config write surface and boot seeder share,
/// so a value the admin form accepts is one a login can use.
///
/// Empty means unset and yields [`SESSION_LIFETIME_DAYS_DEFAULT`]. Anything
/// else must be a whole number from 1 to [`SESSION_LIFETIME_DAYS_MAX`]; the
/// `Err` says why it is not.
pub fn parse_session_lifetime_days(raw: &str) -> Result<u32, String> {
    if raw.is_empty() {
        return Ok(SESSION_LIFETIME_DAYS_DEFAULT);
    }
    match raw.parse::<u32>() {
        Ok(days) if (1..=SESSION_LIFETIME_DAYS_MAX).contains(&days) => Ok(days),
        _ => Err(format!(
            "must be a whole number of days from 1 to {SESSION_LIFETIME_DAYS_MAX}"
        )),
    }
}

/// The token secret's rule: a stored value is one the next start can use, as
/// [`JwtSecret::new`] decides. The text gives the shortest length and never
/// the value.
fn check_jwt_secret(value: &str) -> Result<(), String> {
    JwtSecret::new(value.to_string())
        .map(drop)
        .map_err(|_| format!("must be at least {MIN_JWT_SECRET_LEN} bytes long"))
}

/// The bootstrap token's rule: at least [`BOOTSTRAP_ADMIN_TOKEN_MIN_LEN`]
/// characters, or empty, which means unset. The text gives the shortest length
/// and never the value.
///
/// `auth::bootstrap::run` asks it as well: a value from the environment, a
/// native process's own or what a Worker forwards, reaches it past the routes
/// that write a setting.
pub fn check_bootstrap_admin_token(value: &str) -> Result<(), String> {
    if value.is_empty() || value.chars().count() >= BOOTSTRAP_ADMIN_TOKEN_MIN_LEN {
        return Ok(());
    }
    Err(format!(
        "must be at least {BOOTSTRAP_ADMIN_TOKEN_MIN_LEN} characters long"
    ))
}

/// The value rules the auth block's readers apply
/// ([`crate::config_vars::ConfigValueRule`]).
pub fn config_value_rules() -> Vec<crate::config_vars::ConfigValueRule> {
    use crate::config_vars::ConfigValueRule;
    vec![
        ConfigValueRule::new(SESSION_LIFETIME_DAYS_KEY, |value| {
            parse_session_lifetime_days(value).map(drop)
        }),
        ConfigValueRule::new(super::JWT_SECRET_KEY, check_jwt_secret),
        ConfigValueRule::new(BOOTSTRAP_ADMIN_TOKEN_KEY, check_bootstrap_admin_token),
    ]
}

/// Runtime view of the auth block's config.
///
/// Populated once at `Init` time from `wafer-run/config` or, in tests, from
/// a `HashMap` via [`AuthConfig::from_env_for_test`]. Consuming handlers read
/// from this struct rather than reaching back to the config client per-call.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub bootstrap_admin_email: Option<String>,
    pub bootstrap_admin_password: Option<String>,
    pub bootstrap_admin_token: Option<String>,
}

impl AuthConfig {
    /// Construct from a fully-populated `HashMap`. Missing keys fall back to
    /// declared defaults; empty strings are treated as absent for the optional
    /// bootstrap vars (so shell exports like `FOO=""` do not accidentally
    /// trigger the bootstrap email+password path).
    pub fn from_map(env: &HashMap<String, String>) -> Self {
        Self {
            bootstrap_admin_email: non_empty(env.get(BOOTSTRAP_ADMIN_EMAIL_KEY)),
            bootstrap_admin_password: non_empty(env.get(BOOTSTRAP_ADMIN_PASSWORD_KEY)),
            bootstrap_admin_token: non_empty(env.get(BOOTSTRAP_ADMIN_TOKEN_KEY)),
        }
    }

    /// Whether a credential that can create the first admin is configured:
    /// an email and a password, or a token its rule accepts
    /// ([`check_bootstrap_admin_token`]). A token that is too short cannot,
    /// and an email alone cannot either: both are misconfigurations
    /// `bootstrap::run` names, and the email is the normal leftover once the
    /// site has an administrator.
    pub fn can_bootstrap_an_admin(&self) -> bool {
        (self.bootstrap_admin_email.is_some() && self.bootstrap_admin_password.is_some())
            || self
                .bootstrap_admin_token
                .as_deref()
                .is_some_and(|token| check_bootstrap_admin_token(token).is_ok())
    }

    /// Build an [`AuthConfig`] by reading from the runtime config client.
    ///
    /// Called once at `Init` time from `AuthBlock::lifecycle`. Each key is
    /// fetched with its declared default via `config_client::get_default` so
    /// the behaviour matches the `BlockInfo::config_keys` declarations above;
    /// a failed read fails `Init` rather than booting without the bootstrap
    /// admin the deployment configured.
    pub async fn from_ctx(ctx: &dyn Context) -> Result<Self, wafer_run::WaferError> {
        let mut env = HashMap::new();
        for key in &[
            BOOTSTRAP_ADMIN_EMAIL_KEY,
            BOOTSTRAP_ADMIN_PASSWORD_KEY,
            BOOTSTRAP_ADMIN_TOKEN_KEY,
        ] {
            let val = config_client::get_default(ctx, key, "").await?;
            if !val.is_empty() {
                env.insert(key.to_string(), val);
            }
        }
        Ok(Self::from_map(&env))
    }

    /// Test helper: build an [`AuthConfig`] from a slice of `(key, value)`
    /// pairs. Unlisted keys pick up the declared defaults, matching what the
    /// config client does in production.
    pub fn from_env_for_test(pairs: &[(&str, &str)]) -> Self {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        Self::from_map(&map)
    }
}

fn non_empty<S: AsRef<str>>(s: Option<S>) -> Option<String> {
    s.map(|s| s.as_ref().to_string()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [B12] Seven, not thirty. This var is now the refresh TTL, and the
    /// refresh TTL was a hardcoded 604 800 seconds — so the default that
    /// preserves how long a login lasts is seven days.
    #[test]
    fn session_lifetime_days_defaults_to_seven_when_unset() {
        assert_eq!(parse_session_lifetime_days(""), Ok(7));
        assert_eq!(
            u64::from(SESSION_LIFETIME_DAYS_DEFAULT) * 86_400,
            604_800,
            "the default must reproduce the 604800s the deleted REFRESH_TOKEN_TTL_SECS hardcoded"
        );
    }

    #[test]
    fn session_lifetime_days_parses_int() {
        assert_eq!(parse_session_lifetime_days("14"), Ok(14));
        assert_eq!(
            parse_session_lifetime_days(&SESSION_LIFETIME_DAYS_MAX.to_string()),
            Ok(SESSION_LIFETIME_DAYS_MAX)
        );
    }

    /// Past the cap, zero, and anything that is not a whole number of days
    /// are refused rather than read as the default — the reader and the
    /// write surfaces ask this one function, so none of them may disagree
    /// about what a login can use.
    #[test]
    fn session_lifetime_days_refuses_out_of_range_and_garbage() {
        for raw in ["0", "3651", "100000000", "-1", "7.5", "abc", " 7"] {
            assert!(
                parse_session_lifetime_days(raw).is_err(),
                "{raw:?} must be refused"
            );
        }
    }

    /// The cap has to leave the refresh expiry representable, with room to
    /// spare, or the bound would not be what keeps issuance from overflowing.
    #[test]
    fn session_lifetime_cap_keeps_the_expiry_representable() {
        let max = chrono::TimeDelta::try_days(i64::from(SESSION_LIFETIME_DAYS_MAX))
            .expect("the cap is a valid TimeDelta");
        assert!(chrono::Utc::now().checked_add_signed(max).is_some());
    }

    #[test]
    fn bootstrap_admin_vars_are_captured() {
        let cfg = AuthConfig::from_env_for_test(&[
            (BOOTSTRAP_ADMIN_EMAIL_KEY, "a@b.c"),
            (BOOTSTRAP_ADMIN_PASSWORD_KEY, "pw"),
        ]);
        assert_eq!(cfg.bootstrap_admin_email.as_deref(), Some("a@b.c"));
        assert_eq!(cfg.bootstrap_admin_password.as_deref(), Some("pw"));
        assert!(cfg.bootstrap_admin_token.is_none());
    }

    #[test]
    fn bootstrap_token_only() {
        let cfg = AuthConfig::from_env_for_test(&[(BOOTSTRAP_ADMIN_TOKEN_KEY, "secret")]);
        assert_eq!(cfg.bootstrap_admin_token.as_deref(), Some("secret"));
        assert!(cfg.bootstrap_admin_email.is_none());
    }

    /// Counted in characters, not bytes, and unset is fine. The text says how
    /// long a token has to be and never repeats the one it refuses.
    #[test]
    fn a_bootstrap_token_has_a_shortest_length() {
        assert_eq!(check_bootstrap_admin_token(""), Ok(()));
        for character in ["t", "\u{fc}"] {
            let shortest = character.repeat(BOOTSTRAP_ADMIN_TOKEN_MIN_LEN);
            assert_eq!(check_bootstrap_admin_token(&shortest), Ok(()));

            let short = character.repeat(BOOTSTRAP_ADMIN_TOKEN_MIN_LEN - 1);
            let refusal = check_bootstrap_admin_token(&short).expect_err("one too few");
            assert!(
                refusal.contains(&BOOTSTRAP_ADMIN_TOKEN_MIN_LEN.to_string()),
                "{refusal}"
            );
            assert!(!refusal.contains(&short), "{refusal}");
        }
    }

    /// What makes a Worker's cold isolate run the first-administrator step: a
    /// credential that can create one.
    #[test]
    fn a_credential_that_creates_nobody_cannot_bootstrap_an_admin() {
        let token = "t".repeat(BOOTSTRAP_ADMIN_TOKEN_MIN_LEN);
        let email = (BOOTSTRAP_ADMIN_EMAIL_KEY, "a@b.c");
        let password = (BOOTSTRAP_ADMIN_PASSWORD_KEY, "pw");
        for (pairs, can) in [
            (vec![email, password], true),
            (vec![(BOOTSTRAP_ADMIN_TOKEN_KEY, token.as_str())], true),
            (vec![], false),
            (vec![email], false),
            (vec![password], false),
            (vec![(BOOTSTRAP_ADMIN_TOKEN_KEY, &token[1..])], false),
            (vec![email, (BOOTSTRAP_ADMIN_TOKEN_KEY, &token[1..])], false),
        ] {
            let cfg = AuthConfig::from_env_for_test(&pairs);
            assert_eq!(cfg.can_bootstrap_an_admin(), can, "{cfg:?}");
        }
    }

    #[test]
    fn empty_string_bootstrap_vars_are_treated_as_absent() {
        let cfg = AuthConfig::from_env_for_test(&[
            (BOOTSTRAP_ADMIN_EMAIL_KEY, ""),
            (BOOTSTRAP_ADMIN_PASSWORD_KEY, ""),
            (BOOTSTRAP_ADMIN_TOKEN_KEY, ""),
        ]);
        assert!(cfg.bootstrap_admin_email.is_none());
        assert!(cfg.bootstrap_admin_password.is_none());
        assert!(cfg.bootstrap_admin_token.is_none());
    }

    #[test]
    fn auth_config_vars_declares_all_four_keys() {
        let vars = auth_config_vars();
        let keys: Vec<&str> = vars.iter().map(|v| v.key.as_str()).collect();
        assert!(keys.contains(&SESSION_LIFETIME_DAYS_KEY));
        assert!(keys.contains(&BOOTSTRAP_ADMIN_EMAIL_KEY));
        assert!(keys.contains(&BOOTSTRAP_ADMIN_PASSWORD_KEY));
        assert!(keys.contains(&BOOTSTRAP_ADMIN_TOKEN_KEY));
    }

    #[test]
    fn bootstrap_password_is_marked_secret() {
        let var = auth_config_vars()
            .into_iter()
            .find(|v| v.key == BOOTSTRAP_ADMIN_PASSWORD_KEY)
            .expect("password var declared");
        assert!(var.is_sensitive(), "bootstrap password must be sensitive");
        assert!(var.optional, "bootstrap password must be optional");
    }

    #[test]
    fn bootstrap_token_is_marked_secret_and_optional() {
        let var = auth_config_vars()
            .into_iter()
            .find(|v| v.key == BOOTSTRAP_ADMIN_TOKEN_KEY)
            .expect("token var declared");
        assert!(var.is_sensitive());
        assert!(var.optional);
    }

    /// The declared default the admin UI shows has to be the one the code
    /// falls back to, or an operator reading the settings page would be told
    /// a login lasts four times longer than it does.
    #[test]
    fn session_lifetime_var_has_default_of_seven() {
        let var = auth_config_vars()
            .into_iter()
            .find(|v| v.key == SESSION_LIFETIME_DAYS_KEY)
            .expect("session var declared");
        assert_eq!(var.default, SESSION_LIFETIME_DAYS_DEFAULT.to_string());
        assert_eq!(var.default, "7");
        // Not optional — session lifetime is always needed and always has a default.
        assert!(!var.optional);
    }

    #[test]
    fn auth_config_vars_declares_password_min_length() {
        let vars = auth_config_vars();
        assert!(vars
            .iter()
            .map(|v| v.key.as_str())
            .any(|k| k == PASSWORD_MIN_LENGTH_KEY));
    }

    #[test]
    fn auth_config_vars_does_not_declare_dead_signup_enabled_key() {
        // WAFER_RUN_SHARED__AUTH__SIGNUP_ENABLED was a dead duplicate of the
        // shared WAFER_RUN_SHARED__ALLOW_SIGNUP toggle (opposite default, no
        // reader) and has been removed. The admin UI must not advertise it.
        const RETIRED: &str = "WAFER_RUN_SHARED__AUTH__SIGNUP_ENABLED";
        let vars = auth_config_vars();
        assert!(
            !vars.iter().any(|v| v.key == RETIRED),
            "dead SIGNUP_ENABLED var must not be advertised"
        );
    }

    #[test]
    fn password_min_length_var_defaults_to_eight() {
        let var = auth_config_vars()
            .into_iter()
            .find(|v| v.key == PASSWORD_MIN_LENGTH_KEY)
            .expect("password_min_length declared");
        assert_eq!(var.default, "8");
    }
}
