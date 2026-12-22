//! `impresspress/legalpages`: the public terms/privacy pages and the admin
//! editor, settings and endpoints pages.
//!
//! The editor and settings pages save and preview through `fetch`, not htmx,
//! so no page carries a mutating htmx control today and `must_fire` is empty.
//! The pages are still rendered, so a control added to one of them is fired
//! from then on.

use std::sync::Arc;

use wafer_run::{Block, LifecycleEvent, LifecycleType, Message};

use super::{Entry, Exempt};
use crate::{
    blocks::legalpages::LegalPagesBlock,
    test_support::{
        admin_msg, anon_msg,
        htmx::{Fixture, Page, Site},
        TestContext,
    },
};

pub(super) fn entry() -> Entry {
    Entry {
        block: "impresspress/legalpages",
        fixture: Some(|| Box::pin(fixture())),
        exempt: &[
            ("/b/legalpages/api/documents", Exempt::JsonApi),
            ("/b/legalpages/api/documents/{id}", Exempt::JsonApi),
        ],
        // No mutating htmx control on any legalpages page; see the module doc.
        must_reach: &[],
        cannot_succeed: &[],
        must_fire: &[],
    }
}

/// The public pages are read by anyone, so they are fetched signed out; the
/// editor is the admin's.
fn caller(action: &str, path: &str) -> Message {
    if path.starts_with("/b/legalpages/admin") || path.starts_with("/b/admin/") {
        admin_msg(action, path)
    } else {
        anon_msg(action, path)
    }
}

/// The block's own `Init`, which applies its migrations: they leave the two
/// default documents as drafts. The terms are then published through the
/// editor's endpoint, so the pages are crawled in both states: a published
/// document and one that is not published yet.
async fn fixture() -> Fixture {
    let ctx = TestContext::with_admin().await;
    // Init runs in the block's own frame.
    LegalPagesBlock::new()
        .lifecycle(
            &ctx.clone().running_as(LegalPagesBlock::BLOCK_NAME),
            LifecycleEvent {
                event_type: LifecycleType::Init,
                data: Vec::new(),
            },
        )
        .await
        .expect("legalpages Init");

    let published = crate::test_support::htmx::answer(
        LegalPagesBlock::new()
            .handle(
                &ctx.clone().running_as(LegalPagesBlock::BLOCK_NAME),
                admin_msg("create", "/b/legalpages/admin/publish"),
                wafer_run::InputStream::from_bytes(
                    br###"{"doc_type":"terms","title":"Terms","content":"## Use\n\nThe terms."}"###
                        .to_vec(),
                ),
            )
            .await,
    )
    .await;
    assert_eq!(published.status, 200, "publish terms: {}", published.body);

    // Any document, for the by-id row to read.
    let listed = crate::test_support::htmx::answer(
        LegalPagesBlock::new()
            .handle(
                &ctx.clone().running_as(LegalPagesBlock::BLOCK_NAME),
                admin_msg("retrieve", "/b/legalpages/api/documents"),
                wafer_run::InputStream::empty(),
            )
            .await,
    )
    .await;
    let listed: serde_json::Value = serde_json::from_str(&listed.body).expect("the list is JSON");
    let document = listed["records"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the block holds a document: {listed}"))
        .to_string();

    Fixture {
        ctx,
        // The admin block too: the settings page saves through it.
        site: Site(vec![
            Arc::new(LegalPagesBlock::new()) as Arc<dyn Block>,
            Arc::new(crate::blocks::admin::AdminBlock::new()),
        ]),
        caller,
        pages: vec![
            Page::at("/b/legalpages/terms"),
            Page::at("/b/legalpages/privacy"),
            Page::at("/b/legalpages/admin"),
            Page::at("/b/legalpages/admin/privacy"),
            Page::at("/b/legalpages/admin/terms"),
            Page::at("/b/legalpages/admin/settings"),
            Page::at("/b/legalpages/admin/endpoints"),
        ],
        probes: vec![(
            "/b/legalpages/api/documents/{id}",
            format!("/b/legalpages/api/documents/{document}"),
        )],
        operator_input: &[],
    }
}
