//! OAuth handlers for the auth-ui block.
//!
//! Each leaf module hosts one handler relocated from the legacy
//! `auth/oauth.rs` module in Task 5 of Plan A2 PR 5.

pub mod callback;
pub mod providers;
pub(crate) mod spec;
pub mod start;
pub(crate) mod state_binding;

use wafer_run::{context::Context, Message, OutputStream, WaferError};

use crate::{
    blocks::{
        auth_ui::pages::oauth_provider_configured,
        crud,
        errors::{error_response, ErrorCode},
    },
    site_address::{link_origin, SiteOrigin},
};

/// Where a sign-in with a provider ends: at the site's address. Or why nobody
/// can sign in with one there: the site has no address, or it is on plain http
/// in a home or office network, which providers send nobody back to.
async fn return_origin(
    ctx: &dyn Context,
    msg: &Message,
) -> Result<Result<SiteOrigin, String>, WaferError> {
    Ok(match link_origin(ctx, msg).await? {
        Ok(origin) if origin.is_https() || origin.is_loopback() => Ok(origin),
        Ok(origin) => Err(format!(
            "Signing in with a provider needs https, and this site's address is {}.",
            origin.as_str()
        )),
        Err(no_address) => Err(no_address.to_string()),
    })
}

/// [`return_origin`] for a handler: without one, `Err` is what it answers.
async fn return_origin_or_refusal(
    ctx: &dyn Context,
    msg: &Message,
) -> Result<SiteOrigin, OutputStream> {
    match return_origin(ctx, msg).await {
        Ok(Ok(origin)) => Ok(origin),
        Ok(Err(why)) => Err(error_response(ErrorCode::ConfigurationError, &why)),
        Err(e) => Err(crud::db_error_internal(
            e,
            "Could not read the site's address",
        )),
    }
}

/// The providers this visitor can sign in with: every configured one, where
/// [`start`] accepts one at all.
pub(super) async fn offered_providers(
    ctx: &dyn Context,
    msg: &Message,
) -> Result<Vec<&'static spec::OAuthProviderSpec>, WaferError> {
    let mut offered = Vec::new();
    if return_origin(ctx, msg).await?.is_err() {
        return Ok(offered);
    }
    for provider in spec::OAUTH_PROVIDERS {
        if oauth_provider_configured(ctx, provider.name).await? {
            offered.push(provider);
        }
    }
    Ok(offered)
}
