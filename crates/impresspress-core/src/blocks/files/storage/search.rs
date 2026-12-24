//! Object search and recently-viewed listing.

use wafer_run::{context::Context, Message, OutputStream};

use crate::{
    blocks::{
        crud,
        files::{
            contracts::{ObjectView, RecordListView, ViewedObjectView},
            repo,
        },
    },
    http::{err_bad_request, ok_json},
};

pub(in crate::blocks::files) async fn handle_search(
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    let query = msg.query("q").to_string();
    if query.is_empty() {
        return err_bad_request("Missing search query");
    }

    let (_, page_size, offset) = msg.pagination_params(20);
    match repo::objects::search_completed(
        ctx,
        msg.user_id(),
        &query,
        page_size as u32,
        offset as i64,
    )
    .await
    {
        Ok(page) => ok_json(&RecordListView::<ObjectView>::from_page(page)),
        Err(e) => crud::db_error_internal(e, "Search failed"),
    }
}

pub(in crate::blocks::files) async fn handle_recent(
    ctx: &dyn Context,
    msg: &Message,
) -> OutputStream {
    match repo::views::list_recent_for_user(ctx, msg.user_id(), 20).await {
        Ok(page) => ok_json(&RecordListView::<ViewedObjectView>::from_page(page)),
        Err(e) => crud::db_error_internal(e, "Database error"),
    }
}

#[cfg(test)]
mod integration_tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::{
        blocks::files::FilesBlock,
        test_support::{auth_msg, output_json, TestContext},
    };

    /// Seed an object-metadata row directly (bypassing `handle_upload_object`
    /// / the real storage backend, same as `seed_bucket` does for buckets) —
    /// enough to exercise `handle_search`'s DB query.
    async fn seed_object(ctx: &TestContext, bucket: &str, key: &str, owner: &str) {
        let data = crate::util::json_map(json!({
            "bucket": bucket,
            "key": key,
            "size": 0,
            "content_type": "application/octet-stream",
            "status": "complete",
            "uploaded_by": owner,
            "uploaded_at": crate::util::now_rfc3339(),
        }));
        repo::objects::seed(ctx, data).await.expect("seed object");
    }

    fn search_result_keys(v: &serde_json::Value) -> Vec<String> {
        v.get("records")
            .and_then(|r| r.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|rec| {
                        rec.get("data")
                            .and_then(|d| d.get("key"))
                            .and_then(|k| k.as_str())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The search term is literal text: `handle_search` filters with
    /// `FilterOp::ContainsIgnoreCase`, in which no character is a wildcard.
    ///
    /// Seeds a file whose name contains `_` (`my_report.pdf`) alongside a
    /// decoy that `_` would also match as the wildcard it is in a `LIKE`
    /// pattern (`myXreport.pdf`). Exactly the underscore file is found: not
    /// both, and not neither, as a search for an escaped text would.
    #[tokio::test]
    async fn search_takes_an_underscore_literally() {
        let ctx = TestContext::with_files().await;
        seed_object(&ctx, "bucket", "my_report.pdf", "alice").await;
        // Decoy: only found if `_` is treated as a single-character wildcard
        // instead of the literal `_` it should be.
        seed_object(&ctx, "bucket", "myXreport.pdf", "alice").await;

        let mut msg = auth_msg("retrieve", "/b/storage/api/search", "alice");
        msg.set_meta("req.query.q", "my_report");

        let out = handle_search(&ctx, &msg).await;
        let keys = search_result_keys(&output_json(out).await);
        assert_eq!(
            keys,
            vec!["my_report.pdf"],
            "an underscore in the query matches only itself (got: {keys:?})"
        );
    }

    /// A text of 55 characters is searched for whole: the file whose name
    /// contains it is found, and one whose name differs in the last character
    /// is not. Asked for through the router and the block.
    #[tokio::test]
    async fn search_takes_a_text_of_55_characters() {
        let mut ctx = TestContext::with_files().await;
        ctx.register_block(FilesBlock::BLOCK_NAME, Arc::new(FilesBlock::new()));
        let text = format!("{}third-quarter", "annual-report-".repeat(3));
        assert_eq!(text.len(), 55);
        let (file, decoy) = (
            format!("2026/{text}.pdf"),
            format!("2026/{}n.pdf", &text[..54]),
        );
        for key in [&file, &decoy] {
            seed_object(&ctx, "bucket", key, "alice").await;
        }

        let mut msg = auth_msg("retrieve", "/b/storage/api/search", "alice");
        msg.set_meta("req.query.q", text);
        let found = output_json(ctx.dispatch_resolved(msg).await).await;

        assert_eq!(search_result_keys(&found), [file]);
    }
}
