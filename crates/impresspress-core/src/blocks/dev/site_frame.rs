//! What a sandbox of pages puts around its site: a bar at the end of every
//! page, and a content policy on every answer.
//!
//! There the site is what opens, at `/`. Whoever looks at it needs two things
//! that are not in it: to be told that nobody else can see it yet, and a way
//! to the workspace. The bar has both, and `assets/bar.js` draws it. The
//! policy is the one for a site of pages
//! ([`pages_site::content_security_policy`]), with what a sandbox needs in it:
//! the bar's script, and the worker's. So far it is applied here alone.
//!
//! [`SiteFrameBlock`] stands in front of `wafer-run/web`: it hands the request
//! on, and [`framed`] puts both on the answer. Nothing of this is in the site.
//! Its files, its generations and its download are what was written.
//!
//! One answer is not the site's: a site without a start page has nothing at
//! `/`, and whoever opens it is told so, with the way to the workspace.

use wafer_block::{
    http_codec,
    meta::{META_RESP_CONTENT_TYPE, META_RESP_HEADER_PREFIX},
};
use wafer_run::{
    context::Context,
    streams::output::{BufferedResponse, TerminalNotResponse},
    Block, BlockCategory, BlockInfo, ErrorCode, InputStream, InstanceMode, LifecycleEvent, Message,
    MetaEntry, MetaGet, OutputStream, WaferError,
};

use crate::{builder::ImpresspressBuilder, flows::site_main, http::ResponseBuilder, pages_site};

/// Registered block name.
pub const BLOCK_NAME: &str = "impresspress/dev-site-frame";

/// Where the bar's script is.
pub const BAR_SCRIPT_PATH: &str = "/b/dev/static/bar.js";

/// What comes after the last byte of every page.
///
/// One string, the same in every page and every build. Today a browser asks
/// for each page anew. If the site's answers ever carry an `ETag`, it is the
/// stored file's and says nothing of this tag: a browser would then go on with
/// a copy that has the old one in it, so a change here has to change that too.
pub const BAR_TAG: &str = "\n<script src=\"/b/dev/static/bar.js\" defer></script>\n";

/// The script of the service worker the sandbox runs in, where `loader.js`
/// registers it.
///
/// The policy names it because of Firefox (seen in 148 and in 162), which
/// holds an answer that a worker made to the policy twice: with the address
/// that was asked for, and with the address of the worker's script. Where it
/// is not among the scripts, Firefox runs neither the bar's nor the contact
/// form's. Where it is not among the addresses a page may send to, a message
/// that was taken looks to its form like one that was not sent. Chromium and
/// WebKit look at the first address alone.
///
/// It gives a page nothing. The script is a module and what it imports is not
/// in the policy, so it does not run in a page, and the worker leaves what is
/// sent to this address to the static host.
pub const WORKER_SCRIPT_PATH: &str = "/sw.js";

/// The block that answers for the site's files.
const SITE_BLOCK: &str = "wafer-run/web";

/// The policy of the site for a request made to `host`.
pub fn content_security_policy(host: &str) -> String {
    pages_site::content_security_policy(
        host,
        &[BAR_SCRIPT_PATH, WORKER_SCRIPT_PATH],
        &[WORKER_SCRIPT_PATH],
    )
}

fn policy(host: &str) -> MetaEntry {
    MetaEntry {
        key: format!("{META_RESP_HEADER_PREFIX}Content-Security-Policy"),
        value: content_security_policy(host),
    }
}

/// The site's `answer` to a request made to `host` with `method`, as a sandbox
/// of pages gives it: with the policy, and with [`BAR_TAG`] after the page if
/// it is a whole one.
///
/// Nothing is parsed. In a page that breaks off inside a comment or a script
/// the tag is part of that and no bar appears; the page itself is what it was.
///
/// The policy stays beside the one every answer of the runtime has, and a
/// browser holds a page to both.
pub fn framed(mut answer: BufferedResponse, method: &str, host: &str) -> BufferedResponse {
    let is_page = MetaGet::get(&answer.meta, META_RESP_CONTENT_TYPE)
        .is_some_and(|content_type| content_type.starts_with("text/html"));
    if is_page && method == "GET" && http_codec::resolve_status(&answer.meta, 200) == 200 {
        answer.body.extend_from_slice(BAR_TAG.as_bytes());
    }
    answer.meta.push(policy(host));
    answer
}

/// Answers for the site in a sandbox of pages: what `wafer-run/web` answers,
/// [`framed`].
pub struct SiteFrameBlock;

#[wafer_block::wafer_async_trait]
impl Block for SiteFrameBlock {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(
            BLOCK_NAME,
            "0.1.0",
            "http-handler@v1",
            "Shows a site of pages with a bar at the end of each and the policy for such a site",
        )
        .instance_mode(InstanceMode::Singleton)
        .requires(vec![SITE_BLOCK.into()])
        .category(BlockCategory::Infrastructure)
    }

    async fn handle(&self, ctx: &dyn Context, msg: Message, input: InputStream) -> OutputStream {
        let method = msg.get_meta(http_codec::META_HTTP_METHOD).to_string();
        let host = msg.header("host").to_string();
        let start = msg.path() == "/";
        let in_a_frame = msg.header("sec-fetch-dest") == "iframe";
        let answer = ctx.call_block(SITE_BLOCK, msg, input).await;
        match answer.collect_buffered().await {
            Ok(answer) | Err(TerminalNotResponse::Halt(answer)) => {
                let BufferedResponse { body, meta } = framed(answer, &method, &host);
                OutputStream::respond_with_meta(body, meta)
            }
            Err(ended) => {
                let mut error = WaferError::from(ended);
                if start && error.code == ErrorCode::NotFound {
                    return ResponseBuilder::new()
                        .status(404)
                        .set_header("Content-Security-Policy", &content_security_policy(&host))
                        .body(no_start_page(in_a_frame), "text/html; charset=utf-8");
                }
                error.meta.push(policy(&host));
                OutputStream::error(error)
            }
        }
    }

    async fn lifecycle(
        &self,
        _ctx: &dyn Context,
        _event: LifecycleEvent,
    ) -> Result<(), WaferError> {
        Ok(())
    }
}

/// What is at `/` in a site that has no `index.html`: that it has none, and
/// the way to where one is made. A page of the sandbox's own, with a style of
/// its own and no script, so that it holds to the policy it is answered with.
///
/// `in_a_frame` it is the workspace's preview, and the way leads to where the
/// reader is: it would open the workspace inside itself.
fn no_start_page(in_a_frame: bool) -> Vec<u8> {
    let page = maud::html! {
        (maud::DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width,initial-scale=1";
                title { "No start page yet" }
                style {
                    "body { max-width: 34em; margin: 15vh auto; padding: 0 1.25em; \
                     font: 1.0625em/1.6 system-ui, sans-serif } \
                     h1 { font-size: 1.5em; line-height: 1.3 }"
                }
            }
            body {
                h1 { "This site has no start page yet" }
                p { "The start page is the file " code { "site/index.html" } ". Once it is there, it opens here." }
                @if !in_a_frame {
                    p { a href=(super::ENTER_PATH) { "Change this site" } }
                }
            }
        }
    };
    page.into_string().into_bytes()
}

/// The runtime's own route table with [`SiteFrameBlock`] wherever the site
/// answers. `/` is one of those places: in a sandbox of pages the site is
/// always what opens.
fn routes() -> serde_json::Value {
    let mut routes = site_main::default_routes();
    for row in routes.as_array_mut().into_iter().flatten() {
        if row["path"] == "/" || row["block"] == SITE_BLOCK {
            row["block"] = BLOCK_NAME.into();
        }
    }
    routes
}

/// Puts the frame around the site of the runtime that `builder` builds.
pub fn install(builder: ImpresspressBuilder) -> ImpresspressBuilder {
    builder
        .extra_block(BLOCK_NAME, std::sync::Arc::new(SiteFrameBlock))
        .final_block_config(
            "wafer-run/router",
            serde_json::json!({ "routes": routes() }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every address the runtime answers is answered here, and by the same
    /// block, except the two that are the site's.
    #[test]
    fn the_frame_answers_at_the_two_addresses_of_the_site_and_nowhere_else() {
        let (runtimes, framed) = (site_main::default_routes(), routes());
        let (runtimes, framed) = (
            runtimes.as_array().expect("a list of rows"),
            framed.as_array().expect("a list of rows"),
        );
        assert_eq!(runtimes.len(), framed.len());
        let mut moved = Vec::new();
        for (theirs, ours) in runtimes.iter().zip(framed) {
            assert_eq!(theirs["path"], ours["path"]);
            if ours["block"] == BLOCK_NAME {
                moved.push(ours["path"].as_str().expect("a path"));
            } else {
                assert_eq!(theirs, ours);
            }
        }
        assert_eq!(moved, ["/", "/**"]);
    }
}
