//! The proof behind auth's `019_rate_limits_anew`, on both dialects.
//!
//! Driven by `tests/migration_rate_limits_anew.rs` (SQLite) and by
//! `impresspress-native`'s `tests/postgres_migration_history.rs` (the
//! `postgres` lane), over databases the caller provides, empty.
//!
//! A site of the release before 019, with two counters of another day, 011's
//! index and a window that is open, is updated through the real runner. The
//! table is empty then, has no index on `updated_at`, and the whole schema is
//! the one a new site gets. Its columns are the ones it had, because a program
//! of that release may still count beside the new one. A site that has lost the
//! table ends with the same schema.

use std::{collections::HashMap, sync::Arc};

use serde_json::json;
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::Backend;

use super::migration_history::{self as history, NewDatabase, Schema, Table};
use crate::blocks::auth::{
    migrations::{MIGRATIONS, RATE_LIMITS_ANEW},
    repo::rate_limits::TABLE,
};

/// What is wrong after the update of each site, if anything.
pub async fn check(backend: Backend, new_db: NewDatabase<'_>) -> Result<Vec<String>, String> {
    let fresh = history::fresh_install(&new_db().await, backend, &MIGRATIONS).await?;
    let mut problems = Vec::new();

    let db = new_db().await;
    history::before_file(&db, backend, &MIGRATIONS, RATE_LIMITS_ANEW).await?;
    let before = counters(&Schema::read(&db, backend).await?)?;
    if !indexes_updated_at(&before) {
        return Err(format!("011's index is not there: {:?}", before.indexes));
    }
    let now = chrono::Utc::now().timestamp();
    for (key, began) in [("a:auth", 0), ("b:auth", now - 90_000), ("c:auth", now)] {
        count(&db, key, began).await?;
    }
    if let Some(updated) = update(&db, backend, &fresh, &mut problems).await? {
        let after = counters(&updated)?;
        if indexes_updated_at(&after) {
            problems.push(format!("still indexed: {:?}", after.indexes));
        }
        if after.columns != before.columns {
            problems.push(format!(
                "the columns were {:?} and are {:?}",
                before.columns, after.columns
            ));
        }
    }

    let db = new_db().await;
    history::before_file(&db, backend, &MIGRATIONS, RATE_LIMITS_ANEW).await?;
    // Test-fixture setup: a table removed by hand.
    db.exec_raw(&format!("DROP TABLE {TABLE}"), &[])
        .await
        .map_err(|e| format!("drop the table by hand: {e}"))?;
    update(&db, backend, &fresh, &mut problems).await?;
    Ok(problems)
}

/// Update a site through today's list. Its table must be empty then, and its
/// schema `fresh`. Returns that schema, unless the update failed.
async fn update(
    db: &Arc<dyn DatabaseService>,
    backend: Backend,
    fresh: &Schema,
    problems: &mut Vec<String>,
) -> Result<Option<Schema>, String> {
    if let Err(e) = history::upgrade(db, backend, &MIGRATIONS).await {
        problems.push(format!("the update failed: {e}"));
        return Ok(None);
    }
    let left = db
        .count(TABLE, &[])
        .await
        .map_err(|e| format!("count the counters: {e}"))?;
    if left != 0 {
        problems.push(format!("{left} counters are left"));
    }
    let schema = Schema::read(db, backend).await?;
    if schema != *fresh {
        problems.push(format!(
            "not a new site's schema: {:?}",
            schema.compare(fresh)
        ));
    }
    Ok(Some(schema))
}

fn counters(schema: &Schema) -> Result<Table, String> {
    schema
        .tables
        .get(TABLE)
        .cloned()
        .ok_or_else(|| format!("there is no {TABLE}"))
}

fn indexes_updated_at(table: &Table) -> bool {
    table
        .indexes
        .iter()
        .any(|index| index.columns.iter().any(|column| column == "updated_at"))
}

/// A counter of `key` whose window began at `began`, in seconds since 1970.
async fn count(db: &Arc<dyn DatabaseService>, key: &str, began: i64) -> Result<(), String> {
    let stamp = chrono::DateTime::from_timestamp(began, 0)
        .ok_or_else(|| format!("{began} is not a time"))?
        .to_rfc3339();
    let row = HashMap::from([
        ("id".to_string(), json!(format!("id of {key}"))),
        ("key".to_string(), json!(key)),
        ("count".to_string(), json!(3)),
        ("window_start".to_string(), json!(began)),
        ("created_at".to_string(), json!(stamp)),
        ("updated_at".to_string(), json!(stamp)),
    ]);
    db.create(TABLE, row)
        .await
        .map(drop)
        .map_err(|e| format!("store the counter {key}: {e}"))
}
