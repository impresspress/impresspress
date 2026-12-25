//! What a block's page loads from another site, allowed on that page alone.
//!
//! `wafer-run/security-headers` gives every answer one content policy, and a
//! page's own `Content-Security-Policy` is enforced beside it, so a page can
//! only narrow it. A block that needs more on a page declares it
//! ([`PagePolicy`]), and this step, between security-headers and the router,
//! adds it to the policy of requests for that page.

use wafer_run::{
    context::Context, Block, BlockCategory, BlockInfo, InputStream, InstanceMode, LifecycleEvent,
    Message, OutputStream, WaferError,
};

use crate::{
    endpoint_match::{dispatch, EndpointRoute},
    http::ResponseBuilder,
};

/// The block name the site-main flow names in its `page-policy` step.
pub const BLOCK_NAME: &str = "impresspress/page-policy";

/// A page and the directives it adds to the policy, as a row the router's own
/// matcher reads, so that a request gets them exactly when it gets the page.
/// The access level of the row counts for nothing here.
///
/// The directives are merged as `WAFER_RUN_SHARED__CSP_DIRECTIVES` is, under
/// the same limits (`wafer_block_security_headers::merge_csp`). They are
/// `script-src` and `frame-src`, the ones [`with_directives`] knows.
pub type PagePolicy = EndpointRoute<&'static str>;

const CSP_HEADER: &str = "Content-Security-Policy";
const META_CSP: &str = "resp.header.Content-Security-Policy";

/// Message meta: the policy as it was before the page's directives.
const META_SITE_POLICY: &str = "page_policy.site";

/// `answer` for a request whose page has nothing to load after all: under the
/// policy every other page has.
pub fn without_page_policy(msg: &Message, answer: ResponseBuilder) -> ResponseBuilder {
    match msg.get_meta(META_SITE_POLICY) {
        "" => answer,
        site => answer.set_header(CSP_HEADER, site),
    }
}

/// `site` with the sources of `directives` added wherever a browser looks for
/// them, and nothing `site` allows taken away:
///
/// - script files are governed by `script-src-elem` alone when `site` has it,
///   so it gets the sources of `script-src` too. It is not added: its
///   presence would end what `script-src` allows script files.
/// - a directive `site` lacks starts with the sources of the one that governs
///   in its place, which a browser no longer reads for it. Where none does,
///   everything is allowed, and it is not added.
fn with_directives(site: &str, directives: &str) -> String {
    let mut added = Vec::new();
    for (name, sources) in parse(directives) {
        if let Some(before) = governing(site, name) {
            added.push(format!("{name} {before} {sources}"));
        }
        if name == "script-src" && sources_of(site, "script-src-elem").is_some() {
            added.push(format!("script-src-elem {sources}"));
        }
    }
    wafer_block_security_headers::merge_csp(site, &added.join("; ")).policy
}

/// Whether the policy an answer to `msg` is served under allows everything in
/// `directives`. Every policy in the header has to; without one a browser
/// refuses nothing.
pub fn allows(msg: &Message, directives: &str) -> bool {
    msg.get_meta(META_CSP).split(',').all(|policy| {
        parse(directives).all(|(name, wanted)| {
            let given = match name {
                "script-src" => sources_of(policy, "script-src-elem"),
                _ => None,
            };
            let Some(given) = given.or_else(|| governing(policy, name)) else {
                return true;
            };
            wanted
                .split_ascii_whitespace()
                .all(|wanted| given.split_ascii_whitespace().any(|g| admits(g, wanted)))
        })
    })
}

/// Whether the source `given` admits `wanted`, an `https` host.
fn admits(given: &str, wanted: &str) -> bool {
    let host = |source: &str| {
        let source = source.to_ascii_lowercase();
        source
            .strip_prefix("https://")
            .map(str::to_string)
            .unwrap_or(source)
    };
    let (given, wanted) = (host(given), host(wanted));
    given == wanted
        || matches!(given.as_str(), "*" | "https:")
        || given
            .strip_prefix('*')
            .is_some_and(|domain| domain.starts_with('.') && wanted.ends_with(domain))
}

/// The sources a browser goes by for `name`: its own, or without them those
/// of the first directive that stands in for it.
fn governing<'a>(policy: &'a str, name: &str) -> Option<&'a str> {
    let stand_ins: &[&str] = match name {
        "frame-src" => &["child-src", "default-src"],
        _ => &["default-src"],
    };
    sources_of(policy, name).or_else(|| stand_ins.iter().find_map(|name| sources_of(policy, name)))
}

fn sources_of<'a>(policy: &'a str, name: &str) -> Option<&'a str> {
    parse(policy)
        .find(|(present, _)| *present == name)
        .map(|(_, sources)| sources)
}

/// The directives of a policy, each with its sources.
fn parse(policy: &str) -> impl Iterator<Item = (&str, &str)> {
    policy.split(';').filter_map(|directive| {
        let directive = directive.trim();
        (!directive.is_empty()).then(|| directive.split_once(' ').unwrap_or((directive, "")))
    })
}

/// Adds a declared page's directives to the policy on the message.
pub struct PagePolicyBlock {
    policies: Vec<PagePolicy>,
}

impl PagePolicyBlock {
    pub fn new(policies: Vec<PagePolicy>) -> Self {
        Self { policies }
    }
}

#[wafer_block::wafer_async_trait]
impl Block for PagePolicyBlock {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(
            BLOCK_NAME,
            "0.0.1",
            "http-middleware@v1",
            "Adds what a block's page loads from another site to that page's content policy",
        )
        .instance_mode(InstanceMode::Singleton)
        .category(BlockCategory::Infrastructure)
    }

    async fn handle(
        &self,
        _ctx: &dyn Context,
        mut msg: Message,
        _input: InputStream,
    ) -> OutputStream {
        let site = msg.get_meta(META_CSP).to_string();
        // Without a policy on the message there is nothing to add to.
        if !site.is_empty() {
            if let Some(directives) = dispatch(&mut msg, &self.policies) {
                msg.set_meta(META_CSP, with_directives(&site, directives));
                msg.set_meta(META_SITE_POLICY, site);
            }
        }
        OutputStream::continue_with(msg)
    }

    async fn lifecycle(
        &self,
        _ctx: &dyn Context,
        _event: LifecycleEvent,
    ) -> Result<(), WaferError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wafer_block::http_codec::collect_http_response;
    use wafer_run::{ErrorCode, TerminalNotResponse};

    use super::*;
    use crate::test_support::{anon_msg, TestContext};

    /// A directive the merge refuses would be missing without a sign.
    #[test]
    fn every_declared_directive_is_taken() {
        for policy in crate::blocks::all_page_policies() {
            let merged = wafer_block_security_headers::merge_csp("", policy.handler);
            assert!(
                merged.refused.is_empty(),
                "{}: {:?}",
                policy.template,
                merged.refused
            );
            for (name, _) in parse(policy.handler) {
                assert!(matches!(name, "script-src" | "frame-src"), "{name}");
            }
        }
    }

    #[test]
    fn the_sources_are_added_where_a_browser_looks_for_them() {
        const PAGE: &str = "script-src https://c.test; frame-src https://c.test";
        for (site, page) in [
            (
                "frame-src https://f.test; script-src 'self'",
                "frame-src https://f.test https://c.test; script-src 'self' https://c.test",
            ),
            (
                "frame-src 'none'; script-src 'self'; script-src-elem https://s.test",
                "frame-src https://c.test; script-src 'self' https://c.test; \
                 script-src-elem https://s.test https://c.test",
            ),
            (
                "child-src https://f.test; default-src 'self'; script-src 'self'",
                "child-src https://f.test; default-src 'self'; \
                 frame-src https://f.test https://c.test; script-src 'self' https://c.test",
            ),
            (
                "default-src 'self' https://d.test",
                "default-src 'self' https://d.test; \
                 frame-src 'self' https://d.test https://c.test; \
                 script-src 'self' https://d.test https://c.test",
            ),
            ("img-src 'self'", "img-src 'self'"),
            (
                "script-src-elem 'self'",
                "script-src-elem 'self' https://c.test",
            ),
        ] {
            assert_eq!(with_directives(site, PAGE), page, "{site}");
        }
    }

    #[test]
    fn a_policy_allows_a_page_when_a_browser_would() {
        const PAGE: &str = "script-src https://c.x.test; frame-src https://c.x.test";
        for (policy, allowed) in [
            ("", true),
            ("img-src 'self'", true),
            ("default-src 'self'", false),
            ("default-src https://c.x.test", true),
            (
                "script-src https://c.x.test; frame-src https://c.x.test",
                true,
            ),
            ("script-src https://c.x.test; frame-src 'self'", false),
            ("script-src 'self'; frame-src https://c.x.test", false),
            ("script-src https://c.x.test; frame-src c.x.test", true),
            ("script-src https://c.x.test; frame-src https:", true),
            (
                "script-src https://c.x.test; frame-src https://*.x.test",
                true,
            ),
            (
                "script-src https://c.x.test; frame-src https://*.y.test",
                false,
            ),
            ("script-src https://c.x.test; child-src 'self'", false),
            (
                "script-src https://c.x.test; script-src-elem 'self'; frame-src *",
                false,
            ),
            ("default-src https://c.x.test, script-src 'self'", false),
        ] {
            let mut msg = Message::new("http.request");
            msg.set_meta(META_CSP, policy);
            assert_eq!(allows(&msg, PAGE), allowed, "{policy}");
        }
    }

    /// The pages a request gets instead of the one it asked for.
    #[tokio::test]
    async fn another_page_in_its_place_has_the_policy_of_every_page() {
        const SITE: &str = "script-src 'self'";
        let ctx = TestContext::new().await;
        let step = PagePolicyBlock::new(vec![EndpointRoute::public(
            wafer_run::HttpMethod::Get,
            "/b/x/page",
            "script-src https://c.test",
        )]);
        let mut msg = anon_msg("retrieve", "/b/x/page");
        msg.set_meta("http.header.accept", "text/html");
        msg.set_meta(META_CSP, SITE);
        let Err(TerminalNotResponse::Continue(msg)) = step
            .handle(&ctx, msg, InputStream::empty())
            .await
            .collect_buffered()
            .await
        else {
            panic!("the step continues")
        };
        assert_ne!(msg.get_meta(META_CSP), SITE);

        let failed = WaferError::new(ErrorCode::Internal, "no database");
        for (what, answer) in [
            ("404", crate::ui::not_found_response(&ctx, &msg).await),
            (
                "500",
                crate::blocks::crud::db_error_page(&msg, failed, "a page"),
            ),
        ] {
            let answer = collect_http_response(answer).await;
            assert_eq!(answer.status.to_string(), what);
            assert!(
                answer
                    .headers
                    .iter()
                    .any(|(name, value)| name == CSP_HEADER && value == SITE),
                "{what}: {:?}",
                answer.headers
            );
        }
    }
}
