//! GET /b/auth/reset-password — relocated from auth/login.rs::handle_reset_password_form
//! in Task 5.

use maud::{html, PreEscaped};
use wafer_run::{context::Context, Message, OutputStream};

use super::api_post_script;
use crate::{
    ui,
    ui::{
        components::{alert, auth_panel, password_field, AlertVariant, PasswordPurpose},
        icons,
        templates::auth_split,
    },
};

/// JS that drives the reset-password form. Posts through
/// [`api_post_script`]'s `apiPost`, which the page emits first.
pub(super) const SCRIPT: &str = r#"
var $=function(id){return document.getElementById(id)};
async function handleReset(e){
  e.preventDefault();
  var pw=$('password').value,cf=$('confirm').value;
  var err=$('error'),suc=$('success'),btn=$('btn');
  var token=$('reset-token').value;
  err.hidden=true;suc.hidden=true;
  if(pw!==cf){err.textContent='Passwords do not match.';err.hidden=false;return false;}
  btn.disabled=true;btn.textContent='Resetting...';
  try{
    await apiPost('/b/auth/api/reset-password',{token:token,new_password:pw});
    suc.textContent='Password reset successfully. You can now sign in.';suc.hidden=false;$('form').hidden=true;
    setTimeout(function(){window.location.href='/b/auth/login';},2000);
  }catch(ex){err.textContent=ex.message;err.hidden=false;}
  btn.disabled=false;btn.textContent='Reset Password';
  return false;
}
document.addEventListener('submit',function(e){if(e.target&&e.target.id==='form')handleReset(e)});
"#;

pub async fn handle(ctx: &dyn Context, msg: &Message) -> OutputStream {
    // Through the async loader, not `ctx.config_get`: that snapshot is frozen
    // at boot, so an admin's saved branding never reached this page without a
    // restart, and on Cloudflare never reached it at all.
    let site = match ui::SiteConfig::load_for_auth(ctx, msg).await {
        Ok(site) => site,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "page: site config read failed")
        }
    };
    let logo_url = site.logo_url.clone();
    let app_name = site.app_name.clone();
    let auth_headline = site.auth_headline.clone();
    let auth_tagline = site.auth_tagline;

    let token = msg.get_meta("req.query.token").to_string();
    if token.is_empty() {
        return html_respond(
            "Invalid link",
            "This password reset link is invalid.",
            false,
            &logo_url,
            &app_name,
            &auth_headline,
            &auth_tagline,
        );
    }

    // The minimum the API enforces, so the fields' `minlength` and the
    // placeholder state the same number (see `PasswordPurpose::New`). The
    // script no longer repeats the check with its own literal 8: the
    // browser applies `minlength` before submit, and the API answers the rest.
    let min_length = match crate::blocks::auth::helpers::password_min_length(ctx).await {
        Ok(n) => n,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "page: password policy read failed")
        }
    };

    // Deliberately NOT `site` wholesale: this page has always rendered with a
    // blank icon/primary colour and the stock favicon, and adopting the real
    // ones here would be a visual change rather than the read-surface
    // migration this is. Only the source of the four values it does use moves.
    let config = ui::SiteConfig {
        app_name,
        logo_url,
        logo_icon_url: String::new(),
        favicon_url: crate::ui::assets::favicon_url(),
        primary_color: String::new(),
        embedded_scripts: Vec::new(),
        has_tools: site.has_tools,
        auth_headline,
        auth_tagline,
    };

    let markup = ui::layout::page(
        "Reset Password",
        &config,
        auth_split(
            auth_panel(&config, Some("Reset your password.")),
            html! {
                div .login-container {
                    (alert(AlertVariant::Error, "error", ""))
                    (alert(AlertVariant::Success, "success", ""))

                    form #form .login-form {
                        input type="hidden" #reset-token name="token" value=(token);

                        div .form-group {
                            label .form-label for="password" { "New Password" }
                            (password_field("password", &format!("Min {min_length} characters"), PasswordPurpose::New { min_length }))
                        }
                        div .form-group {
                            label .form-label for="confirm" { "Confirm Password" }
                            (password_field("confirm", "Repeat password", PasswordPurpose::New { min_length }))
                        }

                        button .login-button type="submit" #btn { "Reset Password" }
                    }
                }

                script { (PreEscaped(api_post_script())) }
                script { (PreEscaped(SCRIPT)) }
            },
        ),
    );

    ui::html_response(markup)
}

/// Return an HTML page response (for the invalid-token failure case).
fn html_respond(
    title: &str,
    message: &str,
    success: bool,
    logo_url: &str,
    app_name: &str,
    auth_headline: &str,
    auth_tagline: &str,
) -> OutputStream {
    // Static modifier rather than an inline `--icon-color`/`--icon-bg` pair:
    // the two states are fixed, so their colours belong in the stylesheet
    // where the contrast guard can see them (see auth-split.css).
    let icon_state = if success {
        "auth-status__icon--success"
    } else {
        "auth-status__icon--failure"
    };
    let config = ui::SiteConfig {
        app_name: app_name.to_string(),
        logo_url: logo_url.to_string(),
        logo_icon_url: String::new(),
        favicon_url: crate::ui::assets::favicon_url(),
        primary_color: String::new(),
        embedded_scripts: Vec::new(),
        // A runtime with accounts has every answer of its own.
        has_tools: true,
        auth_headline: auth_headline.to_string(),
        auth_tagline: auth_tagline.to_string(),
    };
    let markup = ui::layout::page(
        title,
        &config,
        auth_split(
            auth_panel(&config, Some("Reset your password.")),
            html! {
                div .login-container {
                    div .auth-status {
                        div class={"auth-status__icon " (icon_state)} aria-hidden="true" {
                            @if success { (icons::check()) } @else { (icons::x()) }
                        }
                        h2 .auth-status__title { (title) }
                        p .auth-status__message { (message) }
                        a .login-button .auth-status__action href="/b/auth/login" {
                            "Go to sign in"
                        }
                    }
                }
            },
        ),
    );
    ui::html_response(markup)
}
