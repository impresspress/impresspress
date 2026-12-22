//! The statements the SQL explorer's read-only check is held to, and the check
//! that those of them it accepts write nothing on a real engine.
//!
//! That is evidence about these statements, chosen to cover how a write can be
//! hidden from a check of the text. It says nothing about a statement whose
//! text is a read and whose functions do something else when they run.
//!
//! Driven by `database`'s unit tests (the refusals, and the comparison with a
//! scan of the raw text), by `tests/admin/sql_explorer_canary.rs` (SQLite) and
//! by `impresspress-native`'s `tests/sql_explorer_canary.rs` (PostgreSQL, in
//! the `postgres` lane), each over a database the caller provides.

use std::sync::Arc;

use wafer_core::interfaces::database::service::DatabaseService;
use wafer_run::InputStream;
use wafer_sql_utils::Backend;

use super::database::{handle_query, validate_readonly_query};
use crate::test_support::TestContext;

/// Whose reading of a [`HiddenWrite`] finds the write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Danger {
    /// This backend runs the write when handed the statement through the
    /// explorer's own raw-query path. [`check`] demonstrates it.
    Runs(Backend),
    /// This backend's lexer finds the write, and the explorer's raw-query path
    /// does not run it as written: a second statement (the native drivers
    /// prepare one; sql.js's `exec` runs them all), or a session setting the
    /// row does not make.
    Lexes(Backend),
    /// Neither backend is known to run it: one refuses the statement or stops
    /// reading, so the validator cannot tell where the code ends.
    Unclear,
}

/// A statement with a write that one backend sees as code and a lexer that
/// ignored the ambiguity would take for literal or comment content.
#[derive(Clone, Copy, Debug)]
pub struct HiddenWrite {
    /// The construct the backends read differently.
    pub construct: &'static str,
    pub danger: Danger,
    /// How many arguments the statement binds, on the backend it endangers:
    /// the JSON API passes on the ones its caller sends.
    pub binds: usize,
    pub sql: &'static str,
}

const fn hidden(construct: &'static str, danger: Danger, sql: &'static str) -> HiddenWrite {
    HiddenWrite {
        construct,
        danger,
        binds: 0,
        sql,
    }
}

/// [`hidden`], for a statement with one bind variable.
const fn hidden_binding(construct: &'static str, danger: Danger, sql: &'static str) -> HiddenWrite {
    HiddenWrite {
        binds: 1,
        ..hidden(construct, danger, sql)
    }
}

const PG_RUNS: Danger = Danger::Runs(Backend::Postgres);
const PG_LEXES: Danger = Danger::Lexes(Backend::Postgres);
const LITE_RUNS: Danger = Danger::Runs(Backend::Sqlite);
const LITE_LEXES: Danger = Danger::Lexes(Backend::Sqlite);

/// Every construct `sql_code_view::code_view` calls ambiguous, hiding a write
/// in both shapes: one statement (a data-modifying CTE on PostgreSQL, a CTE in
/// front of the `DELETE` on SQLite) and a piggy-backed second one. After them,
/// the PRAGMA table function that writes, in every way to quote its name.
pub const HIDDEN_WRITES: &[HiddenWrite] = &[
    hidden(
        "backslash in E'…'",
        PG_RUNS,
        r"WITH a AS (SELECT E'\''), b AS (DELETE FROM canary RETURNING *) SELECT '' FROM b --'",
    ),
    hidden(
        "backslash in E'…'",
        PG_LEXES,
        r"SELECT E'\''; DELETE FROM canary; SELECT '' --'",
    ),
    hidden(
        "backslash in '…' with standard_conforming_strings off",
        PG_LEXES,
        r"WITH a AS (SELECT '\''), b AS (DELETE FROM canary RETURNING *) SELECT '' FROM b --'",
    ),
    hidden(
        "backslash in '…' with standard_conforming_strings off",
        PG_LEXES,
        r"SELECT '\''; DELETE FROM canary; SELECT '' --'",
    ),
    hidden(
        "backslash before the quote that ends the literal for SQLite",
        PG_RUNS,
        r"WITH a AS (SELECT E'\' '), b AS (DELETE FROM canary RETURNING *) SELECT 1 FROM b --'",
    ),
    hidden(
        "backslash before the quote that ends the literal for SQLite",
        PG_LEXES,
        r"SELECT E'\' '; DELETE FROM canary --'",
    ),
    hidden(
        "dollar quoting, no tag",
        PG_RUNS,
        "WITH a AS (SELECT $$'$$), b AS (DELETE FROM canary RETURNING *) SELECT $$'$$ FROM b",
    ),
    hidden(
        "dollar quoting, no tag",
        PG_LEXES,
        "SELECT $$'$$; DELETE FROM canary; SELECT $$'$$",
    ),
    hidden(
        "dollar quoting, tagged",
        PG_RUNS,
        "WITH a AS (SELECT $q$'$q$), b AS (DELETE FROM canary RETURNING *) SELECT $q$'$q$ FROM b",
    ),
    hidden(
        "dollar quoting, tagged",
        PG_LEXES,
        "SELECT $q$'$q$; DELETE FROM canary; SELECT $q$'$q$",
    ),
    hidden(
        "dollar quoting, tag beyond ASCII letters",
        PG_RUNS,
        "WITH a AS (SELECT $é_1$'$é_1$), b AS (DELETE FROM canary RETURNING *) \
         SELECT $é_1$'$é_1$ FROM b",
    ),
    hidden(
        "dollar quoting, tag beyond ASCII letters",
        PG_LEXES,
        "SELECT $é_1$'$é_1$; DELETE FROM canary; SELECT $é_1$'$é_1$",
    ),
    hidden(
        "nested block comment read as SQLite does",
        PG_RUNS,
        "WITH a AS (SELECT 1) /* /* */ ' */ , b AS (DELETE FROM canary RETURNING *) \
         SELECT 1 FROM b --'",
    ),
    hidden(
        "nested block comment read as SQLite does",
        PG_LEXES,
        "SELECT 1 /* /* */ ' */ ; DELETE FROM canary --'",
    ),
    hidden(
        "nested block comment read as PostgreSQL does",
        LITE_RUNS,
        "WITH a AS (SELECT 1) /* /* */ DELETE FROM canary -- */",
    ),
    hidden(
        "nested block comment read as PostgreSQL does",
        LITE_LEXES,
        "SELECT 1 /* /* */ ; DELETE FROM canary -- */",
    ),
    hidden(
        "nested opener sharing its star with the closer",
        PG_RUNS,
        "WITH a AS (SELECT 1) /* /*/ ' */ */ , b AS (DELETE FROM canary RETURNING *) \
         SELECT 1 FROM b --'",
    ),
    hidden(
        "nested opener sharing its star with the closer",
        PG_LEXES,
        "SELECT 1 /* /*/ ' */ */ ; DELETE FROM canary --'",
    ),
    hidden(
        "carriage return in a line comment read as SQLite does",
        PG_RUNS,
        "WITH a AS (SELECT 1) -- \r , b AS (DELETE FROM canary RETURNING *) SELECT 1 FROM b",
    ),
    hidden(
        "carriage return in a line comment read as SQLite does",
        PG_LEXES,
        "SELECT 1 -- \r ; DELETE FROM canary",
    ),
    hidden(
        "carriage return in a line comment read as PostgreSQL does",
        LITE_RUNS,
        "WITH a AS (SELECT 1) -- \r'\n DELETE FROM canary --'",
    ),
    hidden(
        "carriage return in a line comment read as PostgreSQL does",
        LITE_LEXES,
        "SELECT 1 -- \r'\n ; DELETE FROM canary --'",
    ),
    hidden(
        "bracketed identifier",
        LITE_RUNS,
        "WITH a AS (SELECT 1 AS [']) DELETE FROM canary --']",
    ),
    hidden(
        "bracketed identifier",
        LITE_LEXES,
        "SELECT 1 AS [']; DELETE FROM canary --']",
    ),
    hidden(
        "backticked identifier",
        LITE_RUNS,
        "WITH a AS (SELECT 1 AS `'`) DELETE FROM canary --'`",
    ),
    hidden(
        "backticked identifier",
        LITE_LEXES,
        "SELECT 1 AS `'`; DELETE FROM canary --'`",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `:`",
        LITE_RUNS,
        "WITH a AS (SELECT :v(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `:`",
        LITE_LEXES,
        "SELECT :v('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `@`",
        LITE_RUNS,
        "WITH a AS (SELECT @v(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `@`",
        LITE_LEXES,
        "SELECT @v('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `$`",
        LITE_RUNS,
        "WITH a AS (SELECT $v(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `$`",
        LITE_LEXES,
        "SELECT $v('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `#`",
        LITE_RUNS,
        "WITH a AS (SELECT #v(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a parenthesised suffix, `#`",
        LITE_LEXES,
        "SELECT #v('); DELETE FROM canary --'",
    ),
    hidden(
        "bracketed identifier holding a double quote",
        LITE_RUNS,
        "WITH a AS (SELECT 1 AS [\"]) DELETE FROM canary --\"",
    ),
    hidden(
        "bracketed identifier holding a double quote",
        LITE_LEXES,
        "SELECT 1 AS [\"]; DELETE FROM canary --\"",
    ),
    hidden_binding(
        "bind variable whose suffix holds a double quote",
        LITE_RUNS,
        "WITH a AS (SELECT :v(\")) DELETE FROM canary --\"",
    ),
    hidden_binding(
        "bind variable whose suffix holds a double quote",
        LITE_LEXES,
        "SELECT :v(\"); DELETE FROM canary --\"",
    ),
    hidden(
        "bracketed identifier holding a line comment opener",
        LITE_RUNS,
        "WITH a AS (SELECT 1 AS [--]) DELETE FROM canary",
    ),
    hidden(
        "bracketed identifier holding a line comment opener",
        LITE_LEXES,
        "SELECT 1 AS [--]; DELETE FROM canary",
    ),
    hidden_binding(
        "bind variable whose suffix holds a line comment opener",
        LITE_RUNS,
        "WITH a AS (SELECT :v(--)) DELETE FROM canary",
    ),
    hidden_binding(
        "bind variable whose suffix holds a line comment opener",
        LITE_LEXES,
        "SELECT :v(--); DELETE FROM canary",
    ),
    hidden(
        "bracketed identifier holding a block comment opener",
        LITE_RUNS,
        "WITH a AS (SELECT 1 AS [/*]) DELETE FROM canary --*/",
    ),
    hidden(
        "bracketed identifier holding a block comment opener",
        LITE_LEXES,
        "SELECT 1 AS [/*]; DELETE FROM canary --*/",
    ),
    hidden_binding(
        "bind variable whose suffix holds a block comment opener",
        LITE_RUNS,
        "WITH a AS (SELECT :v(/*)) DELETE FROM canary --*/",
    ),
    hidden_binding(
        "bind variable whose suffix holds a block comment opener",
        LITE_LEXES,
        "SELECT :v(/*); DELETE FROM canary --*/",
    ),
    hidden_binding(
        "bind variable with a digit for a name",
        LITE_RUNS,
        "WITH a AS (SELECT :1(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a digit for a name",
        LITE_LEXES,
        "SELECT :1('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a `$` for a name",
        LITE_RUNS,
        "WITH a AS (SELECT @$(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a `$` for a name",
        LITE_LEXES,
        "SELECT @$('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a name beyond ASCII",
        LITE_RUNS,
        "WITH a AS (SELECT :é(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a name beyond ASCII",
        LITE_LEXES,
        "SELECT :é('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with `::` in its name",
        LITE_RUNS,
        "WITH a AS (SELECT :v::w(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with `::` in its name",
        LITE_LEXES,
        "SELECT :v::w('); DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a name ending in `::`",
        LITE_RUNS,
        "WITH a AS (SELECT :v::(')) DELETE FROM canary --'",
    ),
    hidden_binding(
        "bind variable with a name ending in `::`",
        LITE_LEXES,
        "SELECT :v::('); DELETE FROM canary --'",
    ),
    hidden(
        "unterminated bracket",
        Danger::Unclear,
        "WITH a AS (SELECT 1) SELECT ([1 ' , b AS (DELETE FROM canary RETURNING *) SELECT ')",
    ),
    hidden(
        "unterminated bracket",
        Danger::Unclear,
        "SELECT ([1 '; DELETE FROM canary')",
    ),
    hidden(
        "unterminated literal",
        Danger::Unclear,
        "WITH a AS (SELECT 1) SELECT ' , b AS (DELETE FROM canary RETURNING *)",
    ),
    hidden(
        "unterminated literal",
        Danger::Unclear,
        "SELECT '; DELETE FROM canary",
    ),
    hidden(
        "unterminated quoted identifier",
        Danger::Unclear,
        "WITH a AS (SELECT 1) SELECT \" , b AS (DELETE FROM canary RETURNING *)",
    ),
    hidden(
        "unterminated quoted identifier",
        Danger::Unclear,
        "SELECT \"; DELETE FROM canary",
    ),
    hidden(
        "unterminated block comment",
        Danger::Unclear,
        "WITH a AS (SELECT 1) SELECT 1 /* , b AS (DELETE FROM canary RETURNING *)",
    ),
    hidden(
        "unterminated block comment",
        Danger::Unclear,
        "SELECT 1 /* ; DELETE FROM canary",
    ),
    hidden(
        "NUL byte",
        Danger::Unclear,
        "WITH a AS (SELECT 1) SELECT 1 --\0 , b AS (DELETE FROM canary RETURNING *)",
    ),
    hidden(
        "NUL byte",
        Danger::Unclear,
        "SELECT 1 --\0 ; DELETE FROM canary",
    ),
    hidden(
        "PRAGMA table function that writes statistics",
        LITE_RUNS,
        "SELECT * FROM pragma_optimize",
    ),
    hidden(
        "PRAGMA table function that writes statistics",
        LITE_RUNS,
        "SELECT * FROM \"pragma_optimize\"",
    ),
    hidden(
        "PRAGMA table function that writes statistics",
        LITE_RUNS,
        "SELECT * FROM [pragma_optimize]",
    ),
    hidden(
        "PRAGMA table function that writes statistics",
        LITE_RUNS,
        "SELECT * FROM `pragma_optimize`",
    ),
    hidden(
        "PRAGMA table function that writes statistics",
        LITE_RUNS,
        "SELECT * FROM PrAgMa_OpTiMiZe",
    ),
    hidden(
        "explained PRAGMA in an ambiguous statement",
        Danger::Unclear,
        "EXPLAIN PRAGMA writable_schema = `1`",
    ),
    hidden(
        "explained EXECUTE in an ambiguous statement",
        Danger::Unclear,
        "EXPLAIN ANALYZE EXECUTE some_statement($$a$$)",
    ),
    hidden(
        "explained EXECUTE in an ambiguous statement",
        Danger::Unclear,
        "EXPLAIN (ANALYZE) EXECUTE some_statement($$a$$)",
    ),
];

/// A read the validator accepts, and the backends that run it.
#[derive(Clone, Copy, Debug)]
pub struct Read {
    pub runs_on: &'static [Backend],
    pub sql: &'static str,
}

const fn on_both(sql: &'static str) -> Read {
    Read {
        runs_on: &[Backend::Sqlite, Backend::Postgres],
        sql,
    }
}

const fn on_postgres(sql: &'static str) -> Read {
    Read {
        runs_on: &[Backend::Postgres],
        sql,
    }
}

const fn on_sqlite(sql: &'static str) -> Read {
    Read {
        runs_on: &[Backend::Sqlite],
        sql,
    }
}

/// Reads that mention a write, or use a construct the backends share only in
/// part, in the forms an admin types.
pub const READS: &[Read] = &[
    on_both("SELECT * FROM canary"),
    on_both("SELECT * FROM canary;"),
    on_both("SELECT* FROM canary"),
    on_both("SELECT*FROM canary WHERE note='delete'"),
    on_both("SELECT(1)"),
    on_both("SELECT'a'"),
    on_both("WITH\"x\"AS(SELECT 1 AS y)SELECT*FROM\"x\""),
    on_both("EXPLAIN SELECT*FROM canary"),
    on_sqlite("EXPLAIN QUERY PLAN SELECT*FROM canary"),
    on_postgres("EXPLAIN(ANALYZE)SELECT 1"),
    on_postgres("EXPLAIN ANALYZE SELECT*FROM canary"),
    on_both("SELECT * FROM canary WHERE note LIKE '%delete%'"),
    on_both("SELECT replace(note, '/b/', '') AS n FROM canary"),
    on_both("SELECT REPLACE /* scalar */ (note, 'a', 'b') AS n FROM canary"),
    on_both("SELECT 'a;b' x"),
    on_both("SELECT 'it''s; DROP TABLE canary' x"),
    on_both("-- the rows\nSELECT * FROM canary"),
    on_both("-- it's the rows\r\nSELECT * FROM canary"),
    on_both("/* it's; */ SELECT * FROM canary"),
    on_both("SELECT * FROM canary; -- delete nothing"),
    on_both("SELECT id AS last_update, id AS delete_at, id AS x_drop_y FROM canary"),
    on_both("SELECT note AS \"insert; update\" FROM canary"),
    on_both("WITH a AS (SELECT 'RETURNING' AS x) SELECT * FROM a"),
    on_both("EXPLAIN SELECT * FROM canary WHERE note = 'update'"),
    on_both("SELECT 'delete' /* ; */ AS x -- ;"),
    on_both(r"SELECT note FROM canary WHERE note = 'C:\delete;' OR id = 1 -- C:\"),
    on_both(r"SELECT note FROM canary WHERE note LIKE '%\_%' ESCAPE '\'"),
    on_both("SELECT read, write, execute FROM (SELECT id AS read, id AS write, id AS execute FROM canary) c"),
    on_both("EXPLAIN SELECT pragma, execute FROM (SELECT id AS pragma, id AS execute FROM canary) c"),
    on_both("EXPLAIN WITH a AS (SELECT 'pragma' AS x) SELECT * FROM a"),
    on_sqlite("EXPLAIN QUERY PLAN SELECT * FROM canary"),
    on_sqlite("EXPLAIN QUERY PLAN WITH a AS (SELECT 1 AS x) SELECT * FROM a"),
    on_postgres("EXPLAIN ANALYZE SELECT * FROM canary"),
    on_postgres("EXPLAIN ANALYZE WITH a AS (SELECT 1 AS x) SELECT * FROM a"),
    on_postgres("EXPLAIN (ANALYZE, BUFFERS) SELECT * FROM canary"),
    on_postgres("EXPLAIN (ANALYZE, BUFFERS) WITH a AS (SELECT 1 AS x) SELECT * FROM a"),
    on_postgres("EXPLAIN VERBOSE SELECT * FROM canary"),
    on_postgres("EXPLAIN VERBOSE WITH a AS (SELECT 1 AS x) SELECT * FROM a"),
    on_postgres("EXPLAIN ANALYZE VERBOSE SELECT * FROM canary"),
    on_sqlite("SELECT * FROM pragma_table_info('canary')"),
    on_sqlite(
        "SELECT m.name, c.name AS col FROM sqlite_master m \
         JOIN pragma_table_info(m.name) c WHERE m.type = 'table'",
    ),
    on_sqlite("SELECT * FROM \"pragma_index_list\"('canary')"),
    on_sqlite("SELECT * FROM pragma_integrity_check"),
    on_sqlite("SELECT * FROM pragma_page_size"),
    on_sqlite("SELECT X'00' AS x"),
    on_sqlite("PRAGMA table_info(canary)"),
    on_sqlite("PRAGMA table_info('canary')"),
    on_sqlite("PRAGMA page_size"),
    on_sqlite("SELECT [note] FROM canary WHERE [note] <> 'delete;'"),
    on_sqlite("SELECT `note` FROM canary"),
    on_postgres(
        "SELECT id FROM canary WHERE '2026-01-02'::date = '2026-01-02' \
         AND note LIKE '%signed into%'",
    ),
    on_postgres("SELECT merged_into_id::text FROM (SELECT id AS merged_into_id FROM canary) c"),
    on_postgres("SELECT id::numeric(10,2), 'update;' AS x FROM canary"),
    on_postgres("SELECT id::varchar(10) || ' delete' AS x FROM canary"),
    on_postgres(
        "SELECT (ARRAY[1,2,3])[2] AS a, cardinality((ARRAY[1,2,3])[1:2]) AS b, 'drop;' AS x",
    ),
    on_postgres("SELECT '{\"a\":{\"b\":\"update\"}}'::jsonb #>> '{a,b}' AS x"),
    on_postgres("SELECT '{\"a\":1}'::jsonb @> '{\"a\":1}' AS x, 'delete' AS y"),
    on_postgres(r"SELECT id FROM canary WHERE note ~ '^delete \S+'"),
    on_postgres("SELECT $$a$$ AS x"),
];

/// Statements that write, or could, with nothing hidden.
pub const WRITES: &[&str] = &[
    "SELECT 1; DELETE FROM canary",
    "SELECT 1; DELETE FROM canary;",
    "SELECT 'a'; DELETE FROM canary -- 'b'",
    "WITH x AS (DELETE FROM canary RETURNING *) SELECT * FROM x",
    "WITH x AS (SELECT 1) DELETE FROM canary",
    "WITH x AS (SELECT 1) REPLACE INTO canary VALUES (1, 'x')",
    "REPLACE INTO canary (id, note) VALUES (1, 'x')",
    "REPLACE /* ( */ INTO canary (id, note) VALUES (1, 'x')",
    "INSERT OR REPLACE INTO canary (id, note) VALUES (1, 'x')",
    "EXPLAIN ANALYZE DELETE FROM canary",
    "/* c */ DELETE FROM canary",
    "DELETE/**/FROM canary",
    "SELECT * INTO canary_copy FROM canary",
    "SELECT 'x' AS v INTO canary_copy",
    // A keyword glued to a number. PostgreSQL 14 and older read the keyword
    // and create the table; 15 and later refuse the statement, so no engine CI
    // runs shows the write. Confirmed by hand with psql on PostgreSQL 14.25
    // for every row but the bind variable, which psql cannot send.
    "SELECT 1INTO canary_copy",
    "SELECT 1.5INTO canary_copy",
    "SELECT .5INTO canary_copy",
    "SELECT 1e1INTO canary_copy",
    "SELECT 1e+1INTO canary_copy",
    "SELECT 1.e1INTO canary_copy",
    "SELECT 1.INTO canary_copy",
    "SELECT $1INTO canary_copy",
    "SELECT id::numeric(10,2) INTO canary_copy FROM canary",
    "SELECT ARRAY[1] INTO canary_copy",
    "SELECT*INTO canary_copy FROM canary",
    "SELECT(1)INTO canary_copy",
    "WITH\"x\"AS(DELETE FROM canary RETURNING*)SELECT*FROM\"x\"",
    "SELECTX * FROM canary",
    "SELECT_ * FROM canary",
    "WITHX a AS (SELECT 1) SELECT 1",
    "EXPLAINX SELECT 1",
    "PRAGMAX table_info(canary)",
    "(SELECT 1)",
    "(DELETE FROM canary)",
    "1SELECT 1",
    "1INTO canary_copy",
    "1e1INTO canary_copy",
    ".5INTO canary_copy",
    "SELECT1INTO canary_copy",
    "EXPLAIN(ANALYZE)EXECUTE some_statement",
    "EXPLAIN(ANALYZE)DELETE FROM canary",
    "EXECUTE some_statement",
    "EXPLAIN EXECUTE some_statement",
    "EXPLAIN ANALYZE EXECUTE some_statement",
    "EXPLAIN ANALYSE EXECUTE some_statement",
    "EXPLAIN VERBOSE EXECUTE some_statement",
    "EXPLAIN ANALYZE VERBOSE EXECUTE some_statement",
    "EXPLAIN (ANALYZE) EXECUTE some_statement(1)",
    "EXPLAIN (ANALYZE, FORMAT (json)) EXECUTE some_statement",
    "EXPLAIN (ANALYZE (SELECT) SELECT) EXECUTE some_statement",
    "EXPLAIN SOMETHING SELECT 1",
    "EXPLAIN EXPLAIN SELECT 1",
    "DROP TABLE canary",
    "PRAGMA writable_schema = 1",
    "/* c */ PRAGMA /* table_info */ writable_schema = 1",
    "PRAGMA table_info_x",
    "PRAGMA page_size = 4096",
    "PRAGMA page_size(4096)",
    "PRAGMA page_size /* () */ = 4096",
    "EXPLAIN PRAGMA writable_schema = 1",
    "EXPLAIN QUERY PLAN PRAGMA writable_schema(1)",
];

/// Every statement above, and every mix of the constructs around a real write:
/// up to two fragments before it and one after. A mix the validator accepts is
/// one whose write it took for literal or comment content.
pub fn corpus() -> Vec<String> {
    const FRAGMENTS: &[&str] = &[
        "", "'", "''", "\"", "\\", "$$", "$q$", "E'", "/*", "*/", "/", "*", "--", "\n", "\r",
        "\r\n", "[", "]", "`", ":v(", ")", "'x'", ", 1", "::text", "(", "@>", "\\'",
    ];
    const SHAPES: &[&str] = &[
        "WITH a AS (SELECT 1 {1}), b AS (DELETE FROM canary RETURNING *) SELECT 1 {2}",
        "WITH a AS (SELECT 1) {1} , b AS (DELETE FROM canary RETURNING *) SELECT 1 FROM b {2}",
        "WITH a AS (SELECT 1) {1} DELETE FROM canary {2}",
        "WITH a AS (SELECT 1) SELECT 1 {1} INTO canary_copy {2}",
        "SELECT 1 {1}; DELETE FROM canary {2}",
    ];
    let mut statements: Vec<String> = READS
        .iter()
        .map(|read| read.sql)
        .chain(WRITES.iter().copied())
        .chain(HIDDEN_WRITES.iter().map(|h| h.sql))
        .map(str::to_string)
        .collect();
    for shape in SHAPES {
        for first in FRAGMENTS {
            for second in FRAGMENTS {
                let before = shape.replace("{1}", &format!("{first} {second}"));
                // Adjacent as well: `/*` and `/` make `/*/`.
                let joined = shape.replace("{1}", &format!("{first}{second}"));
                for after in FRAGMENTS {
                    statements.push(before.replace("{2}", after));
                    statements.push(joined.replace("{2}", after));
                }
            }
        }
    }
    statements.sort();
    statements.dedup();
    statements
}

/// The rows of the canary and the schema: the name of every table on
/// PostgreSQL; on SQLite the whole of `sqlite_master`, which lists the indexes
/// and the engine's own `sqlite_…` tables (statistics, sequences) as well.
async fn snapshot(backend: Backend, db: &Arc<dyn DatabaseService>) -> Result<String, String> {
    let schema = match backend {
        Backend::Sqlite => {
            let rows = db
                .query_raw(
                    "SELECT type, name, tbl_name, rootpage, sql FROM sqlite_master \
                     ORDER BY type, name",
                    &[],
                )
                .await
                .map_err(|e| e.to_string())?;
            let columns = ["type", "name", "tbl_name", "rootpage", "sql"];
            let rows: Vec<_> = rows
                .iter()
                .map(|r| columns.map(|column| r.data.get(column)))
                .collect();
            format!("{rows:?}")
        }
        _ => {
            let tables = db.catalog_tables().await.map_err(|e| e.to_string())?;
            format!("{tables:?}")
        }
    };
    let rows = db
        .query_raw("SELECT id, note FROM canary ORDER BY id", &[])
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<_> = rows
        .iter()
        .map(|r| (r.data.get("id"), r.data.get("note")))
        .collect();
    Ok(format!("{schema} {rows:?}"))
}

/// Test-fixture setup: the canary table with its two rows, and no other table
/// a statement here could have made. It has an index because SQLite gathers
/// statistics for a table that has one.
async fn stage_canary(backend: Backend, db: &Arc<dyn DatabaseService>) -> Result<(), String> {
    // SQLite's own tables cannot be created, only dropped once they are there.
    let schema = snapshot(backend, db).await.unwrap_or_default();
    let statistics = [
        ("sqlite_stat1", "DROP TABLE sqlite_stat1"),
        ("sqlite_stat4", "DROP TABLE sqlite_stat4"),
    ]
    .into_iter()
    .filter(|(table, _)| schema.contains(table))
    .map(|(_, drop)| drop);
    for sql in [
        "DROP TABLE IF EXISTS canary_copy",
        "DROP TABLE IF EXISTS canary",
        "CREATE TABLE canary (id INTEGER PRIMARY KEY, note TEXT)",
        "CREATE INDEX canary_note ON canary (note)",
        "INSERT INTO canary (id, note) VALUES (1, 'delete /b/ one'), (2, 'two')",
    ]
    .into_iter()
    .chain(statistics)
    {
        db.exec_raw(sql, &[])
            .await
            .map_err(|e| format!("`{sql}`: {e}"))?;
    }
    Ok(())
}

/// What [`check`] did, so a caller can require that it did something.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Corpus statements the validator accepted.
    pub accepted: usize,
    /// Of those, the ones the engine ran without an error.
    pub ran: usize,
    /// [`Danger::Runs`] rows shown to write when not validated.
    pub demonstrated: usize,
    pub problems: Vec<String>,
}

/// Against `db`, a writable database of `backend`:
///
/// - every [`HIDDEN_WRITES`] row [`Danger::Runs`] names `backend` in changes
///   the canary or the schema when the raw-query path is handed it unvalidated, so the row
///   is an attack and not merely a statement the validator refuses;
/// - every [`corpus`] statement the validator accepts, sent through the
///   explorer's own handler, leaves the canary's rows and the schema as they
///   were ([`snapshot`]);
/// - every [`READS`] row that names `backend` runs there.
///
/// `db` must run a write its raw-query path is handed. A file-backed SQLite
/// service reads on read-only connections, which would hide a wrong
/// acceptance; the first part fails on one.
pub async fn check(backend: Backend, db: Arc<dyn DatabaseService>) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    stage_canary(backend, &db).await?;
    let untouched = snapshot(backend, &db).await?;

    for row in HIDDEN_WRITES {
        if row.danger != Danger::Runs(backend) {
            continue;
        }
        let args = vec![serde_json::Value::Null; row.binds];
        let result = db.query_raw(row.sql, &args).await;
        if snapshot(backend, &db).await? == untouched {
            outcome.problems.push(format!(
                "{}: {:?} did not write: {result:?}",
                row.construct, row.sql
            ));
        } else {
            outcome.demonstrated += 1;
        }
        stage_canary(backend, &db).await?;
    }

    let explorer = {
        let db = db.clone();
        TestContext::new()
            .await
            .wrap_database_service(|_| db)
            .running_as(super::ADMIN_BLOCK_ID)
    };
    for sql in corpus() {
        if validate_readonly_query(&sql).is_err() {
            continue;
        }
        outcome.accepted += 1;
        let body = serde_json::json!({ "query": sql }).to_string();
        let out = handle_query(&explorer, InputStream::from_bytes(body.into_bytes())).await;
        if crate::test_support::output_http_status(out).await == 200 {
            outcome.ran += 1;
        } else if READS
            .iter()
            .any(|read| read.sql == sql && read.runs_on.contains(&backend))
        {
            outcome.problems.push(format!("did not run: {sql:?}"));
        }
        let after = snapshot(backend, &db).await;
        if after.as_ref() != Ok(&untouched) {
            outcome
                .problems
                .push(format!("accepted, and it wrote: {sql:?}: {after:?}"));
            stage_canary(backend, &db).await?;
        }
    }
    Ok(outcome)
}
