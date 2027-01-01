//! `GET /b/dev/open` — "Open a site here": a zip of a site takes the place of
//! the site that is in this browser.
//!
//! For whoever has such a zip in hand: a download from here, from another
//! browser or from a site that is online. `assets/open.js` reads it in the page
//! and says what is in it. Nothing is sent or changed before somebody presses
//! "Replace it"; then [`super::replace`] does it. No tool opens a zip.
//!
//! The bar below the site has no link to it, because most people who build a
//! site never have a zip to open. Where one is spoken of there is one: in the
//! workspace, at the download and on the page about going online.

use maud::html;
use wafer_run::{context::Context, Message, OutputStream};

use super::{no_store_db_error_internal, offer::SITE, page, replace, ENTER_PATH};
use crate::ui::components::{Action, ActionTarget};

/// Where the page is.
pub const PATH: &str = "/b/dev/open";

/// Where its script is.
pub const SCRIPT_PATH: &str = "/b/dev/static/open.js";

/// Serve the page.
pub async fn handle(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let here = match replace::here(ctx).await {
        Ok(here) => here,
        Err(e) => return no_store_db_error_internal(e, "open page: read failed"),
    };
    let limits = serde_json::json!(SITE).to_string();
    let download = format!("{ENTER_PATH}?to=download");
    let body = html! {
        div #open .public-page__content .dev-online data-here=(here) data-limits=(limits) {
            div #open-choose {
                p {
                    "Do you have a zip of a site, such as one that you downloaded? Open it, and \
                     go on with that site in this browser."
                }
                label .form-label for="open-file" { "The zip of the site" }
                // By its content, and not by its name, it is told whether it is one.
                input #open-file .form-input type="file" accept=".zip,application/zip"
                    aria-describedby="open-says";
            }
            p #open-says role="status" {}
            ul #open-refused hidden {}
            section #open-question .dev-place aria-labelledby="open-ask" hidden {
                h2 #open-ask tabindex="-1" { "Replace the site that is here?" }
                p { bdi #open-name {} ": " span #open-size {} }
                p #open-from hidden {}
                p #open-messages hidden {
                    "The messages in this zip stay where they are. They are not brought here."
                }
                p #open-start hidden {
                    "This site has no start page. People who open its address see one with a \
                     file called index.html."
                }
                p {
                    "The site that is in this browser now is replaced. Nothing that is online \
                     changes. If you want to keep a copy, download it first."
                }
                div .dev-online__next {
                    (Action::primary("Replace it", ActionTarget::Delegated("open-replace"))
                        .id("open-replace")
                        .render())
                    // In a tab of its own, so that the zip stays chosen in this one.
                    (Action::secondary("Download the site that is here", ActionTarget::NewTab(&download))
                        .render())
                }
                p { a href="/" { "Leave everything as it is" } }
            }
            section #open-done .dev-place aria-labelledby="open-is-here" hidden {
                h2 #open-is-here tabindex="-1" { "Your site is here." }
                div .dev-online__next {
                    (Action::primary("Look at it", ActionTarget::Link("/")).render())
                    (Action::secondary("Change it", ActionTarget::Link(ENTER_PATH)).render())
                }
                p {
                    "The site that was here before is kept among the earlier versions for now. An \
                     assistant that works here can bring it back."
                }
            }
        }
        script type="module" src=(SCRIPT_PATH) {}
    };
    page::plain(ctx, msg, "Open a site here", body).await
}

#[cfg(test)]
mod tests {
    use crate::{
        blocks::dev::{
            assets,
            test_support::{dev_get, FakeControl},
            Offer,
        },
        test_support::{output_html, TestContext},
    };

    /// The script finds each element by its `id`.
    #[tokio::test]
    async fn what_the_script_looks_for_is_in_the_page() {
        let ctx = TestContext::with_admin()
            .await
            .with_dev_added_offering(FakeControl::new(), Offer::Pages)
            .await;
        let html = output_html(dev_get(&ctx, super::PATH).await).await;
        let ids = regex::Regex::new(r"'(open-[a-z-]+|open)'").expect("a pattern");
        let named: Vec<&str> = ids
            .captures_iter(assets::open_js())
            .map(|found| found.get(1).expect("a name").as_str())
            .collect();
        assert!(named.len() > 10, "{named:?}");
        for id in named {
            assert_eq!(html.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
        }
    }
}
