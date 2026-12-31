//! Contact block migrations. Delegated to `crate::migration_helper`.
//!
//! The dialect's list is chosen by [`crate::migration_helper::db_backend`]
//! (the runtime's `IMPRESSPRESS_DB_TYPE`). The actual apply + gating +
//! statement splitting lives in [`crate::migration_helper::apply_pending`].

const SQL_001_SQLITE: &str = include_str!("001_contact_messages.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_001_POSTGRES: &str = include_str!("001_contact_messages.postgres.sql");

const SQL_002_SQLITE: &str = include_str!("002_messages_seen.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_002_POSTGRES: &str = include_str!("002_messages_seen.postgres.sql");

/// Ordered SQLite migration scripts for this block, as `(basename, content)`
/// pairs. Feeds the runtime `lifecycle_init` apply path.
pub(crate) const SQLITE_MIGRATIONS: &[(&str, &str)] = &[
    ("001_contact_messages", SQL_001_SQLITE),
    ("002_messages_seen", SQL_002_SQLITE),
];

/// Ordered PostgreSQL migration scripts, matching [`SQLITE_MIGRATIONS`]. Empty
/// when the `postgres` feature is off — see `files::migrations`'s doc for the
/// rationale (Cloudflare/D1 never selects postgres; don't embed dead SQL).
#[cfg(feature = "postgres")]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[
    ("001_contact_messages", SQL_001_POSTGRES),
    ("002_messages_seen", SQL_002_POSTGRES),
];
#[cfg(not(feature = "postgres"))]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[];

/// This block's migrations as its `lifecycle(Init)` applies them, and as
/// [`crate::blocks::all_block_migrations`] lists them: both dialects' files
/// and both dialects' pre-ledger history (`crate::migration_history`), which
/// is empty: the block came after the ledger.
pub(crate) const MIGRATIONS: crate::migration_helper::BlockMigrations =
    crate::migration_helper::BlockMigrations {
        block: "impresspress/contact",
        sqlite: SQLITE_MIGRATIONS,
        postgres: POSTGRES_MIGRATIONS,
        sqlite_history: crate::migration_history::contact::SQLITE,
        postgres_history: crate::migration_history::contact::POSTGRES,
    };

#[cfg(test)]
mod tests {
    #[cfg(feature = "postgres")]
    use super::{SQL_001_POSTGRES, SQL_002_POSTGRES};
    use super::{SQL_001_SQLITE, SQL_002_SQLITE};

    /// The statement splitter splits on every `;` outside a `--` comment, so
    /// a stray one inside a comment or a literal would drop DDL without a
    /// word: the first file has one table and two indexes, the second one
    /// column and one index.
    fn assert_table_and_indexes(sql: &str) {
        assert_eq!(sql.matches("CREATE TABLE IF NOT EXISTS ").count(), 1);
        assert_eq!(sql.matches("CREATE INDEX IF NOT EXISTS ").count(), 2);
        assert_eq!(sql.matches(';').count(), 3);
        assert!(sql.contains(super::super::service::TABLE));
    }

    fn assert_column_and_index(sql: &str) {
        assert_eq!(sql.matches(" ADD COLUMN ").count(), 1);
        assert_eq!(sql.matches("CREATE INDEX IF NOT EXISTS ").count(), 1);
        assert_eq!(sql.matches(';').count(), 2);
    }

    /// Whether they were read, nobody knows.
    #[test]
    fn messages_that_are_there_before_the_column_are_not_new() {
        let db = rusqlite::Connection::open_in_memory().expect("open a database");
        db.execute_batch(SQL_001_SQLITE).expect("the first file");
        let insert = format!(
            "INSERT INTO {} (id, name, email, message, content_hash, created_at, updated_at) \
             VALUES ('before', 'Ann', 'ann@example.test', 'Hello', '', '', '')",
            super::super::service::TABLE
        );
        db.execute(&insert, []).expect("a message");
        db.execute_batch(SQL_002_SQLITE).expect("the second file");
        let seen_at: Option<String> = db
            .query_row(
                &format!("SELECT seen_at FROM {}", super::super::service::TABLE),
                [],
                |row| row.get(0),
            )
            .expect("the message");
        assert_eq!(seen_at.as_deref(), Some(""));
    }

    #[test]
    fn sqlite_script_has_expected_tables_and_indexes() {
        assert_table_and_indexes(SQL_001_SQLITE);
        assert_column_and_index(SQL_002_SQLITE);
    }

    #[test]
    #[cfg(feature = "postgres")]
    fn postgres_script_has_expected_tables_and_indexes() {
        assert_table_and_indexes(SQL_001_POSTGRES);
        assert_column_and_index(SQL_002_POSTGRES);
    }
}
