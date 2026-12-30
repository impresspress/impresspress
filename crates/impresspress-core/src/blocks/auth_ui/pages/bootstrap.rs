//! GET /b/auth/bootstrap — bootstrap admin token redemption form.
//!
//! When the server starts with `BOOTSTRAP_ADMIN_TOKEN` set while the site has
//! no administrator, no admin user is created — instead, a sha256(token) row
//! is written to `wafer_run__auth__bootstrap_tokens` with a 24h expiry. This
//! page is where the holder of that raw token redeems it: paste the token,
//! choose an email + password, submit. The POST handler
//! (`auth_ui::api::bootstrap`) verifies the token, takes it, creates the
//! admin user, and logs the caller in.

use maud::html;
use wafer_run::{context::Context, Message, OutputStream};

use super::site_config;
use crate::{
    blocks::auth::config::BOOTSTRAP_ADMIN_TOKEN_KEY,
    ui::{
        self,
        components::{auth_panel, breakable_id, password_field, PasswordPurpose},
        templates::auth_split,
    },
};

pub async fn handle_get(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let config = match site_config(ctx, msg).await {
        Ok(site) => site,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "page: site config read failed")
        }
    };

    // The minimum the API enforces, so the field's `minlength` and the
    // placeholder state the same number (see `PasswordPurpose::New`).
    let min_length = match crate::blocks::auth::helpers::password_min_length(ctx).await {
        Ok(n) => n,
        Err(e) => {
            return crate::blocks::crud::db_error_page(msg, e, "page: password policy read failed")
        }
    };

    let csrf_field = match crate::csrf::hidden_field(ctx, msg) {
        Ok(field) => field,
        Err(e) => return crate::blocks::crud::db_error_page(msg, e, "page: csrf token"),
    };

    // Optional convenience: if the holder shared a `?token=...` link, pre-fill
    // the field. The value is rendered as an attribute (maud HTML-escapes it).
    let prefill_token = msg.get_meta("req.query.token").to_string();

    let markup = ui::layout::page(
        "Bootstrap Admin",
        &config,
        auth_split(
            auth_panel(&config, Some("Set up your admin account.")),
            html! {
                div .login-container {
                    p .bootstrap-hint {
                        "Paste the value of "
                        code { (breakable_id(BOOTSTRAP_ADMIN_TOKEN_KEY)) }
                        ", then pick the admin email and password."
                    }

                    form method="post" action="/b/auth/api/bootstrap" .login-form {
                        (csrf_field)

                        div .form-group {
                            label .form-label for="token" { "Bootstrap token" }
                            input
                                .form-input
                                type="text"
                                id="token"
                                name="token"
                                placeholder="Paste the token here"
                                value=(prefill_token)
                                required;
                        }

                        div .form-group {
                            label .form-label for="email" { "Admin email" }
                            input
                                .form-input
                                type="email"
                                id="email"
                                name="email"
                                placeholder="admin@example.com"
                                autocomplete="email"
                                required;
                        }

                        div .form-group {
                            label .form-label for="password" { "Admin password" }
                            (password_field("password", &format!("Min {min_length} characters"), PasswordPurpose::New { min_length }))
                        }

                        button .login-button type="submit" { "Redeem" }
                    }
                }
            },
        ),
    );

    ui::html_response(markup)
}
