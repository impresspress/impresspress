//! Auth's `019_rate_limits_anew` on SQLite, through the real runner: a site
//! with counters is updated, and has the table a new site gets, empty
//! (`impresspress_core::test_support::rate_limits_anew`; the PostgreSQL lane is
//! `impresspress-native`'s `tests/postgres_migration_history.rs`).

use std::sync::{Arc, Mutex};

use impresspress_core::test_support::rate_limits_anew;
use wafer_block_sqlite::service::{SQLiteDatabaseService, StatementLimits};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::Backend;

#[tokio::test(flavor = "multi_thread")]
async fn auth_019_starts_the_rate_limit_counters_anew() {
    let dirs = Mutex::new(Vec::new());
    let new_db = || {
        let dir = tempfile::tempdir().expect("tempdir");
        // File-backed, as native opens one, and held to D1's limits on a
        // statement.
        let db: Arc<dyn DatabaseService> = Arc::new(
            SQLiteDatabaseService::open_with_limits(
                dir.path().join("db.sqlite3").to_str().expect("utf-8 path"),
                StatementLimits::D1,
            )
            .expect("open sqlite"),
        );
        dirs.lock().expect("dirs").push(dir);
        Box::pin(async move { db }) as std::pin::Pin<Box<dyn std::future::Future<Output = _>>>
    };
    let problems = rate_limits_anew::check(Backend::Sqlite, &new_db)
        .await
        .expect("the two sites are set up");
    assert!(problems.is_empty(), "{problems:#?}");
}
