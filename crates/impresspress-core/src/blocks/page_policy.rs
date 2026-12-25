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
/// the same limits (`wafer_block_security_headers::merge_csp`).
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

/// The pages of `policies` that have no policy of their own under a flow whose
/// steps run `blocks`, because none of them is this step.
pub fn pages_left_out<'a>(
    policies: &[PagePolicy],
    blocks: impl IntoIterator<Item = &'a str>,
) -> Vec<&'static str> {
    if blocks.into_iter().any(|block| block == BLOCK_NAME) {
        return Vec::new();
    }
    policies.iter().map(|policy| policy.template).collect()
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
                let merged = wafer_block_security_headers::merge_csp(&site, directives);
                msg.set_meta(META_CSP, merged.policy);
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
    use super::*;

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
        }
    }

    #[test]
    fn a_flow_without_the_step_leaves_the_declared_pages_out() {
        let page: PagePolicy = EndpointRoute::public(
            wafer_run::HttpMethod::Get,
            "/b/x/page",
            "img-src https://x.test",
        );
        assert_eq!(pages_left_out(&[page], ["wafer-run/router"]), ["/b/x/page"]);
        assert!(pages_left_out(&[page], [BLOCK_NAME, "wafer-run/router"]).is_empty());
        assert!(pages_left_out(&[], ["wafer-run/router"]).is_empty());
    }
}
