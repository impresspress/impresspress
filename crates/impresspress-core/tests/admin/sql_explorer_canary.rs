//! What the SQL explorer accepts of a corpus of reads, writes and hidden
//! writes changes nothing on SQLite
//! (`impresspress_core::blocks::admin::sql_explorer_proof`; the PostgreSQL
//! lane is `impresspress-native`'s `tests/sql_explorer_canary.rs`), and the
//! reads an admin types reach the database through both explorer surfaces.

use std::sync::Arc;

use impresspress_core::{
    blocks::admin::{migrations, sql_explorer_proof, AdminBlock},
    test_support::{admin_msg, TestContext},
};
use serde_json::json;
use wafer_block_sqlite::service::SQLiteDatabaseService;
use wafer_sql_utils::Backend;

/// In memory, so the raw-query path runs on the one writable connection: a
/// file-backed service would refuse a write its validator let through.
#[tokio::test(flavor = "multi_thread")]
async fn the_accepted_corpus_leaves_a_sqlite_database_as_it_was() {
    let db = Arc::new(SQLiteDatabaseService::open_in_memory().expect("open in-memory SQLite"));
    let outcome = sql_explorer_proof::check(Backend::Sqlite, db)
        .await
        .expect("the canary database works");
    println!(
        "accepted {}, ran {}, demonstrated {}",
        outcome.accepted, outcome.ran, outcome.demonstrated
    );
    assert!(outcome.problems.is_empty(), "{:#?}", outcome.problems);
    assert!(outcome.ran >= 20, "{outcome:?}");
    assert!(outcome.demonstrated >= 24, "{outcome:?}");
}

async fn explorer_ctx() -> TestContext {
    let mut ctx = TestContext::new().await;
    ctx.register_block("impresspress/admin", Arc::new(AdminBlock::new()));
    migrations::apply(&ctx.fixture())
        .await
        .expect("apply admin migrations");
    ctx
}

async fn run_json(ctx: &TestContext, query: &str) -> (u16, String) {
    let out = ctx
        .dispatch_resolved_json(
            admin_msg("create", "/b/admin/api/database/query"),
            &json!({ "query": query }),
        )
        .await;
    let parts = wafer_block::http_codec::collect_http_response(out).await;
    (
        parts.status,
        String::from_utf8_lossy(&parts.body).into_owned(),
    )
}

async fn run_editor(ctx: &TestContext, query: &str) -> String {
    let mut msg = admin_msg("create", "/b/admin/database/query");
    msg.set_meta("req.content_type", "application/x-www-form-urlencoded");
    let form = format!("query={}", impresspress_core::util::url_path_encode(query));
    let out = ctx
        .dispatch_resolved_with_input(msg, wafer_run::InputStream::from_bytes(form.into_bytes()))
        .await;
    let parts = wafer_block::http_codec::collect_http_response(out).await;
    String::from_utf8_lossy(&parts.body).into_owned()
}

/// A write keyword or a `;` in a literal, a scalar `replace(…)`, a leading
/// comment and an identifier holding a keyword are all reads.
#[tokio::test]
async fn reads_that_only_mention_a_write_run() {
    let ctx = explorer_ctx().await;
    for query in [
        "SELECT * FROM impresspress__admin__audit_logs WHERE action LIKE '%delete%'",
        "SELECT replace(name, '/b/', '') AS n FROM impresspress__admin__roles",
        "SELECT 'a;b' x",
        "-- today's roles\r\nSELECT * FROM impresspress__admin__roles",
        "SELECT name AS last_update, id AS delete_at FROM impresspress__admin__roles",
        "SELECT* FROM impresspress__admin__audit_logs",
    ] {
        let (status, body) = run_json(&ctx, query).await;
        assert_eq!(status, 200, "{query}: {body}");
        let html = run_editor(&ctx, query).await;
        assert!(
            !html.contains("not allowed") && !html.contains("Query error"),
            "{query}: {html}"
        );
    }
}

#[tokio::test]
async fn nothing_to_run_says_so() {
    let ctx = explorer_ctx().await;
    for query in ["", "  \n", ";", "-- only a comment", "/* a */ -- b"] {
        let (status, body) = run_json(&ctx, query).await;
        assert_eq!(status, 400, "{query:?}: {body}");
        assert!(body.contains("Enter a query to run"), "{query:?}: {body}");
        let html = run_editor(&ctx, query).await;
        assert!(html.contains("Enter a query to run"), "{query:?}: {html}");
    }
}

/// The editor takes a long query whole and shows why it is refused. With a
/// `maxlength` the browser would cut a paste, and what is left could run.
#[tokio::test]
async fn an_over_long_query_is_refused_and_not_cut() {
    const REFUSAL: &str = "This query is too long for the SQL editor (limit 100 KB)";
    let ctx = explorer_ctx().await;
    let query = format!("SELECT 1 -- {}", "x".repeat(150_000));
    let (status, body) = run_json(&ctx, &query).await;
    assert_eq!(status, 400, "{body}");
    assert!(body.contains(REFUSAL), "{body}");
    let html = run_editor(&ctx, &query).await;
    assert!(html.contains(REFUSAL), "{html}");

    let mut page = admin_msg("retrieve", "/b/admin/database");
    page.set_meta("req.query.tab", "sql");
    let out = ctx.dispatch_resolved(page).await;
    let parts = wafer_block::http_codec::collect_http_response(out).await;
    let page = String::from_utf8_lossy(&parts.body);
    let editor = &page[page.find("<textarea").expect("the SQL editor")..];
    let tag = &editor[..editor.find('>').expect("a closed tag")];
    assert!(tag.contains("name=\"query\""), "{tag}");
    assert!(!tag.contains("maxlength"), "{tag}");
}
