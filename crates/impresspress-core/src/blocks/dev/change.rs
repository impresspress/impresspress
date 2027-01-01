//! `GET /b/dev/change` — "Change your site": a site that is online comes here
//! from its own page, to be changed in this browser.
//!
//! The button *Change this site* of a site (`blocks/site`) opens this page in a tab
//! and hands its pages over, as they are online (`ui/assets/incoming.js`). They are
//! taken from the tab that opened this one and from nowhere else. Any page can do
//! that, so its host is named in the question, and nothing is sent or changed
//! before somebody says yes ([`super::replace`]). With the yes the workspace knows
//! where the site is online and as which version, so the next publish is a change
//! of that one. No tool does any of it.

use maud::html;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use super::{
    generation, no_store_db_error_internal, online, page, replace, repo, workspace, ENTER_PATH,
};
use crate::{
    blocks::dev::{contracts::Publication, repo::generations::GenerationCause},
    ui::components::{Action, ActionTarget},
};

/// Where the page is.
pub const PATH: &str = "/b/dev/change";

/// Where its script is, and the module that it shares with the page that opens a
/// zip.
pub const SCRIPT_PATH: &str = "/b/dev/static/change.js";
pub const REPLACE_SCRIPT_PATH: &str = "/b/dev/static/replace.js";

/// Where the module is that takes the pages, which the site block serves too.
pub const INCOMING_SCRIPT_PATH: &str = "/b/dev/static/incoming.js";

/// What is in this workspace, for whoever is asked to have it replaced.
struct Here {
    /// The fingerprint of the site.
    site_sha256: String,
    /// The fingerprint of each file, by its path.
    files: serde_json::Map<String, serde_json::Value>,
    /// Where it is online, as the workspace remembers it.
    online: Option<Publication>,
    /// Whether somebody made something here that is not online: neither the
    /// example that a workspace begins with, nor what went online or came from
    /// there.
    is_unpublished: bool,
}

impl Here {
    async fn read(ctx: &dyn Context) -> Result<Self, WaferError> {
        let site = replace::site_of(&workspace::load(ctx).await?);
        let site_sha256 = replace::fingerprint(&site)?;
        let is_the_example = generation::active(ctx)
            .await?
            // A change is saved before it goes live, and may not get that far.
            .is_some_and(|(row, live)| row.cause == GenerationCause::Seed && live.site == site);
        let was_online = repo::project::online_sha256(ctx).await?;
        Ok(Self {
            online: repo::project::read(ctx).await?.online,
            is_unpublished: !site.files.is_empty()
                && !is_the_example
                && was_online.as_ref() != Some(&site_sha256),
            files: site
                .files
                .into_iter()
                .map(|file| (file.path, file.sha256.into()))
                .collect(),
            site_sha256,
        })
    }
}

/// Serve the page.
pub async fn handle(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let here = match Here::read(ctx).await {
        Ok(here) => here,
        Err(e) => return no_store_db_error_internal(e, "change page: read failed"),
    };
    let download = format!("{ENTER_PATH}?to=download");
    // In a tab of its own, so that the pages that came stay in this one.
    let keep =
        || Action::secondary("Download what is here", ActionTarget::NewTab(&download)).render();
    let body = html! {
        div #change .public-page__content .dev-online
            data-here=(here.site_sha256)
            data-files=(serde_json::json!(here.files).to_string())
            data-published=(serde_json::json!(here.online).to_string())
            data-unpublished=(here.is_unpublished) {
            p #change-says role="status" {}
            ul #change-refused hidden {}
            section #change-question .dev-place aria-labelledby="change-ask" hidden {
                h2 #change-ask tabindex="-1" {}
                p { bdi #change-host {} " hands over its pages as they are online: " span #change-size {} "." }
                p #change-elsewhere hidden {
                    "The site that is here now is online at " bdi #change-known {} ". This is \
                     another address."
                }
                p #change-own {
                    strong { "Is this the address of your own site?" }
                    " What you change here is published there later, and there you type your key. \
                     If you do not know the address, leave everything as it is."
                }
                div #change-begun hidden {
                    p {
                        "You have begun to change this site here already, and that is not online \
                         yet. Starting again from what is online replaces it. If you want to keep \
                         it, download it first."
                    }
                    div .dev-online__next {
                        (Action::primary("Go on with my change", ActionTarget::Link(ENTER_PATH))
                            .render())
                        (Action::secondary("Start again from what is online", ActionTarget::Delegated("change-again"))
                            .id("change-again")
                            .render())
                        (keep())
                    }
                }
                div #change-first hidden {
                    p #change-lost hidden {
                        "There is work in this browser that is not online yet. It is replaced. If \
                         you want to keep it, download it first."
                    }
                    div .dev-online__next {
                        (Action::primary("Change this site", ActionTarget::Delegated("change-replace"))
                            .id("change-replace")
                            .render())
                        span #change-keep hidden { (keep()) }
                    }
                }
                p { a href="/" { "Leave everything as it is" } }
            }
            section #change-done .dev-place aria-labelledby="change-is-here" hidden {
                h2 #change-is-here tabindex="-1" { "Your site is here." }
                p {
                    "Change it here, or tell the assistant in this browser what to change, such \
                     as \"We are closed on Tuesdays\"."
                }
                div .dev-online__next {
                    (Action::primary("Change it", ActionTarget::Link(ENTER_PATH)).render())
                    (Action::secondary("Look at it", ActionTarget::Link("/")).render())
                }
                p {
                    "When you like it, press "
                    a href=(online::PATH) { "Put it online" }
                    " and then \"Publish the change\". Until then your site stays online as it is."
                }
            }
        }
        script type="module" src=(SCRIPT_PATH) {}
    };
    page::plain(ctx, msg, "Change your site", body).await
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
        let ids = regex::Regex::new(r"'(change-[a-z-]+|change)'").expect("a pattern");
        let (script, _) = assets::module(super::SCRIPT_PATH).expect("the script");
        let named: Vec<&str> = ids
            .captures_iter(script)
            .map(|found| found.get(1).expect("a name").as_str())
            .collect();
        assert!(named.len() > 10, "{named:?}");
        for id in named {
            assert_eq!(html.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
        }
    }
}
