//! Where a sign-in lands when the request named no place to go back to.
//!
//! A place it did name is judged by [`is_safe_local_redirect`], before any of
//! these defaults is asked for.

use crate::http::is_safe_local_redirect;

/// Fixed landing page for authenticated non-admin users. See
/// `blocks/userportal/mod.rs` (`BlockEndpoint::get("/b/userportal/")`,
/// `AuthLevel::Authenticated`) for the route this points at — every
/// authenticated user (admin or not) can load it.
pub const USER_PORTAL_HOME: &str = "/b/userportal/";

/// Single-sourced post-login **default** — the destination used once an
/// explicit, validated `next`/`redirect` param has already been ruled out.
///
/// This is the fix for the #1 onboarding bug: every success path (form
/// login, JSON login, OAuth callback, bootstrap redemption) used to default
/// to the operator-configured `WAFER_RUN_SHARED__POST_LOGIN_REDIRECT`
/// (`/b/admin/` unless overridden) regardless of the caller's role. A
/// brand-new non-admin signup landed on an admin-only route and hit a 403
/// dead-end. Non-admins now default to [`USER_PORTAL_HOME`] instead; admins
/// keep the operator-configured destination.
///
/// `configured_admin_default` must already be validated — every caller takes
/// it from [`configured_admin_default`], which is where that happens; this
/// function does not re-validate it.
pub fn default_post_login_redirect(is_admin: bool, configured_admin_default: &str) -> String {
    if is_admin {
        configured_admin_default.to_string()
    } else {
        USER_PORTAL_HOME.to_string()
    }
}

/// The admin landing page when none is configured, and when the configured
/// one fails [`is_safe_local_redirect`].
pub const ADMIN_HOME: &str = "/b/admin/";

/// The operator-configured admin post-login destination
/// (`WAFER_RUN_SHARED__POST_LOGIN_REDIRECT`), validated: [`ADMIN_HOME`]
/// when it is unset or would leave this origin.
///
/// A failed read is returned, not answered with [`ADMIN_HOME`]: the caller
/// is mid sign-in, and a config block that refused the read is a fault to
/// report rather than a destination to guess.
pub async fn configured_admin_default(
    ctx: &dyn wafer_run::context::Context,
) -> Result<String, wafer_run::WaferError> {
    let configured = wafer_core::clients::config::get_default(
        ctx,
        crate::config_vars::POST_LOGIN_REDIRECT_KEY,
        ADMIN_HOME,
    )
    .await?;
    Ok(if is_safe_local_redirect(&configured) {
        configured
    } else {
        ADMIN_HOME.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_post_login_redirect_sends_admin_to_configured_default() {
        assert_eq!(default_post_login_redirect(true, "/b/admin/"), "/b/admin/");
        // Even a custom operator-configured admin default is honored.
        assert_eq!(
            default_post_login_redirect(true, "/b/admin/reports"),
            "/b/admin/reports"
        );
    }

    #[test]
    fn default_post_login_redirect_never_sends_non_admin_to_admin_default() {
        // This is the #1 onboarding bug: a non-admin must never default into
        // an admin-only URL, no matter what the operator configured.
        assert_eq!(
            default_post_login_redirect(false, "/b/admin/"),
            USER_PORTAL_HOME
        );
        assert_eq!(
            default_post_login_redirect(false, "/b/admin/reports"),
            USER_PORTAL_HOME
        );
    }
}
