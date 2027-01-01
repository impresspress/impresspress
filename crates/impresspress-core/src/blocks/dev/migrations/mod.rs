//! Dev sandbox block migrations, applied through the standard migration gate.

const SQL_001_SQLITE: &str = include_str!("001_dev_schema.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_001_POSTGRES: &str = include_str!("001_dev_schema.postgres.sql");
const SQL_002_SQLITE: &str = include_str!("002_build_artifact_bytes.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_002_POSTGRES: &str = include_str!("002_build_artifact_bytes.postgres.sql");
const SQL_003_SQLITE: &str = include_str!("003_seed_info.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_003_POSTGRES: &str = include_str!("003_seed_info.postgres.sql");
const SQL_004_SQLITE: &str = include_str!("004_seed_llms_text.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_004_POSTGRES: &str = include_str!("004_seed_llms_text.postgres.sql");
const SQL_005_SQLITE: &str = include_str!("005_stamped_columns.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_005_POSTGRES: &str = include_str!("005_stamped_columns.postgres.sql");
const SQL_006_SQLITE: &str = include_str!("006_first_seed_check.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_006_POSTGRES: &str = include_str!("006_first_seed_check.postgres.sql");
const SQL_007_SQLITE: &str = include_str!("007_project.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_007_POSTGRES: &str = include_str!("007_project.postgres.sql");
const SQL_008_SQLITE: &str = include_str!("008_brought_by.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_008_POSTGRES: &str = include_str!("008_brought_by.postgres.sql");
const SQL_009_SQLITE: &str = include_str!("009_project_site_sha256.sqlite.sql");
#[cfg(feature = "postgres")]
const SQL_009_POSTGRES: &str = include_str!("009_project_site_sha256.postgres.sql");

pub(crate) const SQLITE_MIGRATIONS: &[(&str, &str)] = &[
    ("001_dev_schema", SQL_001_SQLITE),
    ("002_build_artifact_bytes", SQL_002_SQLITE),
    ("003_seed_info", SQL_003_SQLITE),
    ("004_seed_llms_text", SQL_004_SQLITE),
    ("005_stamped_columns", SQL_005_SQLITE),
    ("006_first_seed_check", SQL_006_SQLITE),
    ("007_project", SQL_007_SQLITE),
    ("008_brought_by", SQL_008_SQLITE),
    ("009_project_site_sha256", SQL_009_SQLITE),
];

#[cfg(feature = "postgres")]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[
    ("001_dev_schema", SQL_001_POSTGRES),
    ("002_build_artifact_bytes", SQL_002_POSTGRES),
    ("003_seed_info", SQL_003_POSTGRES),
    ("004_seed_llms_text", SQL_004_POSTGRES),
    ("005_stamped_columns", SQL_005_POSTGRES),
    ("006_first_seed_check", SQL_006_POSTGRES),
    ("007_project", SQL_007_POSTGRES),
    ("008_brought_by", SQL_008_POSTGRES),
    ("009_project_site_sha256", SQL_009_POSTGRES),
];
#[cfg(not(feature = "postgres"))]
pub(crate) const POSTGRES_MIGRATIONS: &[(&str, &str)] = &[];

/// This block's migrations as its `lifecycle(Init)` applies them, and as
/// [`crate::blocks::all_block_migrations`] lists them: both dialects' files
/// and both dialects' pre-ledger history (`crate::migration_history`).
pub(crate) const MIGRATIONS: crate::migration_helper::BlockMigrations =
    crate::migration_helper::BlockMigrations {
        block: super::BLOCK_NAME,
        sqlite: SQLITE_MIGRATIONS,
        postgres: POSTGRES_MIGRATIONS,
        sqlite_history: crate::migration_history::dev::SQLITE,
        postgres_history: crate::migration_history::dev::POSTGRES,
    };
