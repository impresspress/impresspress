//! `impresspress__admin__applied_migrations`: the per-file migration ledger.
//! One row per migration file a block has applied, written in the same
//! transaction as the file's own statements, so a row exists exactly when its
//! file's statements committed (`migration_helper`'s module docs say how the
//! runner plans from it).
//!
//! # Created by the runner, not by a migration file
//!
//! Admin's `001` cannot create it: the ledger has to exist before admin's
//! first file can be recorded in it, and admin's 001 has shipped. So
//! the runner sends [`create_table_sql`] — `CREATE TABLE IF NOT EXISTS`, built
//! with `wafer_sql_utils::ddl` — before it reads the ledger, once for each
//! block whose migrations it plans. `ensure_schema_table` is not used: D1
//! refuses it, because there the schema is migration-owned.
//!
//! # Who reads and writes it
//!
//! Every block reads its own rows, under WRAP, through [`list_for_block`]
//! (admin grants `read("*", TABLE)`); a pre-build apply (the native server's
//! of admin's list, the browser's of every list) reads through
//! [`list_for_block_via_service`]. The seeding of the variables from an
//! environment asks [`ran_here_via_service`] how old their table is. Rows are
//! written only inside a migration file's transaction, as the statement
//! [`insert_statement`] renders, which goes over the `__ddl__` channel with
//! the file's own statements. That channel already runs any statement, so the
//! ledger needs no write grant.
//!
//! The KV row cache never holds it: `cache_key::classify_table` names only
//! `variables` and `block_settings`.

use std::{collections::HashMap, sync::Arc};

use serde_json::{json, Value};
use wafer_block::db::{Filter, FilterOp, ListOptions};
use wafer_core::interfaces::database::service::{
    col_string, col_text, default_empty, pk, DatabaseError, DatabaseService, RawStatement,
    RecordData, Table,
};
use wafer_run::{context::Context, ErrorCode, WaferError};
use wafer_sql_utils::Backend;

use crate::{
    db_read::{self, Bound},
    util::RecordExt,
};

pub const TABLE: &str = "impresspress__admin__applied_migrations";

/// How a row came to be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The runner ran the file's statements, in the transaction that wrote
    /// this row.
    Ran,
    /// Recorded without running: the block's `block_settings.current_hash`,
    /// stamped by a runner from before the ledger only after a whole list had
    /// run, is a list state whose reviewed history entry says this file is
    /// applied in it (`migration_helper::HistoricalState`).
    Adopted,
}

impl Origin {
    /// The column's spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ran => "ran",
            Self::Adopted => "adopted",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "ran" => Some(Self::Ran),
            "adopted" => Some(Self::Adopted),
            _ => None,
        }
    }
}

/// One row of the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedMigration {
    pub id: String,
    /// Spelled as in `block_settings.block_name`, e.g. `wafer-run/auth`.
    pub block_name: String,
    /// The file's basename without the dialect suffix, e.g.
    /// `016_roles_are_grants`.
    pub file_name: String,
    /// `migration_helper::content_hash` of the file as it was applied, in the
    /// dialect this database runs.
    pub content_sha256: String,
    /// RFC 3339.
    pub applied_at: String,
    pub origin: Origin,
    /// For an [`Origin::Adopted`] row, the pre-ledger list hash
    /// (`block_settings.current_hash`) it was adopted from; empty for a row
    /// that ran.
    pub adopted_from: String,
}

impl AppliedMigration {
    /// A row for `file_name` of `block_name`, run now, with a fresh id.
    pub fn ran(block_name: &str, file_name: &str, content_sha256: &str) -> Self {
        Self::new(block_name, file_name, content_sha256, Origin::Ran, "")
    }

    /// A row for `file_name` of `block_name`, adopted now from the pre-ledger
    /// list hash `adopted_from`, with a fresh id.
    pub fn adopted(
        block_name: &str,
        file_name: &str,
        content_sha256: &str,
        adopted_from: &str,
    ) -> Self {
        Self::new(
            block_name,
            file_name,
            content_sha256,
            Origin::Adopted,
            adopted_from,
        )
    }

    fn new(
        block_name: &str,
        file_name: &str,
        content_sha256: &str,
        origin: Origin,
        adopted_from: &str,
    ) -> Self {
        Self {
            id: format!("am_{}", uuid::Uuid::new_v4()),
            block_name: block_name.to_string(),
            file_name: file_name.to_string(),
            content_sha256: content_sha256.to_string(),
            applied_at: crate::util::now_rfc3339(),
            origin,
            adopted_from: adopted_from.to_string(),
        }
    }

    /// Decode one row. Every column but `adopted_from` (empty for a row that
    /// ran) is required: a row the runner cannot read is refused rather than
    /// skipped, because a skipped row would read as a file that never ran,
    /// and the runner would run it again.
    pub fn from_record(id: &str, data: &RecordData) -> Result<Self, String> {
        let field = |name: &str| {
            let value = data.str_field(name);
            if value.is_empty() {
                Err(format!("{TABLE} row `{id}` has no {name}"))
            } else {
                Ok(value.to_string())
            }
        };
        let origin = field("origin")?;
        let origin = Origin::parse(&origin)
            .ok_or_else(|| format!("{TABLE} row `{id}` has an unknown origin `{origin}`"))?;
        let adopted_from = data.str_field("adopted_from").to_string();
        if (origin == Origin::Adopted) == adopted_from.is_empty() {
            return Err(format!(
                "{TABLE} row `{id}` is `{}` but its adopted_from is {:?}",
                origin.as_str(),
                adopted_from
            ));
        }
        Ok(Self {
            id: id.to_string(),
            block_name: field("block_name")?,
            file_name: field("file_name")?,
            content_sha256: field("content_sha256")?,
            applied_at: field("applied_at")?,
            origin,
            adopted_from,
        })
    }

    /// The column map this row inserts as.
    pub fn to_data(&self) -> HashMap<String, Value> {
        HashMap::from([
            ("id".to_string(), json!(self.id)),
            ("block_name".to_string(), json!(self.block_name)),
            ("file_name".to_string(), json!(self.file_name)),
            ("content_sha256".to_string(), json!(self.content_sha256)),
            ("applied_at".to_string(), json!(self.applied_at)),
            ("origin".to_string(), json!(self.origin.as_str())),
            ("adopted_from".to_string(), json!(self.adopted_from)),
        ])
    }
}

/// The ledger's schema. `UNIQUE(block_name, file_name)` is what makes a row
/// the claim on its file: a second migrator's insert of the same file is
/// refused, and its transaction with it.
fn table() -> Table {
    let mut table = Table::new(TABLE);
    table.columns = vec![
        pk("id"),
        col_string("block_name"),
        col_string("file_name"),
        col_string("content_sha256"),
        col_text("applied_at"),
        col_string("origin"),
        col_string("adopted_from").def(default_empty()),
    ];
    table.unique_keys = vec![vec!["block_name".to_string(), "file_name".to_string()]];
    table
}

/// `CREATE TABLE IF NOT EXISTS` for the ledger, in `backend`'s dialect.
pub fn create_table_sql(backend: Backend) -> Result<String, String> {
    wafer_sql_utils::ddl::build_create_table(&table(), backend)
        .map(|statement| statement.sql)
        .map_err(|e| format!("render the {TABLE} schema: {e}"))
}

/// The `INSERT` that records `row`, in `backend`'s dialect, as one statement
/// of a migration file's transaction.
pub fn insert_statement(row: &AppliedMigration, backend: Backend) -> RawStatement {
    let mut data: Vec<(String, Value)> = row.to_data().into_iter().collect();
    // A stable column order, so the same row always renders the same text.
    data.sort_by(|(a, _), (b, _)| a.cmp(b));
    let statement = wafer_sql_utils::query::build_insert(TABLE, &data, backend);
    RawStatement {
        query: statement.sql,
        args: wafer_sql_utils::value::sea_values_to_json(statement.values),
    }
}

fn block_filter(block_name: &str) -> Vec<Filter> {
    vec![Filter {
        field: "block_name".into(),
        operator: FilterOp::Equal,
        value: Value::String(block_name.to_string()),
    }]
}

fn decode<'a>(
    records: impl IntoIterator<Item = (&'a str, &'a RecordData)>,
) -> Result<Vec<AppliedMigration>, String> {
    records
        .into_iter()
        .map(|(id, data)| AppliedMigration::from_record(id, data))
        .collect()
}

/// Every row `block_name` has, in no particular order, read as the block
/// itself under WRAP. A row that does not decode fails the read.
pub async fn list_for_block(
    ctx: &dyn Context,
    block_name: &str,
) -> Result<Vec<AppliedMigration>, WaferError> {
    let records = db_read::list_bounded(
        ctx,
        TABLE,
        block_filter(block_name),
        Bound::OnePer("migration file the block ships"),
    )
    .await?;
    decode(records.iter().map(|r| (r.id.as_str(), &r.data)))
        .map_err(|e| WaferError::new(ErrorCode::Internal, e))
}

/// [`list_for_block`] over the platform [`DatabaseService`], for the native
/// server's pre-build apply of admin's list, which runs before any `Context`
/// exists. Same bound: more rows than [`db_read::UNPAGED_LIMIT`] is a fault,
/// not a page.
pub async fn list_for_block_via_service(
    db: &Arc<dyn DatabaseService>,
    block_name: &str,
) -> Result<Vec<AppliedMigration>, DatabaseError> {
    let listed = db
        .list(
            TABLE,
            &ListOptions {
                filters: block_filter(block_name),
                limit: Some(db_read::UNPAGED_LIMIT + 1),
                skip_count: true,
                ..Default::default()
            },
        )
        .await?;
    if listed.records.len() > db_read::UNPAGED_LIMIT as usize {
        return Err(DatabaseError::Internal(format!(
            "{TABLE} holds more than {} rows for {block_name}, one per migration file it ships",
            db_read::UNPAGED_LIMIT
        )));
    }
    decode(listed.records.iter().map(|r| (r.id.as_str(), &r.data))).map_err(DatabaseError::Internal)
}

/// Whether this database ran `file_name` of `block_name` itself. `false` for a
/// file it adopted from a runner from before the ledger, and for one it has no
/// row for.
pub async fn ran_here_via_service(
    db: &Arc<dyn DatabaseService>,
    block_name: &str,
    file_name: &str,
) -> Result<bool, DatabaseError> {
    let rows = list_for_block_via_service(db, block_name).await?;
    Ok(rows
        .iter()
        .any(|row| row.file_name == file_name && row.origin == Origin::Ran))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codec: a row reads back as it was written, and a row with an
    /// unknown origin, a missing column, or an `adopted_from` that does not
    /// match its origin is refused, not skipped.
    #[test]
    fn a_row_round_trips_and_a_bad_one_is_refused() {
        let ran = AppliedMigration::ran("impresspress/probe", "002_b", "def");
        let ran_data: RecordData = ran.to_data().into_iter().collect();
        assert_eq!(
            AppliedMigration::from_record(&ran.id, &ran_data),
            Ok(ran.clone())
        );
        let mut ran_with_origin = ran_data;
        ran_with_origin.insert("adopted_from".into(), json!("0f4bad57"));
        assert!(AppliedMigration::from_record(&ran.id, &ran_with_origin).is_err());

        let row = AppliedMigration::adopted("impresspress/probe", "001_a", "abc", "0f4bad57");
        let data: RecordData = row.to_data().into_iter().collect();
        assert_eq!(
            AppliedMigration::from_record(&row.id, &data),
            Ok(row.clone())
        );

        let mut unknown = data.clone();
        unknown.insert("origin".into(), json!("guessed"));
        assert!(AppliedMigration::from_record(&row.id, &unknown).is_err());

        let mut adopted_from_nothing = data.clone();
        adopted_from_nothing.insert("adopted_from".into(), json!(""));
        assert!(AppliedMigration::from_record(&row.id, &adopted_from_nothing).is_err());

        let mut missing = data;
        missing.shift_remove("content_sha256");
        assert!(AppliedMigration::from_record(&row.id, &missing).is_err());
    }

    /// A database ran the files it installed itself, and the ones a site from
    /// before the ledger still lacked; not what that site had, nor a file it has
    /// no row for.
    #[tokio::test]
    async fn an_adopted_file_did_not_run_here() {
        use crate::{
            blocks::admin::{
                migrations::{ADMIN_SCHEMA, DEFAULT_ROLES},
                ADMIN_BLOCK_ID,
            },
            test_support::TestContext,
        };

        let new = TestContext::with_admin().await;
        let older = TestContext::with_admin_from_before_edit_tracking().await;
        for (site, file, ran) in [
            (&new, ADMIN_SCHEMA, true),
            (&older, ADMIN_SCHEMA, false),
            (&older, DEFAULT_ROLES, true),
            (&new, "999_not_shipped", false),
        ] {
            let answer = ran_here_via_service(&site.database_service(), ADMIN_BLOCK_ID, file)
                .await
                .expect("read the ledger");
            assert_eq!(answer, ran, "{file}");
        }
    }

    /// The schema the runner creates: the unique pair that makes the insert
    /// the claim on a file, in both dialects.
    #[test]
    fn the_schema_makes_block_and_file_unique() {
        for backend in [Backend::Sqlite, Backend::Postgres] {
            let sql = create_table_sql(backend).expect("render");
            assert!(
                sql.starts_with(&format!("CREATE TABLE IF NOT EXISTS \"{TABLE}\"")),
                "{sql}"
            );
            assert!(
                sql.contains("UNIQUE(\"block_name\", \"file_name\")"),
                "{sql}"
            );
        }
    }
}
