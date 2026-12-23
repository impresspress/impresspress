//! Configuration and fail-closed public-submission readiness.

use serde::Serialize;
use wafer_core::clients::config;
use wafer_run::{context::Context, ConfigVar, InputType, Message};

use super::repo;

/// The block name the router gates.
const BLOCK_NAME: &str = "impresspress/tickets";

/// What every one of the block's keys starts with: the Variables page search
/// that lists them.
pub const KEY_PREFIX: &str = "IMPRESSPRESS__TICKETS__";
pub const PUBLIC_ENABLED: &str = "IMPRESSPRESS__TICKETS__PUBLIC_SUBMISSIONS_ENABLED";
pub const BACK_URL: &str = "IMPRESSPRESS__TICKETS__PUBLIC_BACK_URL";
pub const SUPPORT_EMAIL: &str = "IMPRESSPRESS__TICKETS__SUPPORT_EMAIL";
pub const TURNSTILE_SITE_KEY: &str = "IMPRESSPRESS__TICKETS__TURNSTILE_SITE_KEY";
pub const TURNSTILE_SECRET_KEY: &str = "IMPRESSPRESS__TICKETS__TURNSTILE_SECRET_KEY";
pub const IDENTITY_SECRET: &str = "IMPRESSPRESS__TICKETS__IDENTITY_SECRET";
pub const IDENTITY_MAX: &str = "IMPRESSPRESS__TICKETS__IDENTITY_MAX";
pub const IDENTITY_WINDOW: &str = "IMPRESSPRESS__TICKETS__IDENTITY_WINDOW_SECS";
pub const GLOBAL_MAX: &str = "IMPRESSPRESS__TICKETS__GLOBAL_MAX";
pub const GLOBAL_WINDOW: &str = "IMPRESSPRESS__TICKETS__GLOBAL_WINDOW_SECS";
pub const FORM_TTL: &str = "IMPRESSPRESS__TICKETS__FORM_TTL_SECS";
pub const RETENTION_SPAM: &str = "IMPRESSPRESS__TICKETS__RETENTION_SPAM_DAYS";
pub const RETENTION_REJECTED: &str = "IMPRESSPRESS__TICKETS__RETENTION_REJECTED_DAYS";
pub const RETENTION_RESOLVED: &str = "IMPRESSPRESS__TICKETS__RETENTION_RESOLVED_DAYS";

/// The shortest [`IDENTITY_SECRET`] the block accepts, in characters: 32
/// characters of hex are 128 random bits.
pub const IDENTITY_SECRET_MIN_CHARS: usize = 32;

/// [`IDENTITY_SECRET`]'s rule, for every surface that stores it
/// ([`config_value_rules`]) and for [`SecurityReadiness`], which judges the
/// stored value. Empty means unset, which the rule allows and readiness
/// reports.
fn check_identity_secret(value: &str) -> Result<(), String> {
    let chars = value.trim().chars().count();
    if value.is_empty() || chars >= IDENTITY_SECRET_MIN_CHARS {
        Ok(())
    } else {
        Err(format!(
            "must be at least {IDENTITY_SECRET_MIN_CHARS} characters long"
        ))
    }
}

/// The value rules this block's readers apply
/// ([`crate::config_vars::ConfigValueRule`]).
pub fn config_value_rules() -> Vec<crate::config_vars::ConfigValueRule> {
    vec![crate::config_vars::ConfigValueRule {
        key: IDENTITY_SECRET,
        check: check_identity_secret,
    }]
}

pub fn config_vars() -> Vec<ConfigVar> {
    vec![
        ConfigVar::new(
            PUBLIC_ENABLED,
            "Turns on the public report form; it accepts reports only once every readiness check passes",
            "false",
        )
        .name("Public submissions enabled"),
        ConfigVar::new(
            BACK_URL,
            "Where the public form's back link goes; must be a path on this site",
            "/",
        )
        .name("Public back URL")
        .input_type(InputType::Url),
        ConfigVar::new(
            SUPPORT_EMAIL,
            "Contact address shown on the public form as an alternative to submitting a report; leave empty to show none",
            "",
        )
        .name("Support email")
        .optional(),
        ConfigVar::new(
            TURNSTILE_SITE_KEY,
            "The Cloudflare Turnstile site key the public form's bot check uses",
            "",
        )
        .name("Turnstile site key")
        .optional(),
        ConfigVar::new(
            TURNSTILE_SECRET_KEY,
            "The Cloudflare Turnstile secret the server verifies the bot check with",
            "",
        )
        .name("Turnstile secret")
        .input_type(InputType::Password)
        .optional(),
        ConfigVar::new(
            IDENTITY_SECRET,
            &format!(
                "A long random secret, at least {IDENTITY_SECRET_MIN_CHARS} characters, that keys the anonymised reporter identities and form tokens; use a value not used anywhere else"
            ),
            "",
        )
        .name("Identity secret")
        .input_type(InputType::Password)
        .optional(),
        number(
            IDENTITY_MAX,
            "Reports per reporter",
            "How many reports one reporter may send within the reporter window",
            "3",
        ),
        number(
            IDENTITY_WINDOW,
            "Reporter window (seconds)",
            "The period the per-reporter limit counts over",
            "3600",
        ),
        number(
            GLOBAL_MAX,
            "Reports per site window",
            "How many public reports the whole site accepts within the site window",
            "100",
        ),
        number(
            GLOBAL_WINDOW,
            "Site window (seconds)",
            "The period the site-wide limit counts over",
            "3600",
        ),
        number(
            FORM_TTL,
            "Form lifetime (seconds)",
            "How long a loaded public form can still be submitted before it must be reloaded",
            "7200",
        ),
        number(
            RETENTION_SPAM,
            "Spam retention (days)",
            "How long a ticket closed as spam is kept before it is deleted",
            "30",
        ),
        number(
            RETENTION_REJECTED,
            "Rejected and duplicate retention (days)",
            "How long a ticket closed as rejected or duplicate is kept before it is deleted",
            "180",
        ),
        number(
            RETENTION_RESOLVED,
            "Resolved retention (days)",
            "How long a resolved ticket is kept before it is deleted",
            "365",
        ),
    ]
}

fn number(key: &str, name: &str, description: &str, default: &str) -> ConfigVar {
    ConfigVar::new(key, description, default)
        .name(name)
        .input_type(InputType::Number)
}

// Every field is a boolean "is this configured", never a configured value:
// the two secrets behind `turnstile_secret_configured` and
// `identity_secret_configured` are only ever tested for emptiness and length
// here, so this shape cannot carry one. Reaching it needs admin auth in any case — the
// public form renders `reasons` only under `debug_assertions`.
/// Whether protected public reporting can currently accept a submission.
///
/// Public reporting fails closed: every check below must pass, and `reasons`
/// names the ones that did not.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SecurityReadiness {
    /// Whether all of the checks below passed.
    pub ready: bool,
    /// Whether the tickets block itself is enabled.
    pub block_enabled: bool,
    /// Whether the operator has turned public submissions on.
    pub public_enabled: bool,
    /// Whether a Turnstile widget site key is configured.
    pub site_key_configured: bool,
    /// Whether a Turnstile Siteverify secret is configured.
    pub turnstile_secret_configured: bool,
    /// Whether the abuse-digest identity secret is configured and at least 32
    /// characters long.
    pub identity_secret_configured: bool,
    /// Whether both submission rate limits have a positive cap and window.
    pub positive_limits: bool,
    /// Whether at least one active, publicly visible ticket type exists.
    pub has_public_type: bool,
    /// Human-readable reason for each failed check, in check order. Empty when
    /// `ready`.
    pub reasons: Vec<String>,
}

impl SecurityReadiness {
    /// A failed config read is returned: readiness is what lets the public
    /// form accept anonymous submissions, so it is never guessed.
    ///
    /// Whether the block is enabled is read from the gate the router
    /// published for `msg` (`routing::gate_from_request`), not the boot
    /// config snapshot: the snapshot is frozen at boot, so after an admin
    /// enables the block it would keep reporting it disabled while the router
    /// serves its pages.
    pub async fn load(ctx: &dyn Context, msg: &Message) -> Result<Self, wafer_run::WaferError> {
        let block_enabled = crate::features::is_enabled(
            &crate::routing::gate_from_request(ctx, msg),
            ctx.registered_blocks(),
            crate::routing::feature_gate_name(BLOCK_NAME),
        );
        let public_enabled = crate::config_vars::get_bool(ctx, PUBLIC_ENABLED, false).await?;
        let site_key_configured = !config::get_default(ctx, TURNSTILE_SITE_KEY, "")
            .await?
            .trim()
            .is_empty();
        let turnstile_secret_configured = !config::get_default(ctx, TURNSTILE_SECRET_KEY, "")
            .await?
            .trim()
            .is_empty();
        let identity_secret = config::get_default(ctx, IDENTITY_SECRET, "").await?;
        let identity_secret_missing = identity_secret.trim().is_empty();
        let identity_secret_configured =
            !identity_secret_missing && check_identity_secret(&identity_secret).is_ok();
        let identity_max = positive(ctx, IDENTITY_MAX, 3).await?;
        let identity_window = positive(ctx, IDENTITY_WINDOW, 3_600).await?;
        let global_max = positive(ctx, GLOBAL_MAX, 100).await?;
        let global_window = positive(ctx, GLOBAL_WINDOW, 3_600).await?;
        let positive_limits = identity_max && identity_window && global_max && global_window;
        let has_public_type = repo::count_public_types(ctx)
            .await
            .is_ok_and(|count| count > 0);

        let checks = [
            (block_enabled, "tickets block is disabled"),
            (public_enabled, "public submissions are disabled"),
            (site_key_configured, "Turnstile site key is missing"),
            (
                turnstile_secret_configured,
                "Turnstile server secret is missing",
            ),
            (!identity_secret_missing, "identity secret is missing"),
            (
                identity_secret_missing || identity_secret_configured,
                "identity secret is too short",
            ),
            (positive_limits, "rate limits must be positive"),
            (has_public_type, "no active public ticket type exists"),
        ];
        let reasons = checks
            .into_iter()
            .filter(|(ok, _)| !ok)
            .map(|(_, reason)| reason.to_string())
            .collect::<Vec<_>>();
        Ok(Self {
            ready: reasons.is_empty(),
            block_enabled,
            public_enabled,
            site_key_configured,
            turnstile_secret_configured,
            identity_secret_configured,
            positive_limits,
            has_public_type,
            reasons,
        })
    }
}

/// `key` as a `u32`: `default` when unset or unparseable, the read's error
/// when it fails.
pub async fn u32_value(
    ctx: &dyn Context,
    key: &str,
    default: u32,
) -> Result<u32, wafer_run::WaferError> {
    Ok(config::get_default(ctx, key, &default.to_string())
        .await?
        .parse()
        .unwrap_or(default))
}

/// `key` as a `u64`: `default` when unset or unparseable, the read's error
/// when it fails.
pub async fn u64_value(
    ctx: &dyn Context,
    key: &str,
    default: u64,
) -> Result<u64, wafer_run::WaferError> {
    Ok(config::get_default(ctx, key, &default.to_string())
        .await?
        .parse()
        .unwrap_or(default))
}

async fn positive(
    ctx: &dyn Context,
    key: &str,
    default: u64,
) -> Result<bool, wafer_run::WaferError> {
    Ok(u64_value(ctx, key, default).await? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boot snapshot says the block is off (it shipped disabled), the
    /// router's gate for this request says it is on (an admin enabled it):
    /// readiness follows the gate, so no "disabled" reason is shown; and a
    /// gate that refuses the block is reported.
    #[tokio::test]
    async fn readiness_follows_the_live_gate_not_the_boot_snapshot() {
        use crate::{
            routing::META_DISABLED_BLOCKS,
            test_support::{admin_msg, TestContext},
        };

        let mut ctx = TestContext::with_tickets().await;
        ctx.set_config(
            crate::features::BLOCK_SETTINGS_CONFIG_KEY,
            &serde_json::json!({ BLOCK_NAME: { "enabled": false } }).to_string(),
        );
        let mut msg = admin_msg("retrieve", "/b/tickets/admin/settings");
        msg.set_meta(META_DISABLED_BLOCKS, "[]");
        let live = SecurityReadiness::load(&ctx, &msg)
            .await
            .expect("readiness");
        assert!(live.block_enabled);
        assert!(
            !live.reasons.iter().any(|r| r.contains("block is disabled")),
            "{:?}",
            live.reasons
        );

        msg.set_meta(META_DISABLED_BLOCKS, r#"["impresspress/tickets"]"#);
        let refused = SecurityReadiness::load(&ctx, &msg)
            .await
            .expect("readiness");
        assert!(!refused.block_enabled);
        assert!(refused
            .reasons
            .iter()
            .any(|r| r == "tickets block is disabled"));
    }

    /// A short identity secret is refused by the rule every write surface
    /// runs, and one that is stored anyway leaves public reporting off, with
    /// the reason said.
    #[tokio::test]
    async fn a_short_identity_secret_is_refused_and_is_not_ready() {
        use crate::test_support::{admin_msg, TestContext};

        let long = "k".repeat(IDENTITY_SECRET_MIN_CHARS);
        for (value, accepted) in [
            ("", true),
            ("short", false),
            ("                                        ", false),
            (long.as_str(), true),
        ] {
            assert_eq!(
                crate::util::validate_config_value(IDENTITY_SECRET, value).is_ok(),
                accepted,
                "{value:?}"
            );
        }

        for (value, reason) in [
            ("", Some("identity secret is missing")),
            ("short", Some("identity secret is too short")),
            (long.as_str(), None),
        ] {
            let mut ctx = TestContext::with_tickets().await;
            ctx.set_config(IDENTITY_SECRET, value);
            let msg = admin_msg("retrieve", "/b/tickets/admin/settings");
            let readiness = SecurityReadiness::load(&ctx, &msg)
                .await
                .expect("readiness");
            assert_eq!(readiness.identity_secret_configured, reason.is_none());
            let said: Vec<&str> = readiness
                .reasons
                .iter()
                .map(String::as_str)
                .filter(|r| r.contains("identity secret"))
                .collect();
            assert_eq!(said, reason.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn secrets_are_declared_as_passwords() {
        let vars = config_vars();
        for key in [TURNSTILE_SECRET_KEY, IDENTITY_SECRET] {
            let var = vars.iter().find(|var| var.key == key).expect("declared");
            assert_eq!(var.input_type, InputType::Password);
        }
    }
}
