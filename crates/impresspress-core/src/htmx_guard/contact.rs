//! `impresspress/contact`: the plain contact form and the page that thanks
//! for a message.

use std::sync::Arc;

use wafer_run::{Block, Message};

use super::{Entry, Exempt};
use crate::{
    blocks::contact::ContactBlock,
    test_support::{
        admin_msg, anon_msg,
        htmx::{Fixture, Page, Site},
        TestContext,
    },
};

pub(super) fn entry() -> Entry {
    Entry {
        block: "impresspress/contact",
        fixture: Some(fixture),
        exempt: &[("/b/contact/form.js", Exempt::Asset)],
        must_reach: &[],
        cannot_succeed: &[],
        must_fire: &[],
    }
}

/// The messages are the administrator's; the rest is for a visitor with no
/// session.
fn caller(action: &str, path: &str) -> Message {
    if path.starts_with("/b/contact/api/") {
        admin_msg(action, path)
    } else {
        anon_msg(action, path)
    }
}

fn fixture() -> std::pin::Pin<Box<dyn std::future::Future<Output = Fixture>>> {
    Box::pin(async {
        let block: Arc<dyn Block> = Arc::new(ContactBlock::new());
        Fixture {
            ctx: TestContext::with_contact().await,
            site: Site(vec![block]),
            caller,
            pages: vec![Page::at("/b/contact/form"), Page::at("/b/contact/sent")],
            probes: Vec::new(),
            operator_input: &[],
        }
    })
}
