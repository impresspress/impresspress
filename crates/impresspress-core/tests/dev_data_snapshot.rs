//! The data snapshot: the export allowlist's coverage, what it filters out,
//! and the typed round trip through `seed::import`.
//!
//! Gated on `block-dev` for the same reason `dev_seed.rs` is: these tests
//! use the workspace half of the block — the export side of the snapshot and
//! the `TestContext::with_dev*` fixtures — which no build without that
//! feature compiles.
//!
//! `PRODUCTS_TABLE`/`OFFERS_TABLE`/`PURCHASES_TABLE`
//! below restate table names `impresspress-core` keeps `pub(crate)` (the
//! products ones are further gated by that block's own door tests —
//! `blocks/products/tests/repo_door_test.rs` — which refuse a re-export
//! anywhere reachable from outside `repo::products`). That module owns the
//! literal strings; this is a separate compilation unit and cannot reach
//! them, so it restates the ones it needs — the same choice
//! `tests/dev_blocks.rs` already makes for `"impresspress__products__products"`.
#![cfg(feature = "block-dev")]

use std::{collections::BTreeSet, sync::Arc};

use impresspress_core::{
    blocks::{
        admin::AdminBlock,
        auth::repo::{local_credentials, users},
        dev::{
            self,
            data_snapshot::{self, DataSnapshot},
            seed::{self, SeedManifest},
            test_support::{seed_file, FakeControl, MapFetch},
        },
        products::ProductsBlock,
    },
    platform_state::{user_roles, variables},
    test_support::{
        admin_msg, anon_msg, migration_history as history, output_http_json, output_http_status,
        TestContext, WriteLog,
    },
    util::json_map,
};
use serde_json::json;
use wafer_core::{
    clients::database as db,
    interfaces::database::service::{DatabaseError, DatabaseService},
};
use wafer_run::Block;
use wafer_sql_utils::Backend;

// ---------------------------------------------------------------------------
// Table names this crate keeps private, restated here — see the module docs.
// ---------------------------------------------------------------------------

const PRODUCTS_TABLE: &str = "impresspress__products__products";
const OFFERS_TABLE: &str = "impresspress__products__offers";
const OFFER_COMPONENTS_TABLE: &str = "impresspress__products__offer_components";
const PRODUCT_VERSIONS_TABLE: &str = "impresspress__products__product_versions";
const CHECKOUT_PRESETS_TABLE: &str = "impresspress__products__checkout_presets";
const PRODUCTS_VARIABLES_TABLE: &str = "impresspress__products__variables";
const PURCHASES_TABLE: &str = "impresspress__products__purchases";
const LINE_ITEMS_TABLE: &str = "impresspress__products__line_items";

// ---------------------------------------------------------------------------
// Coverage: every declared table has a decision.
// ---------------------------------------------------------------------------

/// The tables a fresh install of the three blocks has: admin's list, then
/// auth's and products', each applied to an empty SQLite database through
/// the real runner in boot order (admin first, as every target applies it),
/// and read back from the migrated schema. That is the ground truth of what
/// tables exist: whatever the files create, rebuild, rename or drop, in the
/// order the runner runs them, with nothing to re-derive from the SQL text.
///
/// This is why the coverage test below does not need (and, for auth, has no
/// other way to get) a `BlockInfo.collections`-style list: `BlockInfo`'s own
/// list is advisory (see the comment on `products/mod.rs`'s `.collections`
/// call) and, as this test caught once already, can fall behind a table a
/// migration created — `impresspress__products__stripe_events` (migration
/// `003_stripe_events`) was never added to `ProductsBlock::info().collections`
/// at all. A table the migrated schema has cannot hide from it the way it
/// could from a hand-kept list.
///
/// SQLite only. The export and import run on SQLite, D1 and the browser's
/// SQLite, never on PostgreSQL, and the two dialects' lists building the
/// same tables is the business of the migration-history lanes, which
/// compare every block's PostgreSQL install with its upgrades.
async fn tables_a_fresh_install_has() -> BTreeSet<String> {
    let products = ProductsBlock::new().info().name;
    let order = [
        impresspress_core::blocks::admin::ADMIN_BLOCK_ID,
        impresspress_core::blocks::auth::AUTH_BLOCK_ID,
        products.as_str(),
    ];
    // `blocks()` lists admin first, as every target applies it.
    let blocks: Vec<_> = history::blocks()
        .into_iter()
        .filter(|m| order.contains(&m.block))
        .collect();
    assert_eq!(
        blocks.iter().map(|m| m.block).collect::<Vec<_>>(),
        order,
        "the three blocks, admin first"
    );
    let db: Arc<dyn DatabaseService> = Arc::new(
        wafer_block_sqlite::service::SQLiteDatabaseService::open_in_memory().expect("open sqlite"),
    );
    for result in history::apply_fresh_blocks(&db, Backend::Sqlite, &blocks).await {
        result.unwrap_or_else(|e| panic!("a fresh install failed: {e}"));
    }
    history::Schema::read(&db, Backend::Sqlite)
        .await
        .expect("read the migrated schema")
        .tables
        .into_keys()
        .collect()
}

/// Every name `TABLE_ALLOWLIST` and `TABLE_EXCLUDED` decide on.
fn decided() -> BTreeSet<&'static str> {
    data_snapshot::TABLE_ALLOWLIST
        .iter()
        .map(|(table, _)| *table)
        .chain(data_snapshot::TABLE_EXCLUDED.iter().copied())
        .collect()
}

#[tokio::test]
async fn every_declared_table_of_the_three_blocks_has_an_export_decision() {
    let mut declared: BTreeSet<String> = tables_a_fresh_install_has().await;
    // Cross-checked, not replaced, against the two feature blocks' own
    // advisory `BlockInfo.collections` — a table one of them lists that no
    // migration actually creates would be exactly the "declared but not
    // real" mirror image of the `stripe_events` gap the migrated schema
    // exists to catch, and belongs in this failure too.
    for info in [ProductsBlock::new().info(), AdminBlock::new().info()] {
        declared.extend(info.collections.iter().map(|c| c.name.clone()));
    }
    assert!(
        declared.len() > 40,
        "the fresh install has {} tables — it lost its way",
        declared.len()
    );

    let decided = decided();
    let undecided: Vec<&String> = declared
        .iter()
        .filter(|table| !decided.contains(table.as_str()))
        .collect();
    assert!(
        undecided.is_empty(),
        "tables with no export decision: {undecided:?} — add each to TABLE_ALLOWLIST or \
         TABLE_EXCLUDED deliberately"
    );
}

/// The converse: every decision names a table a fresh install has. A
/// decision about a table no migration leaves behind (one a migration
/// dropped, or a misspelling) is dead, and says something false about the
/// schema.
#[tokio::test]
async fn every_export_decision_names_a_table_a_fresh_install_has() {
    let tables = tables_a_fresh_install_has().await;
    let dead: Vec<&str> = decided()
        .into_iter()
        .filter(|table| !tables.contains(*table))
        .collect();
    assert!(
        dead.is_empty(),
        "TABLE_ALLOWLIST or TABLE_EXCLUDED names tables a fresh install does not have: \
         {dead:?} — remove each"
    );
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// `ctx` running as `impresspress/dev`, the block whose code the snapshot
/// is, in a deployment carrying the grants its consumer hands
/// `ImpresspressBuilder::wrap_grants` ([`dev::wrap_grants`]). What the
/// export reads and the import writes is authorized against exactly those.
fn as_dev(ctx: &TestContext) -> TestContext {
    let mut dev = ctx.fixture();
    dev.add_deployment_grants(dev::wrap_grants());
    dev.running_as(dev::BLOCK_NAME)
}

/// Insert one row directly, honoring the supplied `id` — the same
/// direct-write pattern `blocks::products::tests::harness::seed` uses inside
/// the crate, reimplemented here because that helper is `#[cfg(test)]`
/// private to `impresspress-core` and this file is a separate crate.
async fn seed_row(ctx: &TestContext, table: &str, id: &str, data: serde_json::Value) {
    let mut map = json_map(data);
    map.insert("id".to_string(), serde_json::Value::String(id.to_string()));
    db::create(&ctx.fixture(), table, map)
        .await
        .unwrap_or_else(|e| panic!("seed into {table} failed: {} ({:?})", e.message, e.code));
}

/// One active product with an offer, one purchase against it, and one
/// sensitive admin variable alongside a non-sensitive one. Returns the
/// seeded owner's user id.
async fn seed_product_and_order(ctx: &TestContext) -> String {
    let user_id = "user_owner".to_string();
    seed_row(
        ctx,
        users::TABLE,
        &user_id,
        json!({
            "email": "owner@example.com",
            "display_name": "Owner",
            "email_verified": true,
        }),
    )
    .await;

    seed_row(
        ctx,
        PRODUCTS_TABLE,
        "prod_widget",
        json!({
            "name": "Widget",
            "status": "active",
            "created_by": user_id,
            // Provider-linkage columns, deliberately non-default here:
            // `export_carries_products_but_never_secrets_or_orders` asserts
            // these come back reset (see `data_snapshot::reset_provider_linkage`).
            "stripe_product_id": "prod_stripe_source_owns_this",
            "seller_account_id": "seller_source_owns_this",
        }),
    )
    .await;

    seed_row(
        ctx,
        OFFERS_TABLE,
        "offer_standard",
        json!({
            "product_id": "prod_widget",
            "name": "Standard",
            "stripe_product_id": "prod_stripe_source_owns_this",
            "stripe_price_id": "price_source_owns_this",
            "sync_status": "synced",
        }),
    )
    .await;

    seed_row(
        ctx,
        OFFER_COMPONENTS_TABLE,
        "component_base",
        json!({
            "offer_id": "offer_standard",
            "component_key": "base",
            "label": "Base",
            "stripe_price_id": "price_component_source_owns_this",
        }),
    )
    .await;

    seed_row(
        ctx,
        PURCHASES_TABLE,
        "purchase_1",
        json!({ "user_id": user_id }),
    )
    .await;

    seed_row(
        ctx,
        user_roles::TABLE,
        "role_owner_admin",
        json!({ "user_id": user_id, "role": "admin" }),
    )
    .await;

    // Never exported: the `sensitive` flag is set.
    seed_row(
        ctx,
        variables::TABLE,
        "var_secret",
        json!({
            "key": "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD",
            "value": "hunter2",
            "sensitive": true,
        }),
    )
    .await;
    // Exported: ordinary site config.
    seed_row(
        ctx,
        variables::TABLE,
        "var_public",
        json!({
            "key": "WAFER_RUN_SHARED__APP_NAME",
            "value": "Acme Shop",
            "sensitive": false,
        }),
    )
    .await;
    // Never exported: `IMPRESSPRESS_`-prefixed, even with a clear flag —
    // CLAUDE.md reserves that prefix for infrastructure config.
    seed_row(
        ctx,
        variables::TABLE,
        "var_infra",
        json!({
            "key": "IMPRESSPRESS_INTERNAL_FLAG",
            "value": "true",
            "sensitive": false,
        }),
    )
    .await;

    user_id
}

// ---------------------------------------------------------------------------
// export()
// ---------------------------------------------------------------------------

#[tokio::test]
async fn export_carries_products_but_never_secrets_or_orders() {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    seed_product_and_order(&ctx).await;

    let snap = data_snapshot::export(&as_dev(&ctx)).await.unwrap();

    assert_eq!(snap.tables[PRODUCTS_TABLE].len(), 1);
    assert!(!snap.tables.contains_key(PURCHASES_TABLE));

    let vars = &snap.tables[variables::TABLE];
    assert_eq!(
        vars.len(),
        1,
        "the sensitive and IMPRESSPRESS_-prefixed variables are filtered out at export"
    );
    assert!(vars.iter().all(|v| v["sensitive"] != json!(true)
        && !v["key"].as_str().unwrap().starts_with("IMPRESSPRESS_")));
    assert!(!vars
        .iter()
        .any(|v| v["key"] == "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD"));
    // The vacuous half of the check above, made real: the row really was
    // seeded, and really is absent, not merely never present to begin with.
    assert!(!vars
        .iter()
        .any(|v| v["key"] == "IMPRESSPRESS_INTERNAL_FLAG"));

    // Provider-linkage columns come back reset — this destination has no
    // Stripe account the source's ids belong to.
    let product = &snap.tables[PRODUCTS_TABLE][0];
    assert_eq!(product["stripe_product_id"], json!(""));
    assert_eq!(product["seller_account_id"], json!(""));
    let offer = &snap.tables[OFFERS_TABLE][0];
    assert_eq!(offer["stripe_product_id"], json!(""));
    assert_eq!(offer["stripe_price_id"], json!(""));
    assert_eq!(offer["sync_status"], json!("not_synced"));
    assert_eq!(offer["sync_error"], json!(""));
    let component = &snap.tables[OFFER_COMPONENTS_TABLE][0];
    assert_eq!(component["stripe_price_id"], json!(""));
}

/// Products are read live-only, and everything that hangs off a product has
/// to be read the same way or the export carries rows pointing at nothing.
///
/// A soft-deleted product with an offer is the shape that breaks it: the
/// product is filtered out by `list_live_products`, while `offers`,
/// `product_versions` and — two links down — `offer_components`, `variables`
/// and `checkout_presets` were read whole. The imported shop then holds an
/// offer whose `product_id` names no row, and inputs and presets naming that
/// offer — inert (the catalog reads active products) but data the export
/// never decided to carry.
///
/// A variable with a BLANK `offer_id` is the deliberate exception and is
/// asserted here too: that column is `NOT NULL DEFAULT ''`, so an unowned
/// variable is a legitimate row and not an orphan.
#[tokio::test]
async fn a_soft_deleted_products_offers_and_versions_do_not_travel() {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    seed_product_and_order(&ctx).await;

    // A second product, its own offer, that offer's component and a version
    // row — then the product is soft-deleted, exactly as
    // `DELETE /b/products/api/admin/products/{id}` leaves it.
    seed_row(
        &ctx,
        PRODUCTS_TABLE,
        "prod_retired",
        json!({ "name": "Retired", "status": "active" }),
    )
    .await;
    seed_row(
        &ctx,
        OFFERS_TABLE,
        "offer_retired",
        json!({ "product_id": "prod_retired", "name": "Retired" }),
    )
    .await;
    seed_row(
        &ctx,
        OFFER_COMPONENTS_TABLE,
        "component_retired",
        json!({
            "offer_id": "offer_retired",
            "component_key": "base",
            "label": "Base",
        }),
    )
    .await;
    seed_row(
        &ctx,
        PRODUCT_VERSIONS_TABLE,
        "version_retired",
        json!({ "product_id": "prod_retired", "version": 1 }),
    )
    .await;
    seed_row(
        &ctx,
        PRODUCT_VERSIONS_TABLE,
        "version_live",
        json!({ "product_id": "prod_widget", "version": 1 }),
    )
    .await;
    // Two links from the product: a preset and a typed input on the retired
    // offer, the same pair on the live one, and one variable owned by no
    // offer at all.
    for (id, offer) in [
        ("preset_retired", "offer_retired"),
        ("preset_live", "offer_standard"),
    ] {
        seed_row(
            &ctx,
            CHECKOUT_PRESETS_TABLE,
            id,
            json!({ "offer_id": offer, "name": "Preset", "slug": id }),
        )
        .await;
    }
    for (id, offer) in [
        ("var_retired", "offer_retired"),
        ("var_live", "offer_standard"),
    ] {
        seed_row(
            &ctx,
            PRODUCTS_VARIABLES_TABLE,
            id,
            json!({ "offer_id": offer, "name": "pages", "var_type": "number" }),
        )
        .await;
    }
    seed_row(
        &ctx,
        PRODUCTS_VARIABLES_TABLE,
        "var_global",
        json!({ "offer_id": "", "name": "legacy", "var_type": "number" }),
    )
    .await;
    db::update(
        &ctx,
        PRODUCTS_TABLE,
        "prod_retired",
        json_map(json!({ "deleted_at": "2026-09-01T00:00:00Z" })),
    )
    .await
    .expect("soft-delete the second product");

    let snap = data_snapshot::export(&as_dev(&ctx)).await.unwrap();

    // Sorted: which rows a table carries is the subject, and their order is
    // the database's listing order rather than anything this asserts.
    let ids = |table: &str| -> Vec<String> {
        let mut ids: Vec<String> = snap.tables[table]
            .iter()
            .map(|row| row["id"].as_str().unwrap_or_default().to_string())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(PRODUCTS_TABLE), vec!["prod_widget"]);
    // The live product's rows all travel…
    assert_eq!(ids(OFFERS_TABLE), vec!["offer_standard"]);
    assert_eq!(ids(OFFER_COMPONENTS_TABLE), vec!["component_base"]);
    assert_eq!(ids(PRODUCT_VERSIONS_TABLE), vec!["version_live"]);
    assert_eq!(ids(CHECKOUT_PRESETS_TABLE), vec!["preset_live"]);
    // …the unowned variable travels beside the live offer's own…
    assert_eq!(
        ids(PRODUCTS_VARIABLES_TABLE),
        vec!["var_global", "var_live"]
    );
    // …and the retired product's rows — including the three that are two
    // links from the product that orphaned them — travel with it or not at
    // all.
    for (table, id) in [
        (OFFERS_TABLE, "offer_retired"),
        (OFFER_COMPONENTS_TABLE, "component_retired"),
        (PRODUCT_VERSIONS_TABLE, "version_retired"),
        (CHECKOUT_PRESETS_TABLE, "preset_retired"),
        (PRODUCTS_VARIABLES_TABLE, "var_retired"),
    ] {
        assert!(
            !ids(table).contains(&id.to_string()),
            "{id} travelled in {table} without the product it belongs to"
        );
    }
}

// ---------------------------------------------------------------------------
// import()
// ---------------------------------------------------------------------------

#[tokio::test]
async fn import_replaces_users_and_upserts_products_so_ownership_survives() {
    let src = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    let admin_id = seed_product_and_order(&src).await;

    let snap = data_snapshot::export(&as_dev(&src)).await.unwrap();
    assert_eq!(
        snap.tables[users::TABLE][0]["id"].as_str().unwrap(),
        admin_id
    );

    // Fresh: a different context, its own (differently-id'd) rows if it had
    // any — here, none at all, which is the more common "first import"
    // shape than a context that already has a bootstrap admin.
    let dst = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    seed_row(
        &dst,
        users::TABLE,
        "user_fresh_bootstrap",
        json!({ "email": "fresh@example.com", "display_name": "Fresh Admin" }),
    )
    .await;
    seed_row(
        &dst,
        user_roles::TABLE,
        "role_fresh_bootstrap",
        json!({ "user_id": "user_fresh_bootstrap", "role": "admin" }),
    )
    .await;

    data_snapshot::import(&as_dev(&dst), &snap).await.unwrap();

    let users_rows = db::list_all(&dst, users::TABLE, Vec::new()).await.unwrap();
    assert_eq!(
        users_rows.len(),
        1,
        "replace semantics: the fresh bootstrap admin is gone"
    );
    assert_eq!(users_rows[0].id, admin_id);

    let role_rows = db::list_all(&dst, user_roles::TABLE, Vec::new())
        .await
        .unwrap();
    assert_eq!(
        role_rows.len(),
        1,
        "replace semantics: the fresh bootstrap admin's role assignment is gone too"
    );
    assert_eq!(role_rows[0].data["user_id"], json!(admin_id));
    assert_eq!(
        role_rows[0].data["role"],
        json!("admin"),
        "the owner's admin grant travels: since auth migration 016 it is the whole of their role"
    );

    let products = db::list_all(&dst, PRODUCTS_TABLE, Vec::new())
        .await
        .unwrap();
    assert_eq!(products.len(), 1);
    assert_eq!(products[0].data["created_by"], json!(admin_id));

    // Importing again is idempotent.
    data_snapshot::import(&as_dev(&dst), &snap).await.unwrap();
    assert_eq!(
        db::list_all(&dst, PRODUCTS_TABLE, Vec::new())
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db::list_all(&dst, users::TABLE, Vec::new())
            .await
            .unwrap()
            .len(),
        1
    );
}

/// A bundle exported before admin migration 004 can repeat a grant; the
/// destination's unique index over `(user_id, role)` would refuse the twin
/// and fail the whole import. The twin is dropped instead, keeping the same
/// survivor 004 keeps.
#[tokio::test]
async fn import_collapses_twin_grants_from_a_pre_004_bundle() {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    let grant = |id: &str, user: &str, role: &str, at: &str| {
        json_map(json!({
            "id": id, "user_id": user, "role": role, "assigned_by": "",
            "created_at": at, "updated_at": at,
        }))
        .into_iter()
        .collect::<serde_json::Map<String, serde_json::Value>>()
    };
    let mut snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables: std::collections::BTreeMap::new(),
    };
    snap.tables.insert(
        user_roles::TABLE.to_string(),
        vec![
            grant("ur_later", "alice", "admin", "2026-02-01T00:00:00Z"),
            grant("ur_first", "alice", "admin", "2026-01-01T00:00:00Z"),
            grant("ur_other", "alice", "editor", "2026-03-01T00:00:00Z"),
        ],
    );

    data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect("a bundle repeating a grant still imports");
    let mut ids: Vec<String> = db::list_all(&ctx, user_roles::TABLE, Vec::new())
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["ur_first", "ur_other"]);
}

#[tokio::test]
async fn import_refuses_a_table_outside_this_builds_allowlist() {
    let ctx = TestContext::with_products().await.fixture();
    let mut snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables: std::collections::BTreeMap::new(),
    };
    snap.tables.insert(
        "impresspress__products__stripe_events".to_string(),
        vec![json_map(json!({ "id": "evt_1" })).into_iter().collect()],
    );
    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .unwrap_err();
    assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument);
}

/// A v1 snapshot is refused. v1 carried users rows with the inline `role`
/// column auth migration 016 dropped, and accounts whose role was that column
/// alone; replayed into a v2 build its users rows name a column that is gone
/// and its accounts arrive with no grant. Version 2 is the first whose role
/// is its `user_roles` rows.
#[tokio::test]
async fn import_refuses_a_v1_snapshot() {
    assert_eq!(data_snapshot::SCHEMA_VERSION, 2);
    let ctx = TestContext::with_products().await.fixture();
    let snap = DataSnapshot {
        schema_version: 1,
        tables: std::collections::BTreeMap::new(),
    };
    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .unwrap_err();
    assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument);
}

#[tokio::test]
async fn import_refuses_a_schema_version_this_build_does_not_read() {
    let ctx = TestContext::with_products().await.fixture();
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION + 1,
        tables: std::collections::BTreeMap::new(),
    };
    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .unwrap_err();
    assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument);
}

/// Import is the ONE write to the variables table that does not pass through
/// `NewVariable::into_row`: it upserts the bundle's own columns straight
/// through `db::upsert`, and its pre-flight refuses only
/// `is_instance_owned_key`. So a bundle understating a `sensitive` column
/// re-creates exactly the row the flag work exists to prevent — served in the
/// clear by `GET /b/admin/api/settings/{key}` and KV-cacheable — until some
/// later boot happens to run the repair pass.
///
/// Corrected rather than refused: an understated flag is far more likely a
/// bundle built by an older build than an attack, and refusing the whole
/// import would make every such bundle unusable.
#[tokio::test]
async fn import_raises_a_sensitive_flag_the_bundle_understated() {
    let key = "IMPRESSPRESS__PRODUCTS__STRIPE_SECRET_KEY";
    let ctx = TestContext::with_products().await.fixture();
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        variables::TABLE.to_string(),
        vec![json_map(json!({
            "id": "var_imported",
            "key": key,
            "value": "hunter2",
            "sensitive": false,
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect("an understated flag is corrected, not refused");

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    let row = vars
        .iter()
        .find(|v| v.data["key"] == json!(key))
        .expect("the row was imported");
    assert_eq!(
        row.data["sensitive"],
        json!(1),
        "import is the one write that bypasses `NewVariable::into_row`, so it has to \
         apply the same rule itself: {row:?}"
    );
}

/// A bundle with a secret for the first administrator, which is never stored,
/// imports nothing.
#[tokio::test]
async fn import_refuses_a_secret_for_the_first_administrator() {
    let ctx = TestContext::with_products().await.fixture();
    for name in ["PASSWORD", "TOKEN"] {
        let key = format!("WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_{name}");
        let row = json!({ "id": "var_1", "key": key, "value": "hunter2", "sensitive": true });
        let snap = DataSnapshot {
            schema_version: data_snapshot::SCHEMA_VERSION,
            tables: [(
                variables::TABLE.to_string(),
                vec![json_map(row).into_iter().collect()],
            )]
            .into(),
        };

        let refused = data_snapshot::import(&as_dev(&ctx), &snap)
            .await
            .expect_err("not stored");
        assert!(refused.message.contains(&key), "{}", refused.message);
        assert!(!refused.message.contains("hunter2"), "{}", refused.message);
        assert_eq!(variables::get_by_key(&ctx, &key).await.unwrap(), None);
    }
}

/// An imported row must not arrive claiming to be an admin edit of THIS
/// instance.
///
/// `updated_by` is the admin-ownership marker that makes a row outrank the
/// process environment. A bundle carries the EXPORTING instance's column, and
/// an admin over there is not an admin over here — importing it verbatim would
/// let a seed bundle silently pin keys against this deployment's own `.env`,
/// and the boot log would blame an admin edit that never happened here.
#[tokio::test]
async fn import_clears_another_instances_admin_ownership_marker() {
    let key = "WAFER_RUN_SHARED__APP_NAME";
    let ctx = TestContext::with_products().await.fixture();
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        variables::TABLE.to_string(),
        vec![json_map(json!({
            "id": "var_imported",
            "key": key,
            "value": "FromBundle",
            "sensitive": false,
            "updated_by": "admin_on_another_instance",
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect("import");

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    let row = vars
        .iter()
        .find(|v| v.data["key"] == json!(key))
        .expect("the row was imported");
    assert_eq!(
        row.data["updated_by"],
        json!(""),
        "an imported row must be seeder-owned here, so this deployment's own \
         environment can still seed it: {row:?}"
    );
}

/// The other direction of the same column: an import must not REVOKE an
/// ownership marker a local admin set.
///
/// `Mode::Upsert` writes the bundle's columns over the destination's, so
/// blanking `updated_by` in the imported row — which is right for an INSERT —
/// would erase a local admin's claim on a conflict and hand their key back to
/// the local `.env`. The column is therefore dropped from the update set.
#[tokio::test]
async fn import_does_not_revoke_a_local_admin_ownership_marker() {
    let key = "WAFER_RUN_SHARED__APP_NAME";
    let ctx = TestContext::with_products().await.fixture();

    // This instance already has the key, pinned by a local admin.
    variables::insert(
        &ctx,
        variables::NewVariable {
            key: key.to_string(),
            value: "LocalAdminChoice".to_string(),
            name: String::new(),
            description: String::new(),
            warning: String::new(),
            sensitive: false,
            updated_by: "local_admin".to_string(),
            block: variables::block_for_key(key),
        },
    )
    .await
    .expect("seed the local pinned row");

    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        variables::TABLE.to_string(),
        vec![json_map(json!({
            "id": "var_from_bundle",
            "key": key,
            "value": "FromBundle",
            "sensitive": false,
            "updated_by": "",
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect("import");

    let row = variables::get_by_key(&ctx, key)
        .await
        .expect("get")
        .expect("row");
    assert_eq!(
        row.value, "FromBundle",
        "the bundle's VALUE still lands — that is what an import is for"
    );
    assert_eq!(
        row.updated_by, "local_admin",
        "but the local admin's ownership marker survives the import"
    );
}

/// A snapshot carries ordinary site config — that is what an export is FOR —
/// but never a key the runtime owns.
///
/// `admin::ops::reject_runtime_owned_key` refuses these on the admin write
/// path, and `ui::settings_form`'s `CONFIG_SET` refuses them too. This import
/// writes the same table through `db::upsert` and passed neither, so a bundle
/// could plant `__IMPRESSPRESS_RUNTIME_KIND__` or `IMPRESSPRESS_DEPLOY_TOKEN`
/// in the variables table of every instance that seeds from it.
///
/// The planted row is INERT FOR READS — `blocks::config`'s
/// `served_only_from_boot_map` answers those keys from the boot map whatever
/// the table holds, which is what PR #65 fixed — so this is a forged row that
/// shows up on the admin Variables page and travels on into the next export,
/// not a config override. It still must not land.
#[tokio::test]
async fn import_refuses_a_runtime_owned_variable_key() {
    for key in [
        // internal, adapter-injected (`__…__`)
        "__IMPRESSPRESS_RUNTIME_KIND__",
        "__IMPRESSPRESS_BLOCK_SETTINGS_JSON__",
        // infrastructure (`IMPRESSPRESS_*` with no `__`)
        "IMPRESSPRESS_DEPLOY_TOKEN",
    ] {
        let ctx = TestContext::with_products().await.fixture();
        let mut tables = std::collections::BTreeMap::new();
        tables.insert(
            variables::TABLE.to_string(),
            vec![json_map(json!({
                "id": "var_forged",
                "key": key,
                "value": "browser",
                "sensitive": false,
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect()],
        );
        let snap = DataSnapshot {
            schema_version: data_snapshot::SCHEMA_VERSION,
            tables,
        };

        let err = data_snapshot::import(&as_dev(&ctx), &snap)
            .await
            .unwrap_err();
        assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument, "{key}");

        // Refused in PRE-FLIGHT, like the allowlist and schema-version checks
        // above: a bundle that names one forged key writes none of its rows,
        // rather than importing most of them and failing partway.
        let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
            .await
            .unwrap();
        assert!(
            !vars.iter().any(|v| v.data["key"] == json!(key)),
            "a refused import must not have written {key}: {vars:?}",
        );
    }
}

/// The one reserved key the first version of this guard missed.
///
/// `WAFER_RUN__AUTH__JWT_SECRET` carries no `IMPRESSPRESS_` prefix and is not
/// `__…__`-bracketed, so `is_runtime_owned_key` does not name it — but
/// `blocks::config`'s `served_only_from_boot_map` DOES reserve it, precisely
/// so a stored row cannot rotate the signing key under a running process.
///
/// Unlike every key the guard already refuses, a planted one here is NOT
/// inert. `seed_jwt_secret` writes through `insert_if_absent`, so a row that
/// is already present wins and auto-generation never fires, and
/// `impresspress_server::build_native_runtime` hands that value to boot as the HMAC key for every session
/// JWT and CSRF token. A bundle shared between instances would give each of
/// them one signing secret its author knows — exactly what per-instance
/// auto-generation exists to prevent.
///
/// Nothing legitimate carries such a row: the `_SECRET` suffix makes it
/// unexportable, so this can only be hand-authored.
#[tokio::test]
async fn import_refuses_a_planted_jwt_secret() {
    let ctx = TestContext::with_products().await.fixture();
    let key = impresspress_core::blocks::auth::JWT_SECRET_KEY;
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        variables::TABLE.to_string(),
        vec![json_map(json!({
            "id": "var_forged_jwt",
            "key": key,
            "value": "00000000000000000000000000000000",
            "sensitive": true,
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .unwrap_err();
    assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument);

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    assert!(
        !vars.iter().any(|v| v.data["key"] == json!(key)),
        "a refused import must not have planted a signing secret: {vars:?}",
    );
}

/// A bundle row whose key the variable naming rule refuses is refused in
/// pre-flight, like a reserved one: an import creates rows, and every other
/// writer of this table refuses such a key
/// (`config_vars::check_variable_key`). The exporter holds such a row back, so
/// only a hand-authored bundle can carry one — and a malformed legacy row
/// stays home rather than producing a bundle its own importer rejects.
#[tokio::test]
async fn import_refuses_a_malformed_variable_key_and_export_holds_one_back() {
    for key in ["bad key!", "MY_SETTING"] {
        let row: serde_json::Map<String, serde_json::Value> = json_map(json!({
            "id": "var_malformed",
            "key": key,
            "value": "v",
            "sensitive": false,
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect();
        assert!(
            !data_snapshot::variable_is_exportable(&row),
            "{key}: a malformed legacy row must not be exported"
        );

        let ctx = TestContext::with_products().await.fixture();
        let mut tables = std::collections::BTreeMap::new();
        tables.insert(
            variables::TABLE.to_string(),
            vec![row.into_iter().collect()],
        );
        let snap = DataSnapshot {
            schema_version: data_snapshot::SCHEMA_VERSION,
            tables,
        };
        let err = data_snapshot::import(&as_dev(&ctx), &snap)
            .await
            .unwrap_err();
        assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument, "{key}");
        assert!(
            err.message.contains(&format!("\"{key}\"")),
            "the refusal must name the key: {}",
            err.message
        );
        assert!(
            err.message
                .contains(impresspress_core::config_vars::VARIABLE_KEY_FORMAT),
            "{key}: {}",
            err.message
        );
        let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
            .await
            .unwrap();
        assert!(
            !vars.iter().any(|v| v.data["key"] == json!(key)),
            "a refused import must not have written {key}: {vars:?}",
        );
    }
}

/// The env-precedence transition's gate row never travels in a bundle.
///
/// It records that a one-time upgrade pass has run on THIS database. Exported
/// and re-imported it would disarm that pass on a deployment that has not run
/// it — silently turning off the protection for every pre-upgrade admin edit on
/// the importing side.
///
/// It is already held back, by the rule that holds back every
/// `IMPRESSPRESS_`-prefixed key (`variable_is_exportable`): the gate is
/// `IMPRESSPRESS__ADMIN__ENV_PRECEDENCE_TRANSITION`, which is block-scoped
/// config describing the exporting instance, exactly what that rule exists for.
/// Asserted here rather than left to be re-derived, because the consequence of
/// the prefix rule ever narrowing is not obvious from the gate's own code.
#[test]
fn the_env_precedence_transition_gate_is_not_exportable() {
    let row: serde_json::Map<String, serde_json::Value> = json_map(json!({
        "key": variables::ENV_PRECEDENCE_TRANSITION_KEY,
        "value": "done",
        "sensitive": false,
    }))
    .into_iter()
    .collect();
    assert!(
        !data_snapshot::variable_is_exportable(&row),
        "the gate row must never reach another deployment's database"
    );
}

/// The other side of that boundary: the guard refuses only what the RUNTIME
/// owns, not everything with a prefix.
///
/// `WAFER_RUN_SHARED__*` is the half an export exists to carry, and
/// `IMPRESSPRESS__{BLOCK}__*` is ordinary database-backed block config —
/// `variable_is_exportable` holds the latter back at export time because it
/// describes the exporting instance, but a bundle that legitimately carries
/// one (hand-authored, or from a build whose filter differs) must still
/// import rather than being refused as a forgery.
#[tokio::test]
async fn import_accepts_ordinary_config_keys() {
    let ctx = TestContext::with_products().await.fixture();
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        variables::TABLE.to_string(),
        vec![
            json_map(json!({
                "id": "var_shared",
                "key": "WAFER_RUN_SHARED__APP_NAME",
                "value": "The print shop",
                "sensitive": false,
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
            json_map(json!({
                "id": "var_block_scoped",
                "key": "IMPRESSPRESS__PRODUCTS__PLATFORM_COUNTRY",
                "value": "NZ",
                "sensitive": false,
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
        ],
    );
    let snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect("ordinary config must still import");

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    for key in [
        "WAFER_RUN_SHARED__APP_NAME",
        "IMPRESSPRESS__PRODUCTS__PLATFORM_COUNTRY",
    ] {
        assert!(
            vars.iter().any(|v| v.data["key"] == json!(key)),
            "{key} must have imported: {vars:?}",
        );
    }
}

// ---------------------------------------------------------------------------
// seed::import wiring
// ---------------------------------------------------------------------------

fn index_file() -> seed::SeedFile {
    seed_file("index.html", b"<h1>shop</h1>")
}

/// One product (`Mode::Upsert`), one admin variable (`Mode::Upsert`) and one
/// user (`Mode::Replace`) — at least one table from each of the three
/// blocks, so a test importing this under a WRAP-enforced dev context (see
/// `seed_import_applies_data_json_when_present`) exercises the typed Db
/// grant `dev::wrap_grants` adds per `TABLE_ALLOWLIST` table on more than
/// just the specially-routed products path.
fn mixed_snapshot() -> DataSnapshot {
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        PRODUCTS_TABLE.to_string(),
        // `db::upsert` (the path `Mode::Upsert` writes through) issues the
        // insert exactly as given — unlike `db::create`, it does not
        // synthesize `created_at`/`updated_at` for a caller who omits them,
        // so a real export's row (read back off an existing one, which
        // always carries both) is what this fixture has to imitate.
        vec![json_map(json!({
            "id": "prod_seeded",
            "name": "Seeded Widget",
            "status": "active",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .into_iter()
        .collect()],
    );
    tables.insert(
        variables::TABLE.to_string(),
        vec![json_map(json!({
            "id": "var_seeded",
            "key": "WAFER_RUN_SHARED__APP_NAME",
            "value": "Seeded Shop",
            "sensitive": false,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .into_iter()
        .collect()],
    );
    tables.insert(
        users::TABLE.to_string(),
        vec![json_map(json!({
            "id": "user_seeded",
            "email": "seeded@example.com",
            "display_name": "Seeded Owner",
        }))
        .into_iter()
        .collect()],
    );
    DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    }
}

/// A [`seed::SeedFile`] declaring `bytes` at `path`, the way an exporter
/// would — the same derivation [`seed_file`] uses for workspace files,
/// reimplemented here because `manifest.data` is a bare file, not one that
/// lands in the workspace tree `seed_file` targets.
fn data_file(path: &str, bytes: &[u8]) -> seed::SeedFile {
    seed::SeedFile {
        path: path.to_string(),
        sha256: impresspress_core::blocks::dev::blobs::sha256_hex(bytes),
        size: bytes.len() as u64,
    }
}

#[tokio::test]
async fn seed_import_applies_data_json_when_present() {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await
        .with_dev_added(FakeControl::new())
        .await;
    let data_bytes = serde_json::to_vec(&mixed_snapshot()).unwrap();
    let manifest = SeedManifest {
        schema_version: seed::SCHEMA_VERSION,
        source_generation: None,
        site: vec![index_file()],
        blocks: vec![],
        data: Some(data_file("data.json", &data_bytes)),
        sandbox: None,
    };
    let fetch = MapFetch::default()
        .with(seed::MANIFEST_URL, &serde_json::to_vec(&manifest).unwrap())
        .with(&seed::site_url("index.html"), b"<h1>shop</h1>")
        .with(&seed::data_url("data.json"), &data_bytes);

    seed::on_boot(&ctx, &ctx.dev_shared(), &fetch)
        .await
        .unwrap()
        .expect("a fresh instance is seeded");

    let products = db::list_all(&ctx, PRODUCTS_TABLE, Vec::new())
        .await
        .unwrap();
    assert_eq!(products.len(), 1);
    assert_eq!(products[0].id, "prod_seeded");

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    assert_eq!(vars.len(), 1);
    assert_eq!(vars[0].id, "var_seeded");

    let users_rows = db::list_all(&ctx, users::TABLE, Vec::new()).await.unwrap();
    assert_eq!(users_rows.len(), 1);
    assert_eq!(users_rows[0].id, "user_seeded");
}

/// A `data.json` whose declared hash doesn't match its bytes fails the same
/// way a corrupted `site`/block-source file would (design §10.2) — and the
/// failure is the start's, not just the data-snapshot step's.
#[tokio::test]
async fn seed_import_fails_when_data_json_does_not_verify() {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_dev_added(FakeControl::new())
        .await;
    let data_bytes = serde_json::to_vec(&mixed_snapshot()).unwrap();
    let mut declared = data_file("data.json", &data_bytes);
    declared.sha256 = "0".repeat(64); // does not match `data_bytes`
    let manifest = SeedManifest {
        schema_version: seed::SCHEMA_VERSION,
        source_generation: None,
        site: vec![index_file()],
        blocks: vec![],
        data: Some(declared),
        sandbox: None,
    };
    let fetch = MapFetch::default()
        .with(seed::MANIFEST_URL, &serde_json::to_vec(&manifest).unwrap())
        .with(&seed::site_url("index.html"), b"<h1>shop</h1>")
        .with(&seed::data_url("data.json"), &data_bytes);

    let err = seed::on_boot(&ctx, &ctx.dev_shared(), &fetch)
        .await
        .expect_err("a hash mismatch on data.json must fail the whole seed import");
    assert!(
        err.contains("hashes to"),
        "expected a hash-mismatch message, got: {err}"
    );

    // Nothing from the (unverified) snapshot was applied.
    assert_eq!(
        db::list_all(&ctx, PRODUCTS_TABLE, Vec::new())
            .await
            .unwrap()
            .len(),
        0
    );
}

// ---------------------------------------------------------------------------
// Identity: the destination mints its own ids for some allowlisted tables
// ---------------------------------------------------------------------------

const ADMIN_ROLES_TABLE: &str = "impresspress__admin__roles";

/// `created_at`/`updated_at` are `TEXT NOT NULL` with no default on these
/// tables, and a real exported row always carries them — it came out of
/// `db::list_all`. A fixture row that omitted them would fail the insert for
/// a reason that has nothing to do with what these tests are about.
const STAMP: &str = "2026-09-03T00:00:00Z";

/// An import into an instance that has ALREADY seeded its own copies of the
/// rows the snapshot carries must succeed.
///
/// This is the case design §10.2 is entirely about — a bundle importing into
/// a fresh instance — and "fresh" does not mean empty: by the time the seed
/// import runs, admin's migration 010 has seeded `roles` (under the fixed ids
/// `seed-admin` and `seed-user`) and the boot hook has seeded `variables`
/// (under ids it minted). The exporting instance can hold the same rows under
/// other ids: every install mints its variables' ids, and one created before
/// migration 010 minted its roles' ids too. Both tables mark their natural
/// key `UNIQUE` (`roles.name`, `variables.key`), so an upsert keyed on `id`
/// does not conflict on the id at all: it is an INSERT that then violates
/// that index, and `import` fails wholesale with a bare "internal database
/// error". The case where the ids DO agree, every export from an install
/// since 010, is
/// `an_import_of_the_system_roles_under_their_fixed_ids_updates_them_in_place`.
///
/// It is written with two rows per table on purpose — one whose natural key
/// the destination already has (the collision) and one it does not (a plain
/// insert) — because a fix that simply skipped conflicting rows would pass a
/// test that only had the first.
#[tokio::test]
async fn an_import_lands_on_rows_the_destination_seeded_with_its_own_ids() {
    let ctx = TestContext::with_products().await.fixture();

    // What the DESTINATION seeded for itself, with its own ids: admin's
    // migration 010 seeded its `admin` role as `seed-admin`, and this
    // variable stands in for the boot seeder's.
    seed_row(
        &ctx,
        variables::TABLE,
        "var_minted_here",
        json!({
            "key": "WAFER_RUN_SHARED__APP_NAME",
            "value": "Untitled",
            "sensitive": false,
        }),
    )
    .await;

    // What the SNAPSHOT carries: the same natural keys under the exporting
    // instance's ids, plus one row of each that is genuinely new.
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        ADMIN_ROLES_TABLE.to_string(),
        vec![
            json_map(json!({
                "id": "role_minted_over_there",
                "name": "admin",
                "description": "the exporting instance's admin role",
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
            json_map(json!({
                "id": "role_editor",
                "name": "editor",
                "description": "a role the destination has never heard of",
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
        ],
    );
    tables.insert(
        variables::TABLE.to_string(),
        vec![
            json_map(json!({
                "id": "var_minted_over_there",
                "key": "WAFER_RUN_SHARED__APP_NAME",
                "value": "The print shop",
                "sensitive": false,
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
            json_map(json!({
                "id": "var_new",
                "key": "WAFER_RUN_SHARED__HAS_LANDING_PAGE",
                "value": "true",
                "sensitive": false,
                "created_at": STAMP,
                "updated_at": STAMP,
            }))
            .into_iter()
            .collect(),
        ],
    );
    let snapshot = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snapshot)
        .await
        .expect("an import must land on rows the destination seeded for itself");

    // One `admin` role, not two — and it carries the SNAPSHOT's description
    // under the DESTINATION's id. Keeping the destination's id is what stops
    // an import from orphaning every `user_roles.role_id` already pointing at
    // it.
    let roles = db::list_all(&ctx, ADMIN_ROLES_TABLE, Vec::new())
        .await
        .unwrap();
    let admin_roles: Vec<_> = roles
        .iter()
        .filter(|r| r.data["name"] == json!("admin"))
        .collect();
    assert_eq!(admin_roles.len(), 1, "{roles:?}");
    assert_eq!(admin_roles[0].id, "seed-admin");
    assert_eq!(
        admin_roles[0].data["description"],
        json!("the exporting instance's admin role")
    );
    // …and the role the destination had never heard of was inserted, under
    // the id the snapshot gave it.
    assert!(roles.iter().any(|r| r.id == "role_editor"), "{roles:?}");

    let vars = db::list_all(&ctx, variables::TABLE, Vec::new())
        .await
        .unwrap();
    let app_name: Vec<_> = vars
        .iter()
        .filter(|v| v.data["key"] == json!("WAFER_RUN_SHARED__APP_NAME"))
        .collect();
    assert_eq!(app_name.len(), 1, "{vars:?}");
    assert_eq!(app_name[0].id, "var_minted_here");
    assert_eq!(app_name[0].data["value"], json!("The print shop"));
    assert!(vars.iter().any(|v| v.id == "var_new"), "{vars:?}");
}

/// An export from an install created since admin's migration 010 carries
/// the system roles under the same fixed ids the destination's own 010
/// seeded (`seed-admin`, `seed-user`): id AND name agree. Its import updates
/// the destination's `admin` row in place, with no primary-key error and no
/// second row, and leaves the `user` row it does not mention as it was.
#[tokio::test]
async fn an_import_of_the_system_roles_under_their_fixed_ids_updates_them_in_place() {
    let ctx = TestContext::with_products().await.fixture();
    let before = db::list_all(&ctx, ADMIN_ROLES_TABLE, Vec::new())
        .await
        .unwrap();
    let user_before = before
        .iter()
        .find(|r| r.id == "seed-user")
        .expect("migration 010 seeded the user role")
        .clone();

    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        ADMIN_ROLES_TABLE.to_string(),
        vec![json_map(json!({
            "id": "seed-admin",
            "name": "admin",
            "description": "the exporting instance's admin role",
            "permissions": "[]",
            "is_system": 1,
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snapshot = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snapshot)
        .await
        .expect("an export from an install since 010 imports into a fresh install");

    let roles = db::list_all(&ctx, ADMIN_ROLES_TABLE, Vec::new())
        .await
        .unwrap();
    let mut ids: Vec<_> = roles.iter().map(|r| r.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["seed-admin", "seed-user"], "{roles:?}");
    let admin = roles.iter().find(|r| r.id == "seed-admin").unwrap();
    assert_eq!(admin.data["name"], json!("admin"));
    assert_eq!(
        admin.data["description"],
        json!("the exporting instance's admin role")
    );
    let user = roles.iter().find(|r| r.id == "seed-user").unwrap();
    assert_eq!(
        user.data, user_before.data,
        "the unmentioned role is untouched"
    );
}

/// Re-importing the SAME snapshot converges rather than duplicating — the
/// idempotence the module docs claim, now that the conflict target is the
/// natural key rather than the id.
#[tokio::test]
async fn re_importing_one_snapshot_converges_on_the_natural_key() {
    let ctx = TestContext::with_products().await.fixture();
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        ADMIN_ROLES_TABLE.to_string(),
        vec![json_map(json!({
            "id": "role_a",
            "name": "admin",
            "created_at": STAMP,
            "updated_at": STAMP,
        }))
        .into_iter()
        .collect()],
    );
    let snapshot = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    };

    data_snapshot::import(&as_dev(&ctx), &snapshot)
        .await
        .unwrap();
    data_snapshot::import(&as_dev(&ctx), &snapshot)
        .await
        .unwrap();

    // One `admin` role, the one migration 010 seeded, beside its `user`.
    let roles = db::list_all(&ctx, ADMIN_ROLES_TABLE, Vec::new())
        .await
        .unwrap();
    let mut names: Vec<_> = roles
        .iter()
        .map(|r| (r.id.as_str(), r.data["name"].as_str().unwrap_or_default()))
        .collect();
    names.sort();
    assert_eq!(
        names,
        [("seed-admin", "admin"), ("seed-user", "user")],
        "{roles:?}"
    );
}

/// Every `Upsert` table's declared conflict columns must be columns the table
/// actually has a `UNIQUE` constraint on — an upsert whose conflict target is
/// not unique is not an upsert, it is an insert that will one day collide.
///
/// Read off the migration SQL, like
/// `every_declared_table_of_the_three_blocks_has_an_export_decision` above:
/// the schema is the ground truth, and a `UNIQUE` added or dropped there
/// without a matching change here should fail rather than wait for an export
/// to fail in someone's browser.
#[test]
fn every_upsert_target_is_a_unique_key_of_its_table() {
    // Whitespace-normalised so the checks below are about the SQL rather than
    // about how it happens to be laid out.
    let sql: String = sqlite_migration_sql()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for (table, mode) in data_snapshot::TABLE_ALLOWLIST {
        let data_snapshot::Mode::Upsert(conflict) = mode else {
            continue;
        };
        for column in *conflict {
            if *column == "id" {
                // Every allowlisted table declares `id TEXT PRIMARY KEY`, so
                // an id conflict target is unique by construction. Assert the
                // table exists at all, which is what would break first.
                assert!(
                    sql.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")),
                    "{table} has no CREATE TABLE in the migrations"
                );
                continue;
            }
            // Either an inline `<column> TEXT … UNIQUE` in the CREATE TABLE,
            // or a `CREATE UNIQUE INDEX … ON <table>(<column>)`.
            let create = format!("CREATE TABLE IF NOT EXISTS {table} (");
            let body = sql
                .split_once(&create)
                .map(|(_, rest)| rest.split_once(");").map_or(rest, |(body, _)| body))
                .unwrap_or_else(|| panic!("{table} has no CREATE TABLE in the migrations"));
            let inline = body.split(',').any(|col| {
                let col = col.trim();
                col.starts_with(&format!("{column} ")) && col.contains("UNIQUE")
            });
            let indexed = sql.contains(&format!("ON {table}({column})"))
                || sql.contains(&format!("ON {table} ({column})"));
            assert!(
                inline || indexed,
                "{table}'s upsert conflicts on {column:?}, but no UNIQUE constraint on it \
                 appears in the migrations — the upsert would insert and then collide"
            );
        }
    }
}

/// The `product_id` / `offer_id` columns each allowlisted table declares,
/// read off the migrations.
///
/// Both shapes count, because both are how the schema got here: a column in
/// the `CREATE TABLE` body, and a later `ALTER TABLE … ADD COLUMN` (which is
/// how `variables` got its `offer_id` in migration 005, and the reason a scan
/// of `CREATE TABLE`s alone would have missed exactly the table this test
/// exists to catch).
fn owner_columns_declared_in_migrations() -> BTreeSet<(String, String)> {
    const OWNER_COLUMNS: &[&str] = &["product_id", "offer_id"];
    let sql: String = sqlite_migration_sql()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut found = BTreeSet::new();
    for (table, _mode) in data_snapshot::TABLE_ALLOWLIST {
        let create = format!("CREATE TABLE IF NOT EXISTS {table} (");
        let body = sql
            .split_once(&create)
            .map(|(_, rest)| rest.split_once(");").map_or(rest, |(body, _)| body))
            .unwrap_or_else(|| panic!("{table} has no CREATE TABLE in the migrations"));
        // The column NAME is the first token of each comma-separated
        // declaration, compared whole: `stripe_product_id` is not
        // `product_id`, and a substring match would call it one.
        for column in body.split(',') {
            let name = column.split_whitespace().next().unwrap_or_default();
            if OWNER_COLUMNS.contains(&name) {
                found.insert((table.to_string(), name.to_string()));
            }
        }
        let alter = format!("ALTER TABLE {table} ADD COLUMN ");
        let mut rest = sql.as_str();
        while let Some((_, tail)) = rest.split_once(&alter) {
            let name = tail.split_whitespace().next().unwrap_or_default();
            if OWNER_COLUMNS.contains(&name) {
                found.insert((table.to_string(), name.to_string()));
            }
            rest = tail;
        }
    }
    found
}

/// `OWNED_TABLES` is closed against the schema, in both directions.
///
/// The export filters an owned table's rows against the ids its owner
/// actually exported, and products are read live-only — so a table with a
/// `product_id`/`offer_id` that is NOT on that list exports rows pointing at
/// products the archive does not carry. `M9` was three such tables; the point
/// of this test is that the fourth one to be added to `TABLE_ALLOWLIST` fails
/// the build instead of shipping orphans.
///
/// The reverse direction matters too: an entry naming a column its table does
/// not have would filter every row of it out (`None` is dropped), silently
/// emptying the table in every export.
#[test]
fn owned_tables_covers_every_allowlisted_table_with_an_owner_column() {
    let declared = owner_columns_declared_in_migrations();
    // The scan found something at all — a broken parser that found nothing
    // would make both assertions below vacuous.
    assert!(
        declared.len() >= 5,
        "the owner-column scan found {declared:?} — it lost its way"
    );
    let listed: BTreeSet<(String, String)> = data_snapshot::OWNED_TABLES
        .iter()
        .map(|(table, column, _)| (table.to_string(), column.to_string()))
        .collect();

    let unowned: Vec<&(String, String)> = declared.difference(&listed).collect();
    assert!(
        unowned.is_empty(),
        "allowlisted tables with an owner column that OWNED_TABLES does not filter on: \
         {unowned:?} — add each with its owner, or their rows travel orphaned when the owner \
         is soft-deleted"
    );
    let imaginary: Vec<&(String, String)> = listed.difference(&declared).collect();
    assert!(
        imaginary.is_empty(),
        "OWNED_TABLES filters on columns the schema does not declare: {imaginary:?} — every \
         row of those tables would be dropped from every export"
    );

    // And each entry's OWNER is itself exported, or the filter reads against
    // a set that is never filled.
    let allowlisted: BTreeSet<&str> = data_snapshot::TABLE_ALLOWLIST
        .iter()
        .map(|(table, _)| *table)
        .collect();
    for (table, _column, owner) in data_snapshot::OWNED_TABLES {
        assert!(
            allowlisted.contains(owner),
            "{table:?} is filtered against {owner:?}, which is not on TABLE_ALLOWLIST"
        );
    }
}

/// Every SQLite migration of the three blocks, concatenated.
///
/// The schema is the ground truth for what the import can actually do, and
/// a Rust-side declaration of it is a second copy that can fall behind.
fn sqlite_migration_sql() -> String {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = String::new();
    for block in ["products", "admin", "auth"] {
        let dir = manifest_dir
            .join("src/blocks")
            .join(block)
            .join("migrations");
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("sql")
                || !path.to_string_lossy().contains("sqlite")
            {
                continue;
            }
            out.push_str(
                &std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
            );
            out.push('\n');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Write cost: one call per import, not one per row.
// ---------------------------------------------------------------------------

/// `n` users (a `Mode::Replace` table) and `n` products (a `Mode::Upsert`
/// one).
fn wide_snapshot(users_n: usize, products_n: usize) -> DataSnapshot {
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(
        users::TABLE.to_string(),
        (0..users_n)
            .map(|i| {
                json_map(json!({
                    "id": format!("user_{i}"),
                    "email": format!("owner{i}@example.com"),
                    "display_name": format!("Owner {i}"),
                }))
                .into_iter()
                .collect()
            })
            .collect(),
    );
    tables.insert(
        PRODUCTS_TABLE.to_string(),
        (0..products_n)
            .map(|i| {
                json_map(json!({
                    "id": format!("prod_{i}"),
                    "name": format!("Widget {i}"),
                    "status": "active",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z",
                }))
                .into_iter()
                .collect()
            })
            .collect(),
    );
    DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables,
    }
}

async fn counting_ctx() -> (TestContext, std::sync::Arc<std::sync::Mutex<WriteLog>>) {
    TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await
        .record_writes()
}

/// **An import is one write, not one per row.** The replaced table's delete
/// and rows and every upserted row go in ONE `batch`; not one row goes through
/// a single-row `create` or `upsert`, nor a `create_many` of its own. In the
/// browser each database call is a whole-database save to OPFS, so this is
/// the difference between one save and one per row.
#[tokio::test]
async fn an_import_is_one_batch_not_one_call_per_row() {
    let (ctx, log) = counting_ctx().await;

    data_snapshot::import(&as_dev(&ctx), &wide_snapshot(30, 30))
        .await
        .expect("import");

    {
        let log = log.lock().unwrap();
        assert_eq!(log.creates, 0, "no row goes through a single-row create");
        assert_eq!(log.upserts, 0, "no row goes through a single-row upsert");
        assert!(log.create_many_rows.is_empty(), "no create_many call");
        assert_eq!(
            log.batch_ops,
            [1 + 30 + 30],
            "one batch: the users' delete, 30 creates, 30 product upserts"
        );
    }
    assert_eq!(
        db::list_all(&ctx, users::TABLE, Vec::new())
            .await
            .unwrap()
            .len(),
        30
    );
    assert_eq!(
        db::list_all(&ctx, PRODUCTS_TABLE, Vec::new())
            .await
            .unwrap()
            .len(),
        30
    );
}

/// Native SQLite has no per-invocation call limit, and no layer caps a
/// write's size (the handler once refused a call over 1000 rows or ops), so
/// an import larger than that is still one call, not split into several
/// transactions.
#[tokio::test]
async fn an_import_past_a_thousand_rows_is_still_one_batch() {
    let (ctx, log) = counting_ctx().await;

    data_snapshot::import(&as_dev(&ctx), &wide_snapshot(1001, 1001))
        .await
        .expect("import");

    let log = log.lock().unwrap();
    assert!(log.create_many_rows.is_empty());
    assert_eq!(log.batch_ops, [1 + 1001 + 1001]);
}

// ---------------------------------------------------------------------------
// Atomicity: a failed import leaves every table as it was.
// ---------------------------------------------------------------------------

/// A destination holding one account with its password and its admin role —
/// the rows a failed import must leave in place.
async fn ctx_with_an_existing_owner() -> TestContext {
    let ctx = TestContext::with_products()
        .await
        .fixture()
        .with_auth_added()
        .await;
    seed_row(
        &ctx,
        users::TABLE,
        "user_existing",
        json!({ "email": "existing@example.com", "display_name": "Existing Owner" }),
    )
    .await;
    seed_row(
        &ctx,
        local_credentials::TABLE,
        "cred_existing",
        json!({
            "user_id": "user_existing",
            "password_hash": "$argon2id$existing",
            "created_at": STAMP,
        }),
    )
    .await;
    seed_row(
        &ctx,
        user_roles::TABLE,
        "role_existing",
        json!({ "user_id": "user_existing", "role": "admin" }),
    )
    .await;
    ctx
}

async fn ids_in(ctx: &TestContext, table: &str) -> Vec<String> {
    let mut ids: Vec<String> = db::list_all(ctx, table, Vec::new())
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    ids.sort();
    ids
}

/// A snapshot whose credential rows repeat an id fails on the second one —
/// after its users were written and the old credentials cleared, if those
/// were separate writes. The import is one transaction, so the failure
/// leaves the destination's users, credentials and roles exactly as they
/// were: its owner can still sign in.
#[tokio::test]
async fn a_failed_import_leaves_the_existing_users_and_credentials_in_place() {
    let ctx = ctx_with_an_existing_owner().await;
    let row = |value: serde_json::Value| -> serde_json::Map<String, serde_json::Value> {
        json_map(value).into_iter().collect()
    };
    let mut snap = DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables: std::collections::BTreeMap::new(),
    };
    snap.tables.insert(
        users::TABLE.to_string(),
        vec![
            row(json!({ "id": "user_a", "email": "a@example.com", "display_name": "A" })),
            row(json!({ "id": "user_b", "email": "b@example.com", "display_name": "B" })),
        ],
    );
    snap.tables.insert(
        local_credentials::TABLE.to_string(),
        vec![
            row(json!({
                "id": "cred_dup", "user_id": "user_a",
                "password_hash": "$argon2id$a", "created_at": STAMP,
            })),
            row(json!({
                "id": "cred_dup", "user_id": "user_b",
                "password_hash": "$argon2id$b", "created_at": STAMP,
            })),
        ],
    );

    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .expect_err("a repeated credential id cannot import");
    assert_eq!(err.code, wafer_run::ErrorCode::AlreadyExists, "{err:?}");

    assert_eq!(ids_in(&ctx, users::TABLE).await, ["user_existing"]);
    assert_eq!(
        ids_in(&ctx, local_credentials::TABLE).await,
        ["cred_existing"]
    );
    assert_eq!(ids_in(&ctx, user_roles::TABLE).await, ["role_existing"]);
}

/// The real SQLite service behind a call budget on `batch`, the call an
/// import writes with: it counts every `batch` it is sent, and once
/// `calls_left` is spent it refuses the next before it reaches the database,
/// with the `CallBudgetExhausted` a Cloudflare D1 service answers when the
/// invocation has no call left. Every other operation is the inner
/// service's.
struct CallBudgetedDb {
    inner: std::sync::Arc<dyn DatabaseService>,
    calls_left: std::sync::atomic::AtomicUsize,
    batches: std::sync::atomic::AtomicUsize,
}

impl CallBudgetedDb {
    fn inner_service(&self) -> &dyn DatabaseService {
        self.inner.as_ref()
    }
}

wafer_core::forward_database_service! {
    impl DatabaseService for CallBudgetedDb {
        forward_to inner_service();

        ops {
            get: forward,
            list: forward,
            create: forward,
            create_many: forward,
            update: forward,
            delete: forward,
            count: forward,
            sum: forward,
            query_raw: forward,
            exec_raw: forward,
            exec_raw_transaction: forward,
            delete_where: forward,
            delete_where_count: forward,
            take_where: forward,
            update_where: forward,
            update_where_count: forward,
            increment_field_where: forward,
            upsert: forward,
            aggregate: forward,
            batch: custom,
            insert_guarded: forward,
            update_guarded: forward,
            ensure_schema_table: forward,
            ensure_schema_tables: forward,
            schema_table_exists: forward,
            schema_columns: forward,
            schema_drop_table: forward,
            schema_add_column: forward,
            catalog_tables: forward,
            catalog_columns: forward,
            catalog_row_count: forward,
        }

        async fn batch(
            &self,
            ops: Vec<wafer_core::interfaces::database::service::WriteOp>,
        ) -> Result<Vec<wafer_core::interfaces::database::service::WriteOutcome>, DatabaseError> {
            use std::sync::atomic::Ordering;
            self.batches.fetch_add(1, Ordering::SeqCst);
            let left = self.calls_left.load(Ordering::SeqCst);
            if left == 0 {
                return Err(DatabaseError::CallBudgetExhausted(
                    "this invocation has no D1 call left".into(),
                ));
            }
            self.calls_left.store(left - 1, Ordering::SeqCst);
            self.inner.batch(ops).await
        }
    }
}

fn call_budgeted(
    ctx: TestContext,
    calls_left: usize,
) -> (TestContext, std::sync::Arc<CallBudgetedDb>) {
    let budgeted = std::sync::Mutex::new(None);
    let ctx = ctx.wrap_database_service(|inner| {
        let db = std::sync::Arc::new(CallBudgetedDb {
            inner,
            calls_left: std::sync::atomic::AtomicUsize::new(calls_left),
            batches: std::sync::atomic::AtomicUsize::new(0),
        });
        *budgeted.lock().unwrap() = Some(db.clone());
        db
    });
    let db = budgeted
        .into_inner()
        .unwrap()
        .expect("the service was wrapped");
    (ctx, db)
}

/// An import is ONE `batch`, so one database call: refused at that call, it
/// writes nothing, with the call budget's code for the client. Split into one
/// call per table, its first calls would commit before the refusal.
#[tokio::test]
async fn an_import_refused_at_its_one_batch_writes_nothing() {
    let (ctx, db) = call_budgeted(ctx_with_an_existing_owner().await, 0);

    let err = data_snapshot::import(&as_dev(&ctx), &wide_snapshot(30, 30))
        .await
        .expect_err("no call is left for the import's batch");
    assert_eq!(err.code, wafer_run::ErrorCode::ResourceExhausted, "{err:?}");
    assert_eq!(
        err.detail_code(),
        Some(wafer_block::wire::database::CALL_BUDGET_EXHAUSTED),
        "{err:?}"
    );
    assert_eq!(db.batches.load(std::sync::atomic::Ordering::SeqCst), 1);

    assert_eq!(ids_in(&ctx, users::TABLE).await, ["user_existing"]);
    assert!(ids_in(&ctx, PRODUCTS_TABLE).await.is_empty());
}

/// An import of any size is that one call: with exactly one call left, an
/// import of more than 1,000 rows — more than D1's per-invocation limit, had
/// each row counted — runs whole. Split into a second call, it would be
/// refused there and leave the import half-written.
#[tokio::test]
async fn an_import_of_any_size_is_one_batch() {
    let (ctx, db) = call_budgeted(ctx_with_an_existing_owner().await, 1);

    data_snapshot::import(&as_dev(&ctx), &wide_snapshot(600, 600))
        .await
        .expect("one call runs the whole import");
    assert_eq!(db.batches.load(std::sync::atomic::Ordering::SeqCst), 1);

    assert_eq!(ids_in(&ctx, users::TABLE).await.len(), 600);
    assert_eq!(ids_in(&ctx, PRODUCTS_TABLE).await.len(), 600);
}

// ---------------------------------------------------------------------------
// Imported products and offers meet the same rules as their API writers.
// ---------------------------------------------------------------------------

fn row(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    json_map(value).into_iter().collect()
}

fn snapshot_of(
    tables: Vec<(&str, Vec<serde_json::Map<String, serde_json::Value>>)>,
) -> DataSnapshot {
    DataSnapshot {
        schema_version: data_snapshot::SCHEMA_VERSION,
        tables: tables
            .into_iter()
            .map(|(table, rows)| (table.to_string(), rows))
            .collect(),
    }
}

fn product_row(currency: &str) -> serde_json::Map<String, serde_json::Value> {
    row(json!({
        "id": "prod_imported",
        "name": "Imported",
        "currency": currency,
        "created_at": STAMP,
        "updated_at": STAMP,
    }))
}

fn offer_row(currency: &str) -> serde_json::Map<String, serde_json::Value> {
    row(json!({
        "id": "offer_imported",
        "product_id": "prod_imported",
        "name": "Imported offer",
        "currency": currency,
        "created_at": STAMP,
        "updated_at": STAMP,
    }))
}

fn variable_row(id: &str, name: &str) -> serde_json::Map<String, serde_json::Value> {
    row(json!({
        "id": id,
        "offer_id": "offer_imported",
        "name": name,
        "var_type": "integer",
        "label": "Weight",
        "created_at": STAMP,
        "updated_at": STAMP,
    }))
}

/// A bundle's product and offer currencies are stored in the one spelling
/// every API writer stores — the upper-case ISO 4217 code — whatever case
/// the sender used. Migration 023 repairs rows only when the migration set
/// replays, so an import after it would otherwise keep `nzd` for good, and
/// a duplicate of that product would copy it.
#[tokio::test]
async fn import_stores_product_and_offer_currencies_upper_case() {
    let ctx = TestContext::with_products().await.fixture();
    let snap = snapshot_of(vec![
        (PRODUCTS_TABLE, vec![product_row(" nzd ")]),
        (OFFERS_TABLE, vec![offer_row("usd")]),
    ]);
    data_snapshot::import(&as_dev(&ctx), &snap).await.unwrap();

    let products = db::list_all(&ctx, PRODUCTS_TABLE, Vec::new())
        .await
        .unwrap();
    assert_eq!(products[0].data["currency"], json!("NZD"));
    let offers = db::list_all(&ctx, OFFERS_TABLE, Vec::new()).await.unwrap();
    assert_eq!(offers[0].data["currency"], json!("USD"));
}

/// A currency that is not a three-letter code is refused before anything is
/// written, for a product row and for an offer row alike.
#[tokio::test]
async fn import_refuses_a_malformed_product_or_offer_currency() {
    for (table, rows) in [
        (PRODUCTS_TABLE, vec![product_row("nz1")]),
        (OFFERS_TABLE, vec![offer_row("dollars")]),
    ] {
        let ctx = TestContext::with_products().await.fixture();
        let snap = snapshot_of(vec![(table, rows)]);
        let err = data_snapshot::import(&as_dev(&ctx), &snap)
            .await
            .unwrap_err();
        assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument, "{table}");
        // The whole sentence, not a fragment of it: a dropped `\` line
        // continuation once left a run of spaces in the middle of this
        // message, and a `contains` check let it through.
        assert_eq!(
            err.message,
            format!(
                "the data snapshot carries a {table} row whose currency this build refuses, \
                 so nothing was imported: currency must be a three-letter ISO code"
            ),
            "{table}"
        );
        assert!(
            db::list_all(&ctx, table, Vec::new())
                .await
                .unwrap()
                .is_empty(),
            "{table}: a refused import must write nothing"
        );
    }
}

/// An offer's variables are held to the rules every offer write applies
/// (`offer_pricing`'s variable-definition check): a key outside the grammar,
/// such as `kilo-grams`, is refused here as it is by the API, rather than
/// imported into an offer no preview or checkout could ever price.
#[tokio::test]
async fn import_refuses_an_offer_variable_the_offer_writers_refuse() {
    let ctx = TestContext::with_products().await.fixture();
    let snap = snapshot_of(vec![
        (OFFERS_TABLE, vec![offer_row("NZD")]),
        (
            PRODUCTS_VARIABLES_TABLE,
            vec![variable_row("var_bad", "kilo-grams")],
        ),
    ]);
    let err = data_snapshot::import(&as_dev(&ctx), &snap)
        .await
        .unwrap_err();
    assert_eq!(err.code, wafer_run::ErrorCode::InvalidArgument);
    // The whole sentence, for the reason the currency test gives.
    assert_eq!(
        err.message,
        "the data snapshot carries a variable of offer \"offer_imported\" that this build \
         refuses, so nothing was imported: variables[0].key: the key \"kilo-grams\" may contain \
         only letters, numbers, and underscores"
    );
    assert!(db::list_all(&ctx, OFFERS_TABLE, Vec::new())
        .await
        .unwrap()
        .is_empty());

    // The same offer with a good key, and two offers each using the same key,
    // import cleanly: the check is per offer.
    let mut other = variable_row("var_other", "kilo_grams");
    other.insert("offer_id".to_string(), json!("offer_other"));
    let snap = snapshot_of(vec![
        (OFFERS_TABLE, vec![offer_row("NZD")]),
        (
            PRODUCTS_VARIABLES_TABLE,
            vec![variable_row("var_good", "kilo_grams"), other],
        ),
    ]);
    data_snapshot::import(&as_dev(&ctx), &snap).await.unwrap();
}

/// A priced, publicly visible offer with the given components and variables:
/// the product and offer rows a bundle carries, active and approved so the
/// public pricing preview reads it.
fn priced_offer_bundle(
    components: Vec<serde_json::Map<String, serde_json::Value>>,
    variables: Vec<serde_json::Map<String, serde_json::Value>>,
) -> DataSnapshot {
    let product = row(json!({
        "id": "prod_imported",
        "name": "Imported",
        "currency": "NZD",
        "status": "active",
        "approval_status": "approved",
        "created_at": STAMP,
        "updated_at": STAMP,
    }));
    let offer = row(json!({
        "id": "offer_imported",
        "product_id": "prod_imported",
        "name": "Imported offer",
        "currency": "NZD",
        "status": "active",
        "version": 1,
        "interval_count": 1,
        "mode": "payment",
        "pricing_model": "components",
        "created_at": STAMP,
        "updated_at": STAMP,
    }));
    snapshot_of(vec![
        (PRODUCTS_TABLE, vec![product]),
        (OFFERS_TABLE, vec![offer]),
        (OFFER_COMPONENTS_TABLE, components),
        (PRODUCTS_VARIABLES_TABLE, variables),
    ])
}

fn fixed_component(id: &str, key: &str, amount: i64) -> serde_json::Map<String, serde_json::Value> {
    row(json!({
        "id": id,
        "offer_id": "offer_imported",
        "component_key": key,
        "label": key,
        "required": true,
        "amount_rule_json": json!({"type": "fixed", "unit_amount_minor": amount}).to_string(),
        "created_at": STAMP,
        "updated_at": STAMP,
    }))
}

async fn ids_for_offer(ctx: &TestContext, table: &str, offer_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = db::list_all(ctx, table, Vec::new())
        .await
        .unwrap()
        .into_iter()
        .filter(|record| record.data.get("offer_id") == Some(&json!(offer_id)))
        .map(|record| record.id)
        .collect();
    ids.sort();
    ids
}

/// The total the public pricing preview quotes for `offer_imported`.
async fn previewed_total(ctx: &TestContext) -> i64 {
    let out = ctx
        .request_json(
            anon_msg("create", "/b/products/pricing/preview"),
            &json!({"offer_id": "offer_imported", "quantity": 1, "inputs": {"kilo_grams": 1}}),
        )
        .await;
    let body = output_http_json(out).await;
    body["amounts"]["total_minor"]
        .as_i64()
        .unwrap_or_else(|| panic!("no total in the preview: {body}"))
}

/// An offer's variables and components are a set the offer owns, and every
/// offer writer replaces that set whole. The import does too: a re-import of
/// a later export, in which the source dropped a component, removed a
/// variable key and added it back (a fresh id under the same key) and
/// re-created a component under its old key, converges on the source's set.
/// Upserting the rows by id instead kept the dropped component — still
/// charged at checkout — gave the offer two `kilo_grams` variables, and
/// tripped the components' `UNIQUE (offer_id, component_key)`.
#[tokio::test]
async fn a_re_import_replaces_each_offers_variables_and_components() {
    let ctx = TestContext::with_products().await.fixture();
    // Rows the bundle never mentions: another offer's component, and a
    // variable that predates offers (`offer_id` empty). Neither is the
    // imported offer's, so neither may be touched.
    seed_row(
        &ctx,
        OFFER_COMPONENTS_TABLE,
        "component_elsewhere",
        json!({
            "offer_id": "offer_elsewhere",
            "component_key": "base",
            "label": "Elsewhere",
            "amount_rule_json": json!({"type": "fixed", "unit_amount_minor": 1}).to_string(),
        }),
    )
    .await;
    seed_row(
        &ctx,
        PRODUCTS_VARIABLES_TABLE,
        "var_unowned",
        json!({"offer_id": "", "name": "kilo_grams", "var_type": "integer", "label": "Legacy"}),
    )
    .await;

    let first = priced_offer_bundle(
        vec![
            fixed_component("component_base", "base", 1000),
            fixed_component("component_extra", "extra", 500),
        ],
        vec![variable_row("var_kg", "kilo_grams")],
    );
    data_snapshot::import(&as_dev(&ctx), &first).await.unwrap();
    assert_eq!(previewed_total(&ctx).await, 1500);

    let later = priced_offer_bundle(
        vec![fixed_component("component_base_again", "base", 1000)],
        vec![variable_row("var_kg_again", "kilo_grams")],
    );
    data_snapshot::import(&as_dev(&ctx), &later).await.unwrap();

    assert_eq!(
        ids_for_offer(&ctx, OFFER_COMPONENTS_TABLE, "offer_imported").await,
        vec!["component_base_again"],
        "the dropped component is gone and the re-created one replaced the old"
    );
    assert_eq!(
        ids_for_offer(&ctx, PRODUCTS_VARIABLES_TABLE, "offer_imported").await,
        vec!["var_kg_again"],
        "one `kilo_grams`, under the source's new id"
    );
    assert_eq!(
        previewed_total(&ctx).await,
        1000,
        "the dropped component is no longer priced"
    );
    assert_eq!(
        ids_for_offer(&ctx, OFFER_COMPONENTS_TABLE, "offer_elsewhere").await,
        vec!["component_elsewhere"],
        "an offer the bundle does not carry keeps its set"
    );
    assert_eq!(
        ids_for_offer(&ctx, PRODUCTS_VARIABLES_TABLE, "").await,
        vec!["var_unowned"],
        "an empty owner id is not an owner"
    );

    // An offer the bundle carries with no children ends with none.
    data_snapshot::import(&as_dev(&ctx), &priced_offer_bundle(Vec::new(), Vec::new()))
        .await
        .unwrap();
    assert!(
        ids_for_offer(&ctx, OFFER_COMPONENTS_TABLE, "offer_imported")
            .await
            .is_empty()
    );
    assert!(
        ids_for_offer(&ctx, PRODUCTS_VARIABLES_TABLE, "offer_imported")
            .await
            .is_empty()
    );
    // And with nothing left to price, the preview refuses rather than quotes.
    let out = ctx
        .request_json(
            anon_msg("create", "/b/products/pricing/preview"),
            &json!({"offer_id": "offer_imported", "quantity": 1}),
        )
        .await;
    assert_ne!(output_http_status(out).await, 200);
}

/// Checkout presets hang off an offer but are NOT a set it owns: each is
/// separately identified (`preset_id` on a checkout request and a Payment
/// Link), so one the destination made for itself survives an import that
/// does not mention it.
#[tokio::test]
async fn an_import_keeps_a_checkout_preset_it_does_not_carry() {
    let ctx = TestContext::with_products().await.fixture();
    seed_row(
        &ctx,
        CHECKOUT_PRESETS_TABLE,
        "preset_local",
        json!({"offer_id": "offer_imported", "name": "Local", "slug": "local"}),
    )
    .await;
    data_snapshot::import(
        &as_dev(&ctx),
        &priced_offer_bundle(
            vec![fixed_component("component_base", "base", 1000)],
            Vec::new(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        ids_for_offer(&ctx, CHECKOUT_PRESETS_TABLE, "offer_imported").await,
        vec!["preset_local"]
    );
}

/// One more active, priced offer of `prod_imported`, beside the one
/// [`priced_offer_bundle`] carries.
fn second_offer_rows(
    offer_id: &str,
) -> (
    serde_json::Map<String, serde_json::Value>,
    serde_json::Map<String, serde_json::Value>,
) {
    let offer = row(json!({
        "id": offer_id,
        "product_id": "prod_imported",
        "name": "Dropped offer",
        "currency": "NZD",
        "status": "active",
        "version": 1,
        "interval_count": 1,
        "mode": "payment",
        "pricing_model": "components",
        "created_at": STAMP,
        "updated_at": STAMP,
    }));
    let mut component = fixed_component(&format!("{offer_id}_base"), "base", 700);
    component.insert("offer_id".to_string(), json!(offer_id));
    (offer, component)
}

/// However many offers a carried product has, one statement clears their
/// variables and one their components, and one archives the offers the product
/// no longer has.
#[tokio::test]
async fn an_import_clears_and_archives_any_number_of_offers_in_one_statement_each() {
    const OFFERS: usize = 150;
    let (ctx, log) = counting_ctx().await;
    // `prod_imported` with `OFFERS` offers of one component each.
    let bundle = |prefix: &str| {
        let mut bundle = priced_offer_bundle(Vec::new(), Vec::new());
        let (offers, components) = (0..OFFERS)
            .map(|n| second_offer_rows(&format!("{prefix}_{n}")))
            .unzip();
        bundle.tables.insert(OFFERS_TABLE.to_string(), offers);
        bundle
            .tables
            .insert(OFFER_COMPONENTS_TABLE.to_string(), components);
        bundle
    };
    let components_of = |prefix: &'static str| {
        let ctx = &ctx;
        async move {
            db::list_all(ctx, OFFER_COMPONENTS_TABLE, Vec::new())
                .await
                .unwrap()
                .iter()
                .filter(|component| component.id.starts_with(prefix))
                .count()
        }
    };
    let archived = |prefix: &'static str| {
        let ctx = &ctx;
        async move {
            db::list_all(ctx, OFFERS_TABLE, Vec::new())
                .await
                .unwrap()
                .iter()
                .filter(|offer| offer.id.starts_with(prefix))
                .filter(|offer| offer.data["status"] == json!("archived"))
                .count()
        }
    };

    data_snapshot::import(&as_dev(&ctx), &bundle("spring"))
        .await
        .unwrap();
    assert_eq!(archived("spring").await, 0);
    let mut summer = bundle("summer");
    data_snapshot::import(&as_dev(&ctx), &summer).await.unwrap();
    assert_eq!(archived("spring").await, OFFERS);
    assert_eq!(
        components_of("spring").await,
        OFFERS,
        "an archived offer is kept whole"
    );
    assert_eq!(components_of("summer").await, OFFERS);

    summer
        .tables
        .insert(OFFER_COMPONENTS_TABLE.to_string(), Vec::new());
    data_snapshot::import(&as_dev(&ctx), &summer).await.unwrap();
    assert_eq!(archived("summer").await, 0);
    assert_eq!(components_of("spring").await, OFFERS);
    assert_eq!(components_of("summer").await, 0);

    let (clears, archive, product) = (2, 1, 1);
    assert_eq!(
        log.lock().unwrap().batch_ops,
        [
            clears + product + 2 * OFFERS,
            clears + archive + product + 2 * OFFERS,
            clears + product + OFFERS,
        ]
    );
}

/// The HTTP status the public pricing preview answers for `offer_id`.
async fn preview_status(ctx: &TestContext, offer_id: &str) -> u16 {
    let out = ctx
        .request_json(
            anon_msg("create", "/b/products/pricing/preview"),
            &json!({"offer_id": offer_id, "quantity": 1}),
        )
        .await;
    output_http_status(out).await
}

async fn offer_record(ctx: &TestContext, offer_id: &str) -> db::Record {
    db::get(ctx, OFFERS_TABLE, offer_id).await.unwrap()
}

/// Offers belong to their product, so an import that carries a product
/// carries that product's offer set — but an offer can be named by orders
/// (`line_items.offer_id`), subscription items, entitlements and Payment
/// Links, so one the bundle no longer has is ARCHIVED, exactly as the
/// products block retires an offer, rather than deleted: it can no longer be
/// previewed or bought, and every order that names it still reads.
///
/// Offers of a product the bundle does not carry, and an offer that was
/// already archived, are left exactly as they were.
#[tokio::test]
async fn a_re_import_archives_the_offers_a_carried_product_no_longer_has() {
    let ctx = TestContext::with_products().await.fixture();
    // A product (and its active offer) this destination has that no bundle
    // below carries.
    seed_row(
        &ctx,
        PRODUCTS_TABLE,
        "prod_local",
        json!({"name": "Local", "status": "active", "approval_status": "approved"}),
    )
    .await;
    seed_row(
        &ctx,
        OFFERS_TABLE,
        "offer_local",
        json!({"product_id": "prod_local", "name": "Local", "status": "active"}),
    )
    .await;
    // An offer of the carried product that was already archived here.
    seed_row(
        &ctx,
        OFFERS_TABLE,
        "offer_retired",
        json!({
            "product_id": "prod_imported",
            "name": "Retired",
            "status": "archived",
            "created_at": STAMP,
            "updated_at": STAMP,
        }),
    )
    .await;

    let mut first = priced_offer_bundle(
        vec![fixed_component("component_base", "base", 1000)],
        Vec::new(),
    );
    let (dropped, dropped_component) = second_offer_rows("offer_dropped");
    first.tables.get_mut(OFFERS_TABLE).unwrap().push(dropped);
    first
        .tables
        .get_mut(OFFER_COMPONENTS_TABLE)
        .unwrap()
        .push(dropped_component);
    data_snapshot::import(&as_dev(&ctx), &first).await.unwrap();
    assert_eq!(
        preview_status(&ctx, "offer_dropped").await,
        200,
        "the first import drops nothing"
    );

    // An order placed against the offer the next bundle drops.
    seed_row(
        &ctx,
        PURCHASES_TABLE,
        "purchase_dropped",
        json!({"user_id": "buyer_1", "buyer_user_id": "buyer_1", "status": "completed"}),
    )
    .await;
    seed_row(
        &ctx,
        LINE_ITEMS_TABLE,
        "line_dropped",
        json!({
            "purchase_id": "purchase_dropped",
            "product_id": "prod_imported",
            "product_name": "Imported",
            "offer_id": "offer_dropped",
            "component_id": "offer_dropped_base",
        }),
    )
    .await;

    let later = priced_offer_bundle(
        vec![fixed_component("component_base", "base", 1000)],
        Vec::new(),
    );
    data_snapshot::import(&as_dev(&ctx), &later).await.unwrap();

    let archived = offer_record(&ctx, "offer_dropped").await;
    assert_eq!(archived.data["status"], json!("archived"));
    assert_ne!(
        archived.data["updated_at"],
        json!(STAMP),
        "archiving stamps the row, as the products block's own archive does"
    );
    assert_eq!(
        preview_status(&ctx, "offer_dropped").await,
        404,
        "an archived offer cannot be previewed or bought"
    );
    // It is kept whole, not just as a row: the admin reads it, components and
    // all, as an archived offer.
    let out = ctx
        .dispatch_resolved(admin_msg(
            "retrieve",
            "/b/products/api/admin/products/prod_imported/offers/offer_dropped",
        ))
        .await;
    let body = output_http_json(out).await;
    assert_eq!(body["status"], json!("archived"), "{body}");
    assert_eq!(
        body["offer"]["components"][0]["key"],
        json!("base"),
        "{body}"
    );
    // And the order that names it still reads.
    let out = ctx
        .dispatch_resolved(admin_msg(
            "retrieve",
            "/b/products/api/admin/purchases/purchase_dropped",
        ))
        .await;
    let body = output_http_json(out).await;
    assert_eq!(
        body["line_items"][0]["offer_id"],
        json!("offer_dropped"),
        "{body}"
    );

    // The offer the bundle carries is untouched by the archival.
    assert_eq!(
        offer_record(&ctx, "offer_imported").await.data["status"],
        json!("active")
    );
    assert_eq!(preview_status(&ctx, "offer_imported").await, 200);
    // Another product's offer is untouched.
    assert_eq!(
        offer_record(&ctx, "offer_local").await.data["status"],
        json!("active")
    );
    // An offer already archived is not archived again.
    assert_eq!(
        offer_record(&ctx, "offer_retired").await.data["updated_at"],
        json!(STAMP)
    );

    // Re-importing converges: nothing left to archive, nothing refused.
    data_snapshot::import(&as_dev(&ctx), &later).await.unwrap();
    assert_eq!(
        offer_record(&ctx, "offer_dropped").await.data["status"],
        json!("archived")
    );
}
