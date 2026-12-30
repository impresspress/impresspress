//! `GET /b/dev/messages` — the messages sent with the contact form of a site
//! of pages.
//!
//! The bar over the site leads here ([`super::site_frame`]), and the form says
//! so after a message was sent. The page is for whoever has the site made: a
//! plain page with a way back to the site, and no page of the administration.
//! It is there where the site has the bar and nowhere else
//! ([`super::Offer::frames_site`]).
//!
//! It holds no message. `assets/messages.js` asks the contact form's block for
//! the list, so who may read it is decided in one place, and what a visitor
//! wrote never passes through markup.

use maud::html;
use wafer_run::{context::Context, Message, OutputStream};

use super::page;

/// Where the page is.
pub const PATH: &str = "/b/dev/messages";

/// Where its script is.
pub const SCRIPT_PATH: &str = "/b/dev/static/messages.js";

/// Serve the page.
pub async fn handle(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let body = html! {
        div .public-page__content .dev-messages {
            p {
                "Messages sent with this site's contact form. This site is a draft, so they are \
                 kept only in this browser."
            }
            // Empty until the script has something to say. A status that comes
            // with its text is not reliably read out.
            p #dev-messages-status role="status" {}
            ul #dev-messages {}
        }
        script src=(SCRIPT_PATH) defer {}
    };
    page::plain(ctx, msg, "Messages", body).await
}
