//! Site block migrations. Delegated to `crate::migration_helper`.
//!
//! The dialect's list is chosen by [`crate::migration_helper::db_backend`]
//! (the runtime's `IMPRESSPRESS_DB_TYPE`). The actual apply + gating +
//! statement splitting lives in [`crate::migration_helper::apply_pending`].

const SQL_001_SQLITE: &str = include_str!("001_site.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_001_POSTGRES: &str = include_str!("001_site.postgres.sql");

/// Ordered SQLite migration scripts for this block, as `(basename, content)`
/// pairs. Feeds the runtime `lifecycle_init` apply path.
pub(crate) const SQLITE_MIGRATIONS: &[(&str, &str)] = &[("001_site", SQL_001_SQLITE)];

/// Ordered PostgreSQL migration scripts, matching [`SQLITE_MIGRATIONS`]. Empty
/// when the `postgres` feature is off — see `files::migrations`'s doc for the
/// rationale (Cloudflare/D1 never selects postgres; don't embed dead SQL).
#[cfg(feature = "postgres")]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[("001_site", SQL_001_POSTGRES)];
#[cfg(not(feature = "postgres"))]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[];

/// This block's migrations as its `lifecycle(Init)` applies them, and as
/// [`crate::blocks::all_block_migrations`] lists them: both dialects' files
/// and both dialects' pre-ledger history (`crate::migration_history`), which
/// is empty: the block came after the ledger.
pub(crate) const MIGRATIONS: crate::migration_helper::BlockMigrations =
    crate::migration_helper::BlockMigrations {
        block: "impresspress/site",
        sqlite: SQLITE_MIGRATIONS,
        postgres: POSTGRES_MIGRATIONS,
        sqlite_history: crate::migration_history::site::SQLITE,
        postgres_history: crate::migration_history::site::POSTGRES,
    };

#[cfg(test)]
mod tests {
    #[cfg(feature = "postgres")]
    use super::SQL_001_POSTGRES;
    use super::SQL_001_SQLITE;

    /// The statement splitter splits on every `;` outside a `--` comment, so
    /// a stray one inside a literal would drop DDL without a word: each file
    /// has four tables and two indexes.
    fn assert_tables_and_indexes(sql: &str) {
        assert_eq!(sql.matches("CREATE TABLE IF NOT EXISTS ").count(), 4);
        assert_eq!(sql.matches("CREATE INDEX IF NOT EXISTS ").count(), 2);
        assert_eq!(sql.matches(';').count(), 6);
        for table in super::super::TABLES {
            assert!(sql.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")));
        }
    }

    #[test]
    fn sqlite_script_has_expected_tables_and_indexes() {
        assert_tables_and_indexes(SQL_001_SQLITE);
    }

    #[test]
    #[cfg(feature = "postgres")]
    fn postgres_script_has_expected_tables_and_indexes() {
        assert_tables_and_indexes(SQL_001_POSTGRES);
    }
}
