//! User-facing UI pages for the impresspress/vector block.
//!
//! Pure render helpers live alongside async handlers; helpers are
//! unit-tested directly without `Context`.

use maud::{html, Markup};
use wafer_core::clients::vector as vclient;
use wafer_run::{context::Context, Message, OutputStream, WaferError};

use super::service::{display_index_name, vector_backend_available, IndexRow};
use crate::{
    ui::{
        self,
        components::{
            self, Action, ActionTarget, BadgeVariant, Card, DataTable, HeaderAction, TableCol,
            TableRow,
        },
        icons,
        shell::Crumb,
        templates::{detail_page, list_page, DetailMeta},
    },
    util::url_path_encode,
};

/// htmx-friendly success render for `POST /b/vector/api/indexes` — re-loads
/// the index list so the modal's swap shows the new row.
///
/// The list alone: the create form swaps this over `#vector-index-list`
/// (`outerHTML`), and the modal it was submitted from lives next to that list,
/// not in it. It used to carry the modal too, so every index created added
/// one more `<dialog id="create-vector-index">` to the page.
pub async fn render_index_list_fragment(ctx: &dyn Context) -> Result<Markup, WaferError> {
    let rows = super::service::list_index_rows(ctx).await?;
    // The create form only exists where the backend does, so the list it
    // swaps is the one with a backend behind it.
    Ok(html! {
        div #vector-index-list { (render_index_list_table(&rows, true)) }
    })
}

/// Modal markup for creating a vector index. Always shipped pre-rendered
/// next to the index list; the topbar's primary action opens it by declaring
/// `data-action="modal-open" data-modal-target="create-vector-index"`, which
/// the delegated listener in `ui/assets/chrome.js` reads.
pub fn render_create_index_modal() -> Markup {
    crate::ui::components::modal(
        "create-vector-index",
        "Create vector index",
        html! {
            form hx-post="/b/vector/api/indexes" hx-target="#vector-index-list" hx-swap="outerHTML" {
                div .form-group {
                    label .form-label .required for="vec-name" { "Name" }
                    input .form-input type="text" #vec-name name="name" placeholder="e.g. docs" required autofocus;
                }
                div .form-group {
                    label .form-label for="vec-model" { "Embedding model" }
                    input .form-input type="text" #vec-model name="model" placeholder="(default — leave blank)";
                }
                div .form-group {
                    label .form-label .checkbox-inline {
                        input type="checkbox" name="keyword_search" value="on";
                        " Enable keyword (full-text) search alongside vectors"
                    }
                }
                (crate::ui::components::modal_footer(html! {
                    (crate::ui::components::modal_cancel())
                    (Action::primary("Create", ActionTarget::Submit { form: None }).render())
                }))
            }
        },
    )
}

const INDEX_COLUMNS: [TableCol<'static>; 5] = [
    TableCol::new("Name").primary(),
    TableCol::new("Model"),
    TableCol::new("Dimensions"),
    TableCol::new("Vectors"),
    TableCol::new("Keyword search"),
];

/// The "Create index" trigger: one label and one target, which both of its
/// renderings take — the topbar's primary ([`create_index_action`]) and the
/// empty list's secondary ([`create_index_secondary`]).
const CREATE_INDEX: (&str, ActionTarget<'static>) =
    ("Create index", ActionTarget::Modal("create-vector-index"));

/// The trigger as the topbar's primary action, where a backend exists.
fn create_index_action() -> HeaderAction<'static> {
    let (label, target) = CREATE_INDEX;
    HeaderAction::new(label, target).icon(icons::plus())
}

/// The trigger as the empty list's call to action: a secondary, because the
/// header already offers it as the page's primary (layout rule 9).
fn create_index_secondary() -> Markup {
    let (label, target) = CREATE_INDEX;
    Action::secondary(label, target)
        .icon(icons::plus())
        .render()
}

/// "Yes" / "No" for an index's keyword search: positive when on, neutral
/// when off.
fn keyword_badge(on: bool) -> Markup {
    if on {
        components::badge(BadgeVariant::Success, "Yes")
    } else {
        components::badge(BadgeVariant::Secondary, "No")
    }
}

/// The index list, each row linking to its detail page.
///
/// With no index there are two different pages: a deployment that can create
/// one gets the empty state and its "Create index"; one with no vector
/// backend (`backend_available == false`) renders nothing here, because the
/// page's callout already says why there are none and what would change
/// that — a second "No vector indexes yet" under it would only repeat it,
/// and offer nothing to do.
pub fn render_index_list_table(rows: &[IndexRow], backend_available: bool) -> Markup {
    let names: Vec<&str> = rows.iter().map(|r| display_index_name(&r.name)).collect();
    let table = DataTable::new(&INDEX_COLUMNS)
        .rows(
            rows.iter()
                .zip(&names)
                .map(|(r, display)| {
                    TableRow::new(vec![
                        html! { (display) },
                        html! { (r.model) },
                        html! { (r.dimensions) },
                        html! { (vector_count_text(r.vector_count)) },
                        keyword_badge(r.keyword_search),
                    ])
                })
                .collect(),
        )
        .row_href(|i| Some(format!("/b/vector/{}/", url_path_encode(names[i]))));
    if backend_available {
        table
            .empty(components::empty_state(
                icons::database(),
                "No vector indexes yet",
                "An index stores embeddings for search. Create one to start adding documents.",
                Some(create_index_secondary()),
            ))
            .render()
    } else {
        table.render()
    }
}

/// A vector count as the tables show it: the number, or `—` when there is
/// none to report (no vector backend, or no such index in it).
fn vector_count_text(count: Option<u64>) -> String {
    count.map_or_else(|| "—".to_string(), |n| n.to_string())
}

const SCHEMA_COLUMNS: [TableCol<'static>; 2] =
    [TableCol::new("Column").primary(), TableCol::new("Type")];

/// Render the body of an index detail page: the Schema card (the storage
/// table's introspected columns) and, in the detail rail beside it, the
/// index's key facts (vector count, dimensions, model, keyword search, and
/// the storage table the columns belong to). Pure helper so the markup can be
/// unit-tested without spinning a `Context`.
///
/// The Schema card is flush: its table is the card's one card-level surface.
/// With no columns to show (no vector backend in this build, or none
/// reported for the index) it holds a one-line note instead.
pub fn render_index_detail_body(row: &IndexRow, schema_cols: &[(String, String)]) -> Markup {
    let schema = Card::titled(
        "Schema",
        DataTable::new(&SCHEMA_COLUMNS)
            .rows(
                schema_cols
                    .iter()
                    .map(|(n, t)| TableRow::new(vec![html! { code { (n) } }, html! { (t) }]))
                    .collect(),
            )
            .empty_note("No columns to show.")
            .render(),
    )
    .flush()
    .render();
    let model = if row.model.is_empty() {
        "Default"
    } else {
        row.model.as_str()
    };
    // No hero: the index's name is the page title, and the topbar's
    // subtitle already gives its model and dimensions.
    detail_page(
        None,
        vec![schema],
        vec![
            DetailMeta {
                key: "Vectors",
                value: html! { (vector_count_text(row.vector_count)) },
            },
            DetailMeta {
                key: "Dimensions",
                value: html! { (row.dimensions) },
            },
            DetailMeta {
                key: "Model",
                value: html! { (model) },
            },
            DetailMeta {
                key: "Keyword search",
                value: keyword_badge(row.keyword_search),
            },
            DetailMeta {
                key: "Storage table",
                value: html! { code { (components::breakable_id(&row.name)) } },
            },
        ],
    )
}

/// GET `/b/vector/` — admin-facing index listing.
///
/// Reads the per-index metadata registry (`impresspress__vector__registry`)
/// and decorates each row with a live vector count from the underlying
/// `_meta` table. "No vector indexes yet" is what a deployment with none
/// renders, so a registry that could not be read fails the page instead of
/// borrowing that sentence.
pub async fn index_list_page(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let rows = match super::service::list_index_rows(ctx).await {
        Ok(rs) => rs,
        Err(e) => {
            return ui::shell_error_page(
                ctx,
                msg,
                list_shell(),
                None,
                ui::BackLink::ADMIN_DASHBOARD,
                e,
                "vector index list page: registry read failed",
            )
            .await
        }
    };

    // Native impresspress doesn't ship a `wafer-run/vector` backend block —
    // creating/upserting against an index would 500 with "block not found".
    // Detect the missing backend at page render so we can hide the Create
    // button and surface an actionable callout instead of letting the user
    // hit a generic htmx error. Single-sourced with the JSON API's own
    // backend-availability gate (`pages.rs`) via `service::vector_backend_available`.
    let backend_available = vector_backend_available(ctx);

    let body = list_page(
        None,
        html! {
            @if !backend_available {
                (components::callout(
                    components::CalloutTone::Warning,
                    "Vector backend not available",
                    html! {
                        p {
                            "The "
                            code .callout__code { "wafer-run/vector" }
                            " block isn't registered in this build, so indexes can't be created or queried here. Use the browser-WASM build (with "
                            code .callout__code { "impresspress-web" }
                            ") or wire a vector service via your runtime config."
                        }
                    },
                    None,
                ))
            }
            div #vector-index-list { (render_index_list_table(&rows, backend_available)) }
            @if backend_available {
                (render_create_index_modal())
            }
        },
        None,
    );

    let shell = list_shell();
    let shell = if backend_available {
        shell.primary_action(create_index_action())
    } else {
        shell
    };
    ui::shell_page(ctx, msg, shell, body).await
}

/// The index list's chrome — its page and its error page share it.
fn list_shell() -> ui::Shell<'static> {
    ui::Shell::admin("Vector indexes", "Vector indexes")
        .subtitle("Per-index counts, model, dimensions")
}

/// A detail page's chrome: the index's name under its list.
fn detail_shell(display: &str) -> ui::Shell<'_> {
    ui::Shell::admin(display, display).trail(vec![
        Crumb {
            label: "Vector indexes",
            href: Some("/b/vector/"),
        },
        Crumb {
            label: display,
            href: None,
        },
    ])
}

/// Where a detail page's error sends the operator.
const BACK_TO_INDEXES: ui::BackLink<'static> = ui::BackLink {
    label: "Back to Vector indexes",
    href: "/b/vector/",
};

/// GET `/b/vector/{name}/` — admin-facing single-index detail page.
///
/// Validates the user-facing index name, resolves it to its prefixed
/// storage name, and looks up the registry row + meta-table count via
/// `service::get_index_row`. Schema columns are introspected from the
/// `_meta` table — empty on a fresh DB, in which case the helper omits
/// the schema table. An invalid name or a missing row goes to
/// `ui::not_found_response`; a registry read that failed is not a missing
/// row and answers through `crud::db_error_page`.
pub async fn index_detail_page(ctx: &dyn Context, msg: &Message, name: &str) -> OutputStream {
    if super::service::validate_index_name(name).is_err() {
        return ui::not_found_response(ctx, msg).await;
    }
    let storage_name = super::service::prefixed_index_name(name);

    let row = match super::service::get_index_row(ctx, &storage_name).await {
        Ok(Some(r)) => r,
        Ok(None) => return ui::not_found_response(ctx, msg).await,
        Err(e) => {
            return ui::shell_error_page(
                ctx,
                msg,
                detail_shell(name),
                None,
                BACK_TO_INDEXES,
                e,
                "vector index detail page: registry read failed",
            )
            .await
        }
    };

    // Real column state of the meta table via the typed `vector.describe_index`
    // op (WRAP-authorized on the index). A missing index (`exists: false`) or
    // a runtime with no vector backend has no columns to show; a refused
    // describe is answered, not drawn as an empty schema.
    let schema_cols: Vec<(String, String)> = if vector_backend_available(ctx) {
        match vclient::describe_index(ctx, &storage_name).await {
            Ok(d) => d
                .columns
                .into_iter()
                .map(|c| (c.name, c.sql_type))
                .collect(),
            Err(e) => {
                return ui::shell_error_page(
                    ctx,
                    msg,
                    detail_shell(name),
                    None,
                    BACK_TO_INDEXES,
                    e,
                    "vector index detail page: describe_index failed",
                )
                .await
            }
        }
    } else {
        Vec::new()
    };

    let display = display_index_name(&row.name);
    let subtitle = format!(
        "{} · {} dimensions",
        if row.model.is_empty() {
            "Default model"
        } else {
            row.model.as_str()
        },
        row.dimensions
    );

    let body = render_index_detail_body(&row, &schema_cols);
    ui::shell_page(ctx, msg, detail_shell(display).subtitle(&subtitle), body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index(name: &str, model: &str, dims: u32, count: u64, kw: bool) -> IndexRow {
        IndexRow {
            name: name.into(),
            model: model.into(),
            dimensions: dims,
            vector_count: Some(count),
            keyword_search: kw,
        }
    }

    #[test]
    fn render_index_list_table_renders_rows_and_empty_state() {
        let empty = render_index_list_table(&[], true).into_string();
        assert!(
            empty.contains("No vector indexes yet"),
            "missing empty hint: {empty}"
        );
        assert!(
            empty.contains(concat!(
                r#"<div class="empty__action"><button class="btn btn--secondary" type="button" "#,
                r#"data-action="modal-open" data-modal-target="create-vector-index"><svg"#
            )),
            "the empty list repeats the header's Create index as a secondary: {empty}"
        );

        let rows = vec![sample_index("docs", "fastembed", 384, 1234, true)];
        let html = render_index_list_table(&rows, true).into_string();
        assert!(html.contains("docs"), "missing index name");
        assert!(html.contains("fastembed"), "missing model");
        assert!(html.contains("384"), "missing dimensions");
        assert!(html.contains("1234"), "missing count");
    }

    #[test]
    fn render_index_list_table_strips_storage_prefix() {
        let row = sample_index("impresspress__vector__docs", "fastembed", 384, 0, false);
        let html = render_index_list_table(&[row], true).into_string();
        assert!(html.contains(">docs<"), "prefix not stripped: {html}");
        assert!(
            !html.contains("impresspress__vector__"),
            "raw prefix leaked"
        );
    }

    /// Without a backend the page's callout explains the empty list; the
    /// table adds no second empty state under it.
    #[test]
    fn an_empty_list_without_a_backend_renders_no_empty_state() {
        let html = render_index_list_table(&[], false).into_string();
        assert!(!html.contains("No vector indexes yet"), "{html}");
        assert!(!html.contains("create-vector-index"), "{html}");
    }

    /// Each row opens its index's detail page.
    #[test]
    fn each_row_links_to_its_detail_page() {
        let row = sample_index("impresspress__vector__docs", "fastembed", 384, 3, true);
        let html = render_index_list_table(&[row], true).into_string();
        assert!(html.contains(r#"<a href="/b/vector/docs/""#), "{html}");
        assert!(html.contains("data-table__row--linked"), "{html}");
        assert!(
            html.contains(r#"<span class="badge badge-success">Yes</span>"#),
            "{html}"
        );
    }

    #[test]
    fn render_index_detail_body_includes_count_and_model() {
        let row = IndexRow {
            name: "impresspress__vector__docs".into(),
            model: "fastembed".into(),
            dimensions: 384,
            vector_count: Some(42),
            keyword_search: true,
        };
        let schema_cols = vec![
            ("id".to_string(), "TEXT".to_string()),
            ("vector".to_string(), "BLOB".to_string()),
        ];
        let html = render_index_detail_body(&row, &schema_cols).into_string();

        assert!(html.contains("42"), "missing vector count");
        assert!(html.contains("fastembed"), "missing model");
        assert!(html.contains("384"), "missing dimensions");
        assert!(
            html.contains("impresspress__<wbr>vector__<wbr>docs"),
            "missing storage table name"
        );
        assert!(html.contains("vector"), "missing column name");
        assert!(html.contains("BLOB"), "missing column type");
    }

    /// The schema is a flush card around its table, beside the rail that
    /// names the storage table; with no columns it is a note.
    #[test]
    fn the_schema_is_a_flush_card_beside_the_rail() {
        let row = sample_index("impresspress__vector__docs", "fastembed", 384, 1, true);
        let cols = vec![("id".to_string(), "TEXT".to_string())];
        let html = render_index_detail_body(&row, &cols).into_string();
        assert!(
            html.contains(concat!(
                r#"<div class="detail-body__main"><section class="card card--flush">"#,
                r#"<header class="card__head"><div><h2 class="card__title">Schema</h2></div></header>"#,
                r#"<div class="card__body"><div class="data-table">"#
            )),
            "{html}"
        );
        assert!(
            html.contains(r#"<dt>Storage table</dt><dd><code>impresspress__<wbr>vector__<wbr>docs</code></dd>"#),
            "{html}"
        );
        assert!(
            crate::test_support::dom::card_level_inside_card(&html).is_empty(),
            "{html}"
        );
        let empty = render_index_detail_body(&row, &[]).into_string();
        assert!(
            empty.contains(
                r#"<div class="card__body"><p class="empty-note">No columns to show.</p></div>"#
            ),
            "{empty}"
        );
    }

    /// The create dialog's submit is its own primary, drawn by `Action`.
    #[test]
    fn the_create_dialog_submits_with_its_one_primary() {
        let html = render_create_index_modal().into_string();
        assert!(
            html.contains(r#"<button class="btn btn--primary" type="submit">Create</button>"#),
            "{html}"
        );
    }

    #[test]
    fn render_index_detail_body_keyword_badge_off() {
        let row = IndexRow {
            name: "x".into(),
            model: "fastembed".into(),
            dimensions: 16,
            vector_count: Some(0),
            keyword_search: false,
        };
        let html = render_index_detail_body(&row, &[]).into_string();
        assert!(html.contains("No"), "keyword badge missing for kw=false");
    }
}

#[cfg(test)]
mod integration_tests {
    use std::{collections::HashMap, sync::Arc};

    use serde_json::json;
    use wafer_block::{
        core_types::{LifecycleEvent, WaferError},
        types::BlockInfo,
        Block,
    };
    use wafer_core::clients::database as db;
    use wafer_run::{ErrorCode, InputStream};

    use super::*;
    use crate::test_support::{admin_msg, output_html, TestContext};

    /// Minimal `wafer-run/vector` stand-in answering `vector.describe_index`
    /// with the columns of the `_meta` fixture table and `vector.count` by
    /// counting that same fixture table. The TestContext's database service
    /// owns a private in-memory connection, so a real `SqliteVecService`
    /// can't see fixture tables; the real describe/count behavior is covered
    /// upstream by wafer-run's sqlite behavior tests and handler
    /// authorization suites. This fake keeps the page-rendering assertions
    /// meaningful: the rendered count still traces back to the seeded row.
    ///
    /// It counts on the database service itself, as a vector backend reads
    /// its own store — not through `wafer-run/database`, where the read would
    /// be authorized as `wafer-run/vector`, which owns no such table.
    struct FakeVectorBlock {
        store: Arc<dyn wafer_core::interfaces::database::service::DatabaseService>,
        /// Answer `vector.describe_index` with an internal fault.
        describe_fails: bool,
    }

    impl FakeVectorBlock {
        fn over(ctx: &TestContext) -> Arc<Self> {
            Arc::new(Self {
                store: ctx.database_service(),
                describe_fails: false,
            })
        }

        /// A backend whose `describe_index` breaks — the detail page's 500.
        fn failing_describe(ctx: &TestContext) -> Arc<Self> {
            Arc::new(Self {
                store: ctx.database_service(),
                describe_fails: true,
            })
        }
    }

    #[wafer_block::wafer_async_trait]
    impl Block for FakeVectorBlock {
        fn info(&self) -> BlockInfo {
            BlockInfo::new("wafer-run/vector", "0.0.1", "vector@v1", "test fake")
        }

        async fn handle(
            &self,
            _ctx: &dyn Context,
            msg: Message,
            input: InputStream,
        ) -> OutputStream {
            match msg.kind.as_str() {
                "vector.count" => {
                    let body = match input.collect_to_bytes().await {
                        Ok(bytes) => bytes,
                        Err(e) => return OutputStream::error(e),
                    };
                    let req: wafer_block::wire::vector::CountRequest =
                        wafer_block::codec::decode(&body).expect("decode count request");
                    let count = self
                        .store
                        .count(&format!("{}_meta", req.index), &[])
                        .await
                        .expect("count fixture _meta table") as u64;
                    let resp = wafer_block::wire::vector::CountResponse { count };
                    OutputStream::respond(
                        wafer_block::codec::encode(&resp).expect("encode count response"),
                    )
                }
                "vector.describe_index" if self.describe_fails => OutputStream::error(
                    WaferError::new(ErrorCode::Internal, "describe_index broke"),
                ),
                "vector.describe_index" => {
                    let resp = wafer_block::wire::vector::DescribeIndexResponse {
                        exists: true,
                        columns: [
                            ("id", "TEXT"),
                            ("vector_id", "TEXT"),
                            ("created_at", "TEXT"),
                            ("updated_at", "TEXT"),
                        ]
                        .into_iter()
                        .map(|(name, sql_type)| wafer_block::wire::vector::ColumnInfo {
                            name: name.into(),
                            sql_type: sql_type.into(),
                        })
                        .collect(),
                        keyword_search: true,
                    };
                    OutputStream::respond(
                        wafer_block::codec::encode(&resp).expect("encode describe response"),
                    )
                }
                other => OutputStream::error(WaferError::new(
                    ErrorCode::Unimplemented,
                    format!("FakeVectorBlock has no handler for '{other}'"),
                )),
            }
        }

        async fn lifecycle(
            &self,
            _ctx: &dyn Context,
            _e: LifecycleEvent,
        ) -> Result<(), WaferError> {
            Ok(())
        }
    }

    /// Seed one row in the vector registry plus the matching `_meta` table
    /// so the listing has both a registry entry and a vector count to show.
    async fn seed_docs_index(ctx: &TestContext) {
        // Staged from the fixture's own frame: the `_meta` table is the
        // vector backend's, which creates it through raw DDL.
        let ctx = &ctx.fixture();
        // Registry row, written as `pages::create_index` writes it: an
        // `upsert` on the name, which stamps nothing (a `db::create` would
        // stamp `created_at`, a column the registry does not have).
        db::upsert(
            ctx,
            "impresspress__vector__registry",
            vec![
                (
                    "prefixed_name".to_string(),
                    json!("impresspress__vector__docs"),
                ),
                ("model".to_string(), json!("fastembed")),
                ("dimensions".to_string(), json!(384)),
                ("keyword_search".to_string(), json!(1)),
            ],
            vec!["prefixed_name".to_string()],
            wafer_block::wire::database::OnConflict::SetColumns(vec![
                "model".to_string(),
                "dimensions".to_string(),
                "keyword_search".to_string(),
            ]),
        )
        .await
        .expect("seed registry row");

        // Per-index `_meta` table — created on demand in production by the
        // upstream `wafer-run/vector` runtime block via `vclient::create_index`
        // (see vector/migrations/mod.rs header). The runtime no longer
        // auto-creates tables on first insert, so the test materialises it
        // explicitly with the columns `FakeVectorBlock`'s count/describe
        // arms expect.
        db::exec_raw(
            ctx,
            "CREATE TABLE IF NOT EXISTS impresspress__vector__docs_meta (id TEXT PRIMARY KEY, vector_id TEXT, created_at TEXT, updated_at TEXT)",
            &[],
        )
        .await
        .expect("create _meta table");
        let mut meta_row: HashMap<String, serde_json::Value> = HashMap::new();
        meta_row.insert("vector_id".into(), json!("v1"));
        db::create(ctx, "impresspress__vector__docs_meta", meta_row)
            .await
            .expect("seed meta row");
    }

    #[tokio::test]
    async fn index_list_page_renders_admin_view() {
        let mut ctx = TestContext::with_vector().await;
        // Counts now flow through the vector service (`vclient::count`),
        // so the list page needs the backend block registered to see a
        // non-zero count.
        let fake = FakeVectorBlock::over(&ctx);
        ctx.register_block("wafer-run/vector", fake);
        seed_docs_index(&ctx).await;

        let msg = admin_msg("retrieve", "/b/vector/");
        let resp = index_list_page(&ctx, &msg).await;
        let body = output_html(resp).await;

        assert!(
            body.contains("Vector indexes"),
            "missing page header: {body}"
        );
        assert!(body.contains(">docs<"), "seeded row missing: {body}");
        assert!(body.contains("fastembed"), "missing model column: {body}");
        // The count cell is rendered as `<td data-label="Vectors">1</td>`.
        // Asserting the exact substring proves the count traces through
        // `vclient::count` back to the seeded row (a broken index name or
        // an unregistered backend would silently render 0).
        assert!(
            body.contains(r#"data-label="Vectors">1<"#),
            "vector count cell should show 1, got: {body}"
        );
    }

    #[tokio::test]
    async fn index_list_page_has_no_count_without_backend() {
        // No `wafer-run/vector` block registered: there is no count to
        // report, so the cell says so (`—`) instead of claiming 0 vectors
        // or erroring the whole listing.
        let ctx = TestContext::with_vector().await;
        seed_docs_index(&ctx).await;

        let msg = admin_msg("retrieve", "/b/vector/");
        let resp = index_list_page(&ctx, &msg).await;
        let body = output_html(resp).await;

        assert!(body.contains(">docs<"), "seeded row missing: {body}");
        assert!(
            body.contains(r#"data-label="Vectors">—<"#),
            "vector count cell should say there is no count, got: {body}"
        );
    }

    /// No registry table at all and no vector backend: the page falls
    /// through cleanly to the callout saying why there are no indexes — and
    /// only that, not also an empty state offering nothing to do.
    #[tokio::test]
    async fn index_list_page_without_a_backend_shows_only_the_callout() {
        let ctx = TestContext::with_vector().await;

        let msg = admin_msg("retrieve", "/b/vector/");
        let body = output_html(index_list_page(&ctx, &msg).await).await;

        assert!(
            body.contains("Vector backend not available"),
            "missing callout: {body}"
        );
        assert!(
            !body.contains("No vector indexes yet"),
            "the callout already explains the empty list: {body}"
        );
    }

    #[tokio::test]
    async fn index_list_page_renders_empty_state_on_fresh_db() {
        // No registry table at all, a backend registered: handler must fall
        // through cleanly to the "No vector indexes yet" empty state, not
        // error out.
        let mut ctx = TestContext::with_vector().await;
        let fake = FakeVectorBlock::over(&ctx);
        ctx.register_block("wafer-run/vector", fake);

        let msg = admin_msg("retrieve", "/b/vector/");
        let resp = index_list_page(&ctx, &msg).await;
        let body = output_html(resp).await;

        assert!(
            body.contains("Vector indexes"),
            "missing page header: {body}"
        );
        assert!(
            body.contains("No vector indexes yet"),
            "missing empty state copy: {body}"
        );
        // The header's "Create index" is the page's one primary; the empty
        // state's copy is a secondary, and the dialog has its own. The
        // shared confirm dialog shows none until it asks; the shared copy
        // dialog has its Done.
        let (page, dialogs) = crate::test_support::dom::visible_primaries(&body);
        assert_eq!(page.len(), 1, "{page:?}");
        assert!(page[0].contains("Create index"), "{page:?}");
        assert_eq!(
            dialogs.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![1, 0, 1],
            "{dialogs:?}"
        );
    }

    #[tokio::test]
    async fn index_detail_page_404_for_missing() {
        let ctx = TestContext::with_vector().await;
        let mut msg = admin_msg("retrieve", "/b/vector/missing/");
        // Browser-style request → not_found_response returns the styled
        // 404 page; without text/html it returns the JSON err path which
        // panics through `output_html`.
        msg.set_meta("http.header.accept", "text/html");
        let out = index_detail_page(&ctx, &msg, "missing").await;
        let body = output_html(out).await;
        assert!(
            body.contains("Not found") || body.contains("404"),
            "expected 404 status_page: {body}"
        );
    }

    #[tokio::test]
    async fn index_detail_page_404_for_invalid_name() {
        // Names with disallowed characters never reach the database —
        // they're rejected at the route boundary by validate_index_name.
        let ctx = TestContext::with_vector().await;
        let mut msg = admin_msg("retrieve", "/b/vector/bad-name/");
        msg.set_meta("http.header.accept", "text/html");
        let out = index_detail_page(&ctx, &msg, "bad-name").await;
        let body = output_html(out).await;
        assert!(
            body.contains("Not found") || body.contains("404"),
            "expected 404 status_page: {body}"
        );
    }

    /// A detail page whose read fails is drawn inside the admin shell —
    /// its sidebar, its "Vector indexes ›" trail — with a link back to the
    /// list, not as a bare full-screen 500 whose only exit is "Go home".
    #[tokio::test]
    async fn index_detail_page_failure_renders_inside_the_shell_with_a_back_link() {
        let mut ctx = TestContext::with_vector().await;
        ctx.register_block("wafer-run/vector", FakeVectorBlock::failing_describe(&ctx));
        seed_docs_index(&ctx).await;

        let mut msg = admin_msg("retrieve", "/b/vector/docs/");
        msg.set_meta("http.header.accept", "text/html");
        let parts = wafer_block::http_codec::collect_http_response(
            index_detail_page(&ctx, &msg, "docs").await,
        )
        .await;
        let body = String::from_utf8(parts.body).expect("utf-8");
        assert_eq!(parts.status, 500, "{body}");
        assert!(
            body.contains(r#"data-nav="admin""#),
            "admin sidebar: {body}"
        );
        assert!(body.contains("status-page--in-shell"), "{body}");
        assert!(
            body.contains(r#"href="/b/vector/">Back to Vector indexes</a>"#),
            "back link to the list: {body}"
        );
        assert_eq!(
            body.matches("<h1").count(),
            1,
            "the topbar's h1 only: {body}"
        );

        // An API caller still gets the JSON error.
        let mut api = admin_msg("retrieve", "/b/vector/docs/");
        api.set_meta("http.header.accept", "application/json");
        let parts = wafer_block::http_codec::collect_http_response(
            index_detail_page(&ctx, &api, "docs").await,
        )
        .await;
        assert_eq!(parts.status, 500);
        assert!(!crate::ui::layout::is_document(&String::from_utf8_lossy(
            &parts.body
        )));
    }

    #[tokio::test]
    async fn index_detail_page_happy_path() {
        let mut ctx = TestContext::with_vector().await;
        let fake = FakeVectorBlock::over(&ctx);
        ctx.register_block("wafer-run/vector", fake);
        seed_docs_index(&ctx).await;

        let msg = admin_msg("retrieve", "/b/vector/docs/");
        let out = index_detail_page(&ctx, &msg, "docs").await;
        let body = output_html(out).await;

        assert!(
            body.contains("<dt>Vectors</dt>"),
            "missing stats label: {body}"
        );
        // seed_docs_index inserts one row in the _meta table.
        assert!(
            body.contains(">1<"),
            "vector count cell should show 1, got: {body}"
        );
        assert!(body.contains("docs"), "missing display name");
        assert!(body.contains("fastembed"), "missing model");
        assert!(
            body.contains("impresspress__<wbr>vector__<wbr>docs"),
            "missing storage table name in schema section: {body}"
        );
        assert!(
            body.contains("vector_id"),
            "schema column should render: {body}"
        );
    }
}
