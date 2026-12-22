//! The PostgreSQL lane of `impresspress-core`'s
//! `tests/admin/sql_explorer_canary.rs`: what the admin SQL explorer's
//! read-only check accepts of its corpus changes nothing on PostgreSQL, whose
//! raw-query path has no read-only connection behind the check
//! (`impresspress_core::blocks::admin::sql_explorer_proof`).
//!
//! It needs a server, so it is `#[ignore]`d; CI's `test-postgres` job runs it
//! with `IMPRESSPRESS_TEST_POSTGRES_URL` naming a database it may create
//! others from.

#![cfg(feature = "postgres")]

use impresspress_core::blocks::admin::sql_explorer_proof;
use wafer_sql_utils::Backend;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn the_accepted_corpus_leaves_a_postgres_database_as_it_was() {
    let url = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let server = impresspress_native::make_postgres_database_service(&url)
        .await
        .expect("connect to PostgreSQL");
    let name = "impresspress_sql_explorer_canary";
    // Test-fixture setup: a database of its own, created fresh.
    server
        .exec_raw(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"), &[])
        .await
        .expect("drop the test's database");
    server
        .exec_raw(&format!("CREATE DATABASE {name}"), &[])
        .await
        .expect("create the test's database");
    let (base, _) = url.rsplit_once('/').expect("a database URL");
    let db = impresspress_native::make_postgres_database_service(&format!("{base}/{name}"))
        .await
        .expect("connect to the test's database");

    let outcome = sql_explorer_proof::check(Backend::Postgres, db)
        .await
        .expect("the canary database works");
    println!(
        "accepted {}, ran {}, demonstrated {}",
        outcome.accepted, outcome.ran, outcome.demonstrated
    );
    assert!(outcome.problems.is_empty(), "{:#?}", outcome.problems);
    assert!(outcome.ran >= 20, "{outcome:?}");
    assert!(outcome.demonstrated >= 8, "{outcome:?}");
}
