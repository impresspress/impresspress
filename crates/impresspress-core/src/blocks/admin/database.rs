use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::{
    contracts,
    sql_code_view::{code_view, is_identifier_byte},
};
use crate::{
    blocks::crud,
    http::{err_bad_request, err_forbidden, err_not_found, ok_json},
};

/// Lightweight per-table summary: name + row count. Shared by the JSON
/// `GET /b/admin/api/database/tables` handler and the SSR database page's
/// left-pane list so both run the same introspection routine.
pub(in crate::blocks::admin) struct TableSummary {
    pub name: String,
    pub row_count: i64,
}

/// A single column's introspected metadata. Shared by the JSON
/// `GET /b/admin/api/database/tables/{name}/columns` handler and the SSR
/// schema panel.
pub(in crate::blocks::admin) struct ColumnInfo {
    pub name: String,
    /// The declared type, as the catalog spells it (empty when none).
    pub ty: String,
    pub notnull: bool,
    /// Whether the column is part of the primary key — any position of a
    /// composite key included.
    pub pk: bool,
    /// The column's default expression, if any, as the backend spells it.
    pub default_value: Option<String>,
}

/// Why [`introspect_columns`] has no schema to show.
pub(in crate::blocks::admin) enum IntrospectError {
    /// The name is not one the catalog can hold (empty, or with a NUL). It is
    /// user input (URL path / `?table=`), so this is the caller's mistake.
    InvalidName,
    /// The catalog holds no table by that name.
    NoSuchTable,
    /// A read failed. Never shown as an empty schema or a zero count.
    Read(WaferError),
}

/// List every table with its row count, sorted by name.
///
/// Single source of truth for the table-browser introspection shared by the
/// JSON API and the SSR page: the typed catalog reads (`db::catalog_tables`,
/// `db::catalog_row_count`), which the host builds and runs through the
/// backend's ordinary read path, so D1 meters their rows. The per-table
/// count is issued sequentially — concurrent counts on a single backend
/// connection (the SQLite case) can deadlock, and the row is
/// read-once-per-page, so the dedupe (not the fan-out) is the win here.
///
/// Each name is the catalog's, which need not be a name the database layer
/// would create (a table made by a console or another tool can be `Foo` or
/// `a-b`); the catalog reads quote it rather than holding it to the
/// plain-identifier rule.
///
/// A failed listing or count is an error: an empty list or a `0` count would
/// read as an empty database.
pub(in crate::blocks::admin) async fn introspect_table_summaries(
    ctx: &dyn Context,
) -> Result<Vec<TableSummary>, WaferError> {
    let names = db::catalog_tables(ctx).await?;
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let row_count = db::catalog_row_count(ctx, &name).await?;
        out.push(TableSummary { name, row_count });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Introspect one table's columns plus its row count. `table` is untrusted
/// (URL path / selected name), and named as the catalog lists it, so a
/// table the listing shows (`Foo`, `a-b`) is browsable.
pub(in crate::blocks::admin) async fn introspect_columns(
    ctx: &dyn Context,
    table: &str,
) -> Result<(Vec<ColumnInfo>, i64), IntrospectError> {
    let read_error = |e: WaferError| match e.code {
        ErrorCode::NotFound => IntrospectError::NoSuchTable,
        ErrorCode::InvalidArgument => IntrospectError::InvalidName,
        _ => IntrospectError::Read(e),
    };
    let columns = db::catalog_columns(ctx, table).await.map_err(read_error)?;
    let cols = columns
        .into_iter()
        .map(|c| ColumnInfo {
            name: c.name,
            ty: c.decl_type,
            notnull: c.not_null,
            pk: c.primary_key_position.is_some(),
            default_value: c.default_value,
        })
        .collect();
    let row_count = db::catalog_row_count(ctx, table)
        .await
        .map_err(read_error)?;
    Ok((cols, row_count))
}

/// `GET /b/admin/api/database/info`.
pub(super) async fn handle_info(ctx: &dyn Context) -> OutputStream {
    let backend = match crate::db_backend(ctx) {
        Ok(backend) => backend,
        Err(e) => return crud::db_error_internal(e, "Could not read the database backend"),
    };
    let table_names = match db::catalog_tables(ctx).await {
        Ok(t) => t,
        Err(e) => return crud::db_error_internal(e, "Database error"),
    };

    ok_json(&serde_json::json!({
        "type": crate::migration_helper::backend_name(backend),
        "tables": table_names,
        "table_count": table_names.len()
    }))
}

/// `GET /b/admin/api/database/tables`.
pub(super) async fn handle_tables(ctx: &dyn Context) -> OutputStream {
    let summaries = match introspect_table_summaries(ctx).await {
        Ok(summaries) => summaries,
        Err(e) => return crud::db_error_internal(e, "Could not list the tables"),
    };
    let table_info: Vec<serde_json::Value> = summaries
        .into_iter()
        .map(|t| {
            serde_json::json!({
                "name": t.name,
                "row_count": t.row_count,
            })
        })
        .collect();
    ok_json(&serde_json::json!(table_info))
}

/// `GET /b/admin/api/database/tables/{name}/columns`. `{name}` is read only
/// as the route table bound it.
pub(super) async fn handle_columns(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let table_name = match crud::path_var(msg, "name", "Missing table name") {
        Ok(value) => value,
        Err(response) => return response,
    };

    let columns = match introspect_columns(ctx, table_name).await {
        Ok((columns, _row_count)) => columns,
        // The table name is user input from the URL path; an invalid
        // identifier is a bad request, not a server error.
        Err(IntrospectError::InvalidName) => return err_bad_request("Invalid table name"),
        Err(IntrospectError::NoSuchTable) => return err_not_found("Table not found"),
        Err(IntrospectError::Read(e)) => {
            return crud::db_error_internal(e, "Could not read the table's columns")
        }
    };
    let col_info: Vec<serde_json::Value> = columns
        .iter()
        .map(|c| {
            serde_json::json!({
                "name": c.name,
                "type": c.ty,
                "notnull": c.notnull,
                "pk": c.pk,
                "default_value": c.default_value,
            })
        })
        .collect();

    ok_json(&serde_json::json!({"table": table_name, "columns": col_info}))
}

/// Why a SQL query was rejected, with the right HTTP status mapping
/// for `handle_query` (JSON API) and the SSR fragment handler in
/// `pages::database` to use without reading message text.
#[derive(Debug)]
pub(in crate::blocks::admin) enum QueryValidationError {
    /// Multi-statement queries or write/control keywords — caller should
    /// return HTTP 403.
    Forbidden(String),
    /// Wrong shape (unknown first word, unsafe PRAGMA name) — caller
    /// should return HTTP 400.
    BadRequest(String),
}

impl QueryValidationError {
    pub(in crate::blocks::admin) fn message(&self) -> &str {
        match self {
            Self::Forbidden(m) | Self::BadRequest(m) => m,
        }
    }
}

/// The longest query the explorer takes, in bytes.
///
/// It protects the request's worker thread and the database: every pass over
/// the text costs time in proportion to its length, before and after the
/// database parses it, and a request body may be megabytes long. The figure is
/// D1's own limit on one statement, so a longer query could not run on every
/// backend. Values belong in the JSON route's `args`, which it does not count.
///
/// The editor's textarea has no `maxlength`: a browser cuts a longer paste
/// without a word, and what is left may be a query that means something else.
const MAX_QUERY_BYTES: usize = 100_000;

/// Refuse `query` unless its text is that of a read-only SQL statement of at
/// most [`MAX_QUERY_BYTES`].
///
/// Accepts: SELECT / PRAGMA (whitelisted) / EXPLAIN of a SELECT or WITH / WITH.
/// Rejects: a second statement (a `;` with anything but a comment after it),
/// any write keyword (whole-word match), any PRAGMA off the whitelist, as a
/// statement or as a table function, and any statement naming a
/// [`crate::secret_tables::SECRET_TABLES`] table.
///
/// # What this establishes, and what it does not
///
/// An accepted statement is one statement, holds none of the keywords below as
/// code on any backend, and has no secret table's name in its text. That is a
/// check of the text. It does not see what a function the statement calls does
/// at run time, nor how long the statement runs; only the engine can bound
/// those.
///
/// # What the checks read
///
/// The code of the statement, without its comments and the content of its
/// literals ([`code_view`]), so `LIKE '%delete%'` is a read. When the backends
/// this app runs on do not all agree on what is literal or comment content
/// there is no such view, and every check reads the raw text instead: a
/// keyword or a `;` anywhere in it refuses the statement, and the refusal says
/// so. In the raw text `_` also bounds a word, so `last_update` is refused
/// there too.
///
/// The refusals of a secret table, a unicode escape and a PRAGMA table function
/// read the raw text always. Their names inside a literal or a comment are
/// refused as well.
///
/// The secret-table refusal is here, in the validator, rather than over the
/// result set: `db::query_raw` returns records keyed by the column name the
/// query chose, so a mask keyed on `(table, column)` is defeated by
/// `SELECT value AS v`. Refusing before execution does not depend on what the
/// query calls its columns — see the `secret_tables` module docs and
/// `tests/admin/sql_explorer_secrets.rs`.
///
/// Used by both the JSON API (`POST /b/admin/api/database/query`) and the
/// admin SSR page handler (`POST /b/admin/database/query`). Single
/// source of truth — do not duplicate this logic.
pub(in crate::blocks::admin) fn validate_readonly_query(
    query: &str,
) -> Result<(), QueryValidationError> {
    if query.len() > MAX_QUERY_BYTES {
        return Err(QueryValidationError::BadRequest(format!(
            "This query is too long for the SQL editor (limit {} KB)",
            MAX_QUERY_BYTES / 1000
        )));
    }
    validate_text(query)
}

/// [`validate_readonly_query`] without the length limit.
///
/// Linear in the length of `query`: each pass is, and there is a fixed number
/// of them.
fn validate_text(query: &str) -> Result<(), QueryValidationError> {
    let view = code_view(query);
    let is_code = view.is_some();
    let text = view.as_deref().unwrap_or(query).trim();

    // Strip one trailing `;` (and any whitespace before it) before the
    // multi-statement check. Editors frequently auto-append a terminator,
    // and the no-semicolon rule exists to block *piggy-backed* writes
    // like `SELECT 1; DROP TABLE x` — a lone terminator carries none of
    // that risk and produces a footgun otherwise. After stripping, a
    // remaining `;` means there's more than one statement and we reject.
    let text = text.strip_suffix(';').map(str::trim_end).unwrap_or(text);

    // Reject multi-statement queries (prevent piggy-backed writes).
    if text.contains(';') {
        return Err(QueryValidationError::Forbidden(if is_code {
            "Multi-statement queries are not allowed".to_string()
        } else {
            refused_in_raw_text("a semicolon")
        }));
    }

    // A query that names a table holding authentication material is refused
    // whatever verb it uses and whatever it would have done with the rows.
    // Placed ahead of the keyword scan, the PRAGMA whitelist and the
    // first-word check, and given the raw text, so the refusal never depends
    // on any of them (or the code view) reading the statement the way the
    // backend will: an `EXPLAIN`, a `PRAGMA`, or a shape none of them
    // recognise is refused here just the same.
    if crate::secret_tables::rejects_unicode_escape(query) {
        return Err(QueryValidationError::Forbidden(
            "Unicode-escaped identifiers and string constants (U&\"…\" / U&'…') are not \
             allowed: they can spell a table name this validator would not see"
                .to_string(),
        ));
    }
    if let Some(entry) = crate::secret_tables::secret_table_named_in(query) {
        return Err(QueryValidationError::Forbidden(entry.refusal()));
    }
    if names_unlisted_pragma_function(query) {
        let allowed: Vec<_> = PRAGMAS_WITH_ARGUMENT
            .iter()
            .chain(PLAIN_PRAGMAS)
            .map(|name| format!("pragma_{}", name.to_ascii_lowercase()))
            .collect();
        return Err(QueryValidationError::BadRequest(format!(
            "The only names starting with pragma_ a query may use are {}",
            allowed.join(", ")
        )));
    }

    if text.is_empty() {
        return Err(QueryValidationError::BadRequest(
            "Enter a query to run".to_string(),
        ));
    }

    let text = text.to_uppercase();

    const FORBIDDEN_KEYWORDS: &[&str] = &[
        "INSERT",
        "UPDATE",
        "DELETE",
        "DROP",
        "ALTER",
        "CREATE",
        "REPLACE",
        // PostgreSQL's `SELECT … INTO` creates a table. A reserved word in
        // both dialects, so no column is called it unquoted.
        "INTO",
        "ATTACH",
        "DETACH",
        "REINDEX",
        "VACUUM",
        "SAVEPOINT",
        "RELEASE",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "RETURNING",
        // SEC-052: reject WITH RECURSIVE — unbounded recursive CTEs are a
        // cheap DoS vector against the admin SQL explorer. A plain
        // (non-recursive) WITH is still allowed via the first-word check.
        "RECURSIVE",
    ];
    for word in words(&text, is_code) {
        // `replace(…)` is the scalar function; the statement is `REPLACE
        // INTO`. Told apart in code only: in raw text the `(` after the word
        // may itself be inside a comment or a literal.
        let is_function_call = |keyword: &str| {
            keyword == "REPLACE" && is_code && text[word.end..].trim_ascii_start().starts_with('(')
        };
        let refused = FORBIDDEN_KEYWORDS
            .iter()
            .find(|keyword| word.is(keyword) && !is_function_call(keyword));
        if let Some(keyword) = refused {
            return Err(QueryValidationError::Forbidden(if is_code {
                format!("{keyword} is not allowed in read-only queries")
            } else {
                refused_in_raw_text(&format!("the word {keyword}"))
            }));
        }
    }

    // `SELECT*` and `WITH"x"` start with the keyword on every backend. That is
    // known of the code; in raw text the word has to stand alone.
    let first_word = if is_code {
        leading_word(&text).0
    } else {
        text.split_whitespace().next().unwrap_or("")
    };
    match first_word {
        "SELECT" | "WITH" => Ok(()),
        "PRAGMA" if is_safe_pragma(&text["PRAGMA".len()..]) => Ok(()),
        "PRAGMA" => Err(QueryValidationError::BadRequest(
            "Only read-only PRAGMA queries are allowed (table_info, index_list, etc.)".to_string(),
        )),
        // EXPLAIN is no protection: some PRAGMAs apply while SQLite compiles
        // the statement, and PostgreSQL's ANALYZE runs it.
        "EXPLAIN" if is_code => match leading_word(explained(&text["EXPLAIN".len()..])).0 {
            "SELECT" | "WITH" => Ok(()),
            _ => Err(QueryValidationError::BadRequest(
                "EXPLAIN is only available for SELECT and WITH queries".to_string(),
            )),
        },
        // Which statement is explained cannot be told, so what may not be is
        // refused anywhere. The keywords above cover the rest.
        "EXPLAIN" => match ["PRAGMA", "EXECUTE"]
            .iter()
            .find(|keyword| words(&text, is_code).any(|word| word.is(keyword)))
        {
            Some(keyword) => Err(QueryValidationError::Forbidden(refused_in_raw_text(
                &format!("the word {keyword}"),
            ))),
            None => Ok(()),
        },
        _ => Err(QueryValidationError::BadRequest(
            "Only SELECT, PRAGMA, EXPLAIN, and WITH queries are allowed".to_string(),
        )),
    }
}

/// The statement an `EXPLAIN` explains, given the code after that word in
/// upper case: what is left after the option words of either backend, SQLite's
/// `QUERY PLAN` and PostgreSQL's `ANALYZE`, `VERBOSE`, both in that order, or
/// one parenthesised list. Nothing is left when that list holds a parenthesis,
/// so its end is never in doubt.
///
/// Reads `code` once at most.
fn explained(code: &str) -> &str {
    let code = code.trim_ascii_start();
    if let Some(options) = code.strip_prefix('(') {
        return match options.split_once(')') {
            Some((options, statement)) if !options.contains('(') => statement,
            _ => "",
        };
    }
    let (option, after) = leading_word(code);
    let (next, after_next) = leading_word(after);
    match (option, next) {
        ("QUERY", "PLAN") | ("ANALYZE" | "ANALYSE", "VERBOSE") => after_next,
        ("ANALYZE" | "ANALYSE" | "VERBOSE", _) => after,
        _ => code,
    }
}

/// The identifier or keyword `code` starts with after whitespace, empty when it
/// starts with something else, and what follows it. Reads up to its end.
fn leading_word(code: &str) -> (&str, &str) {
    let code = code.trim_ascii_start();
    let end = code
        .bytes()
        .position(|b| !is_identifier_byte(b))
        .unwrap_or(code.len());
    code.split_at(end)
}

/// Why `what` is refused in a statement with no code view, where it may be
/// text and not code.
fn refused_in_raw_text(what: &str) -> String {
    format!(
        "This statement uses syntax the editor cannot read safely, so {what} is refused even \
         inside text or a name"
    )
}

/// A maximal run of word characters.
struct Word<'a> {
    text: &'a str,
    /// Where it ends in the text it was read from.
    end: usize,
    /// Whether the characters before it, or its own first ones, are a number.
    after_number: bool,
}

impl Word<'_> {
    /// Whether one of the backends reads this as `keyword`.
    ///
    /// A number bounds the word after it. PostgreSQL before 15 ends a numeric
    /// literal or a `$1` where its digits do and reads a keyword glued to it as
    /// the keyword; later versions, and SQLite, refuse the statement. No
    /// numeric literal ends with a keyword: `0x`, `0o`, `0b`, an exponent and
    /// `_` between digits leave no room for one.
    fn is(&self, keyword: &str) -> bool {
        self.text == keyword || (self.after_number && self.text.ends_with(keyword))
    }
}

/// The words of `text`: its runs of ASCII letters and digits, and of `_` in the
/// code of a statement (`is_code`), where `last_update` is one identifier on
/// every backend. In raw text the scan keeps `_` as a boundary, refusing more.
///
/// A word is after a number when the run of letters, digits and `_` it is in
/// starts with a digit, with or without `.` taken into the run: `1.e1` is a
/// number and `t.e1` is not.
///
/// Reads `text` once, whatever is in it.
fn words(text: &str, is_code: bool) -> impl Iterator<Item = Word<'_>> {
    let bytes = text.as_bytes();
    // Where the current word starts, and the runs without and with a `.`.
    let (mut word, mut name, mut number) = (0, 0, 0);
    (0..=bytes.len()).filter_map(move |at| {
        let byte = bytes.get(at).copied().unwrap_or(b' ');
        if byte.is_ascii_alphanumeric() || (is_code && byte == b'_') {
            return None;
        }
        let found = (word < at).then(|| Word {
            text: &text[word..at],
            end: at,
            after_number: bytes[name].is_ascii_digit() || bytes[number].is_ascii_digit(),
        });
        word = at + 1;
        if byte != b'_' {
            name = at + 1;
            if byte != b'.' {
                number = at + 1;
            }
        }
        found
    })
}

/// The PRAGMAs that only read and take no argument. `PRAGMA name(value)` is
/// SQLite's other spelling of `PRAGMA name = value`, so `page_size(4096)` is an
/// assignment.
const PLAIN_PRAGMAS: &[&str] = &[
    "DATABASE_LIST",
    "COMPILE_OPTIONS",
    "PAGE_COUNT",
    "PAGE_SIZE",
    "FREELIST_COUNT",
];

/// The PRAGMAs that only read, and whose argument selects what to read.
const PRAGMAS_WITH_ARGUMENT: &[&str] = &[
    "TABLE_INFO",
    "TABLE_LIST",
    "TABLE_XINFO",
    "INDEX_LIST",
    "INDEX_INFO",
    "FOREIGN_KEY_LIST",
    "INTEGRITY_CHECK",
    "QUICK_CHECK",
];

/// Whether what follows the word `PRAGMA`, in upper case, is one of the
/// PRAGMAs that only read: the exact name, with an argument only for
/// [`PRAGMAS_WITH_ARGUMENT`]. Reads its input once.
fn is_safe_pragma(after_keyword: &str) -> bool {
    let (name, rest) = leading_word(after_keyword);
    let rest = rest.trim_start();
    if rest.is_empty() {
        return PLAIN_PRAGMAS.contains(&name) || PRAGMAS_WITH_ARGUMENT.contains(&name);
    }
    PRAGMAS_WITH_ARGUMENT.contains(&name) && rest.starts_with('(') && !rest.contains('=')
}

/// Whether `pragma_` occurs in `query`, in any case, with anything but the name
/// of a PRAGMA that only reads after it.
///
/// SQLite has a table function `pragma_<name>` for a PRAGMA that returns rows,
/// and selecting from it runs the PRAGMA. An identifier can be quoted in four
/// ways and holds its name as it is in each, so the name is looked for in the
/// raw text, as a secret table's is. An assignment has no such form: only the
/// arguments that select what to read can be passed.
///
/// Reads `query` once: a name that is on the list is short, and the first that
/// is not ends the search.
fn names_unlisted_pragma_function(query: &str) -> bool {
    const PREFIX: &str = "PRAGMA_";
    let query = query.to_ascii_uppercase();
    query.match_indices(PREFIX).any(|(at, _)| {
        let name = query[at + PREFIX.len()..]
            .split(|c: char| c.is_ascii() && !is_identifier_byte(c as u8))
            .next()
            .unwrap_or("");
        !PLAIN_PRAGMAS.contains(&name) && !PRAGMAS_WITH_ARGUMENT.contains(&name)
    })
}

/// `POST /b/admin/api/database/query`.
pub(super) async fn handle_query(ctx: &dyn Context, input: InputStream) -> OutputStream {
    let raw = match input.collect_to_bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return OutputStream::error(e),
    };
    let body: contracts::AdminSqlQueryRequest = match serde_json::from_slice(&raw) {
        Ok(b) => b,
        Err(e) => return err_bad_request(&format!("Invalid body: {e}")),
    };

    if let Err(e) = validate_readonly_query(&body.query) {
        return match e {
            QueryValidationError::Forbidden(m) => err_forbidden(&m),
            QueryValidationError::BadRequest(m) => err_bad_request(&m),
        };
    }

    // Serialized from the typed response, never through `serde_json::json!`:
    // a `serde_json::Value` object sorts its keys, which would put each row's
    // columns back in name order.
    match db::query_raw(ctx, &body.query, &body.args).await {
        Ok(records) => ok_json(&contracts::AdminSqlQueryResponse::from_records(records)),
        Err(e) => err_bad_request(&format!("Query error: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        code_view, contracts, validate_readonly_query, validate_text, QueryValidationError,
        MAX_QUERY_BYTES,
    };
    use crate::{
        blocks::admin::{sql_explorer_proof, test_support::routed},
        test_support::{admin_msg, output_http_status, output_json, TestContext},
    };

    async fn api(ctx: &TestContext, path: &str) -> wafer_run::OutputStream {
        wafer_run::Block::handle(
            &crate::blocks::admin::AdminBlock::new(),
            ctx,
            routed(admin_msg("retrieve", path)),
            wafer_run::InputStream::empty(),
        )
        .await
    }

    /// A failed listing is a 500, not `[]` — an empty database.
    #[tokio::test]
    async fn a_failed_table_listing_is_a_500_not_an_empty_list() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID)
            .break_reads();
        let out = api(&ctx, "/b/admin/api/database/tables").await;
        assert_eq!(output_http_status(out).await, 500);
    }

    /// `break_reads` fails every catalog read itself, never delegating one
    /// past the break: the routes above would still answer 500 through an
    /// earlier read (the backend lookup, a row count), which would hide a
    /// catalog read that slipped through.
    #[tokio::test]
    async fn break_reads_fails_every_catalog_read() {
        let ctx = TestContext::with_admin().await.break_reads();
        let db = ctx.database_service();
        let roles = crate::blocks::admin::ROLES_TABLE;
        assert!(db.catalog_tables().await.is_err());
        assert!(db.catalog_columns(roles).await.is_err());
        assert!(db.catalog_row_count(roles).await.is_err());
    }

    /// A failed column read is a 500, not a table with no columns.
    #[tokio::test]
    async fn a_failed_column_read_is_a_500_not_no_columns() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID)
            .break_reads();
        let path = format!(
            "/b/admin/api/database/tables/{}/columns",
            crate::blocks::admin::ROLES_TABLE
        );
        let out = api(&ctx, &path).await;
        assert_eq!(output_http_status(out).await, 500);
    }

    /// A name the backend has no table for is a 404, not an empty column list.
    #[tokio::test]
    async fn an_unknown_table_is_a_404() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let out = api(&ctx, "/b/admin/api/database/tables/no_such_table/columns").await;
        assert_eq!(output_http_status(out).await, 404);
    }

    /// An engine's own tables are not the schema's: D1 keeps `_cf_KV` and
    /// `_cf_METADATA` in `sqlite_master` and refuses to read either
    /// (`SQLITE_AUTH`), so the listings leave them out. (What made the page
    /// 500 on Cloudflare was the count of `_cf_KV` being refused as a
    /// non-plain identifier before any query ran — see
    /// `a_table_named_outside_the_plain_rule_is_listed_and_counted`.) SQLite
    /// lets the fixture create the table; the listings must still leave it
    /// out.
    #[tokio::test]
    async fn an_engines_reserved_tables_are_not_listed() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        ctx.database_service()
            .exec_raw(
                "CREATE TABLE \"_cf_KV\" (key TEXT PRIMARY KEY, value BLOB)",
                &[],
            )
            .await
            .expect("create D1's internal table");
        let roles = crate::blocks::admin::ROLES_TABLE;

        let tables = output_json(api(&ctx, "/b/admin/api/database/tables").await).await;
        let listed: Vec<&str> = tables
            .as_array()
            .expect("an array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(listed.contains(&roles), "{listed:?}");
        assert!(!listed.contains(&"_cf_KV"), "{listed:?}");

        let info = output_json(api(&ctx, "/b/admin/api/database/info").await).await;
        let listed: Vec<&str> = info["tables"]
            .as_array()
            .expect("an array")
            .iter()
            .filter_map(|t| t.as_str())
            .collect();
        assert!(listed.contains(&roles), "{listed:?}");
        assert!(!listed.contains(&"_cf_KV"), "{listed:?}");
        assert_eq!(info["table_count"], listed.len(), "{info}");
    }

    /// The catalog holds tables the database layer never created, under
    /// names that are not plain identifiers (`Foo`, made by a console, a
    /// migration or `wrangler d1 execute`). The listing must show such a
    /// table with its real count; counting it under the plain-identifier
    /// rule refused the name and turned the whole listing into a 500.
    #[tokio::test]
    async fn a_table_named_outside_the_plain_rule_is_listed_and_counted() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let db = ctx.database_service();
        db.exec_raw("CREATE TABLE \"Foo\" (id INTEGER PRIMARY KEY)", &[])
            .await
            .expect("create a mixed-case table");
        db.exec_raw("INSERT INTO \"Foo\" (id) VALUES (1), (2)", &[])
            .await
            .expect("seed two rows");

        let out = api(&ctx, "/b/admin/api/database/tables").await;
        let tables = output_json(out).await;
        let row = tables
            .as_array()
            .expect("an array")
            .iter()
            .find(|t| t["name"] == "Foo")
            .unwrap_or_else(|| panic!("Foo is listed: {tables}"));
        assert_eq!(row["row_count"], 2, "{row}");
    }

    /// Control: healthy reads answer the tables with counts and the columns.
    #[tokio::test]
    async fn healthy_reads_answer_tables_and_columns() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let table = crate::blocks::admin::ROLES_TABLE;

        let tables = output_json(api(&ctx, "/b/admin/api/database/tables").await).await;
        let row = tables
            .as_array()
            .expect("an array")
            .iter()
            .find(|t| t["name"] == table)
            .expect("the roles table is listed");
        assert!(row["row_count"].is_i64(), "{row}");

        let path = format!("/b/admin/api/database/tables/{table}/columns");
        let columns = output_json(api(&ctx, &path).await).await;
        assert!(
            columns["columns"]
                .as_array()
                .expect("columns")
                .iter()
                .any(|c| c["name"] == "name"),
            "{columns}"
        );
    }

    /// **The schema is described as the catalog declares it.** Each column's
    /// declared type, `NOT NULL`, default and key membership come from the
    /// typed catalog read — both columns of a composite primary key included,
    /// where reading SQLite's `pk` as "is 1" marked only the first. And a
    /// table named outside the plain-identifier rule is browsable, with its
    /// count, as the listing shows it.
    #[tokio::test]
    async fn the_columns_carry_their_declared_type_not_null_default_and_every_key() {
        let ctx = TestContext::with_admin()
            .await
            .running_as(crate::blocks::admin::ADMIN_BLOCK_ID);
        let db = ctx.database_service();
        db.exec_raw(
            "CREATE TABLE \"Odd-Name\" (\
             b TEXT NOT NULL, \
             a INTEGER NOT NULL, \
             note VARCHAR(20) DEFAULT 'none', \
             PRIMARY KEY (a, b))",
            &[],
        )
        .await
        .expect("create a composite-key table");
        db.exec_raw(
            "INSERT INTO \"Odd-Name\" (a, b) VALUES (1, 'x'), (2, 'y'), (3, 'z')",
            &[],
        )
        .await
        .expect("seed three rows");

        let out = api(&ctx, "/b/admin/api/database/tables/Odd-Name/columns").await;
        let body = output_json(out).await;
        let columns = body["columns"].as_array().expect("columns");
        let column = |name: &str| {
            columns
                .iter()
                .find(|c| c["name"] == name)
                .unwrap_or_else(|| panic!("{name} is described: {body}"))
        };
        assert_eq!(column("b")["type"], "TEXT", "{body}");
        assert_eq!(column("b")["notnull"], true, "{body}");
        assert_eq!(column("b")["pk"], true, "the key's second column: {body}");
        assert_eq!(column("a")["type"], "INTEGER", "{body}");
        assert_eq!(column("a")["pk"], true, "the key's first column: {body}");
        assert_eq!(column("note")["type"], "VARCHAR(20)", "{body}");
        assert_eq!(column("note")["notnull"], false, "{body}");
        assert_eq!(column("note")["pk"], false, "{body}");
        assert_eq!(column("note")["default_value"], "'none'", "{body}");

        let mut msg = admin_msg("retrieve", "/b/admin/database");
        msg.set_meta("req.query.table", "Odd-Name");
        let parts = crate::blocks::admin::test_support::browser_request(&ctx, msg).await;
        assert_eq!(parts.status, 200);
        let html = String::from_utf8(parts.body).expect("UTF-8 body");
        assert!(html.contains("3 rows"), "{html}");
    }

    #[test]
    fn validate_accepts_select_pragma_explain_with() {
        assert!(validate_readonly_query("SELECT * FROM users").is_ok());
        assert!(validate_readonly_query("PRAGMA table_info(users)").is_ok());
        assert!(validate_readonly_query("EXPLAIN SELECT 1").is_ok());
        assert!(validate_readonly_query("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
    }

    #[test]
    fn validate_rejects_writes_and_multistatement() {
        assert!(validate_readonly_query("INSERT INTO users VALUES (1)").is_err());
        assert!(validate_readonly_query("UPDATE users SET x = 1").is_err());
        assert!(validate_readonly_query("DELETE FROM users").is_err());
        assert!(validate_readonly_query("SELECT 1; DROP TABLE users").is_err());
    }

    #[test]
    fn validate_rejects_recursive_cte() {
        // SEC-052: unbounded recursive CTEs are a DoS vector.
        assert!(validate_readonly_query(
            "WITH RECURSIVE x(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM x) SELECT * FROM x"
        )
        .is_err());
        // Plain (non-recursive) WITH still works.
        assert!(validate_readonly_query("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
    }

    #[test]
    fn validate_rejects_unsafe_pragma() {
        assert!(validate_readonly_query("PRAGMA writable_schema = 1").is_err());
        assert!(validate_readonly_query("PRAGMA journal_mode = WAL").is_err());
    }

    #[test]
    fn validate_accepts_safe_pragmas() {
        assert!(validate_readonly_query("PRAGMA table_info(users)").is_ok());
        assert!(validate_readonly_query("PRAGMA index_list(users)").is_ok());
        assert!(validate_readonly_query("PRAGMA database_list").is_ok());
    }

    #[test]
    fn validate_accepts_single_trailing_semicolon() {
        // Editors frequently auto-append `;`. A lone trailing terminator
        // is harmless; the no-semicolon rule exists to block piggy-backed
        // writes, not statement terminators.
        assert!(validate_readonly_query("SELECT * FROM users;").is_ok());
        assert!(validate_readonly_query("SELECT * FROM users ;").is_ok());
        assert!(validate_readonly_query("SELECT * FROM users;\n").is_ok());
        assert!(validate_readonly_query("  SELECT 1 ;  ").is_ok());
    }

    #[test]
    fn validate_still_rejects_multistatement_with_trailing_semicolon() {
        // Two real statements, the second terminated — must still be
        // rejected. Stripping one trailing `;` leaves the inner `;`
        // visible to the multi-statement check.
        let e = validate_readonly_query("SELECT 1; DROP TABLE users;").unwrap_err();
        assert!(matches!(e, QueryValidationError::Forbidden(_)));
        let e = validate_readonly_query("SELECT 1; SELECT 2;").unwrap_err();
        assert!(matches!(e, QueryValidationError::Forbidden(_)));
    }

    #[test]
    fn validate_marks_writes_as_forbidden() {
        let err = validate_readonly_query("INSERT INTO users VALUES (1)").unwrap_err();
        assert!(matches!(err, QueryValidationError::Forbidden(_)));
    }

    #[test]
    fn validate_marks_unknown_first_word_as_bad_request() {
        let err = validate_readonly_query("EXEC users").unwrap_err();
        assert!(matches!(err, QueryValidationError::BadRequest(_)));
    }

    /// A secret table is `Forbidden` (403), not `BadRequest` — the query is
    /// well-formed and the answer is "not here". The end-to-end coverage,
    /// including the shapes a result-set mask would have missed, lives in
    /// `tests/admin/sql_explorer_secrets.rs`.
    #[test]
    fn validate_refuses_every_secret_table_whatever_shape_names_it() {
        for entry in crate::secret_tables::SECRET_TABLES {
            let table = entry.table;
            for query in [
                format!("SELECT * FROM {table}"),
                format!("SELECT x AS v FROM {table}"),
                format!("WITH q AS (SELECT x FROM {table}) SELECT * FROM q"),
                format!("PRAGMA table_info({table})"),
            ] {
                let err = validate_readonly_query(&query).unwrap_err();
                assert!(
                    matches!(err, QueryValidationError::Forbidden(_)),
                    "{query}: {err:?}"
                );
                assert!(err.message().contains(table), "{query}: {err:?}");
            }
        }
    }

    #[test]
    fn validate_accepts_every_read_and_refuses_every_write() {
        for read in sql_explorer_proof::READS {
            let sql = read.sql;
            assert!(validate_readonly_query(sql).is_ok(), "{sql:?}");
        }
        for sql in sql_explorer_proof::WRITES {
            assert!(validate_readonly_query(sql).is_err(), "{sql:?}");
        }
    }

    /// Each row hides a write in what one backend calls code and a lexer
    /// blind to the ambiguity calls a literal or a comment. Whether the rows
    /// are attacks is shown against the engines (`sql_explorer_proof::check`).
    #[test]
    fn validate_refuses_every_write_hidden_behind_an_ambiguity() {
        let accepted: Vec<_> = sql_explorer_proof::HIDDEN_WRITES
            .iter()
            .filter(|row| validate_readonly_query(row.sql).is_ok())
            .collect();
        assert!(accepted.is_empty(), "{accepted:#?}");
    }

    /// What a scan of the raw text would refuse is accepted only when every
    /// backend agrees on where the statement's literals and comments are.
    #[test]
    fn validate_accepts_beyond_the_raw_text_scan_only_with_a_code_view() {
        let corpus = sql_explorer_proof::corpus();
        let mut beyond = 0;
        for sql in &corpus {
            if validate_readonly_query(sql).is_ok() && raw_text_validator(sql).is_err() {
                assert!(code_view(sql).is_some(), "{sql:?}");
                beyond += 1;
            }
        }
        // The property is about statements the two disagree on.
        assert!(beyond >= 100, "{beyond} of {}", corpus.len());
    }

    #[test]
    fn validate_reads_a_keyword_inside_an_identifier_as_the_identifier() {
        for sql in [
            "SELECT last_update, delete_at FROM t",
            "SELECT into_stock, x_drop_y FROM t",
            "SELECT merged_into_id::text FROM t",
            "SELECT x1into, a_1into, t.e1into, t1.e1into FROM t",
            "SELECT 0xFF, 1_000, 1e5, 1.5e3, 1.e1 FROM t",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        // No code view: `_` bounds a word in the raw text.
        assert!(validate_readonly_query("SELECT `last_update` FROM t").is_err());
    }

    #[test]
    fn validate_allows_replace_only_as_a_function_call() {
        for sql in [
            "SELECT replace(a, 'x', 'y') FROM t",
            "SELECT replace /* c */ (a, 'x', 'y') FROM t",
            "SELECT replace(a, 'x', 'y')::text FROM t",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        for sql in [
            "WITH a AS (SELECT 1) REPLACE INTO t (id) VALUES (1)",
            "SELECT replace(a, 'x', 'y') FROM t WHERE replace",
            "SELECT replace \"(\" FROM t",
            // No code view: the `(` may be inside a literal or a comment.
            "SELECT replace(`a`, 'x', 'y') FROM t",
        ] {
            assert!(validate_readonly_query(sql).is_err(), "{sql}");
        }
    }

    /// In a statement with no code view a refused word may be text, so the
    /// message says why it is refused and does not call it a write.
    #[test]
    fn validate_says_when_a_word_is_refused_only_because_the_text_is_ambiguous() {
        for (sql, what) in [
            (
                r"SELECT a FROM t WHERE a LIKE '%signed into\_%' ESCAPE '\'",
                "the word INTO is",
            ),
            ("SELECT `last_update` FROM t", "the word UPDATE is"),
            ("SELECT ARRAY['a;b']", "a semicolon is"),
            (
                "EXPLAIN SELECT `a` FROM t WHERE a = 'pragma'",
                "the word PRAGMA is",
            ),
            ("EXPLAIN SELECT `execute` FROM t", "the word EXECUTE is"),
        ] {
            let err = validate_readonly_query(sql).unwrap_err();
            assert!(matches!(err, QueryValidationError::Forbidden(_)), "{sql}");
            assert_eq!(
                err.message(),
                format!(
                    "This statement uses syntax the editor cannot read safely, so {what} \
                     refused even inside text or a name"
                ),
                "{sql}"
            );
        }
        let err = validate_readonly_query("WITH a AS (SELECT 1) DELETE FROM t").unwrap_err();
        assert_eq!(err.message(), "DELETE is not allowed in read-only queries");
    }

    #[test]
    fn validate_matches_a_pragma_by_its_exact_name_and_refuses_assignment() {
        for sql in [
            "PRAGMA table_info (users)",
            "pragma table_list",
            "PRAGMA table_list(users)",
            "PRAGMA integrity_check(5)",
            "PRAGMA page_size;",
            "/* c */ PRAGMA /* c */ page_count",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        for sql in [
            "PRAGMA",
            "PRAGMA page_sizes",
            "PRAGMA table_information(users)",
            "PRAGMA page_size = 4096",
            "PRAGMA page_size=4096",
            "PRAGMA page_size(4096)",
            "PRAGMA table_info(users) = 1",
            "PRAGMA table_info users",
            "PRAGMA main.writable_schema(1)",
            "PRAGMA /* table_info */ writable_schema(1)",
        ] {
            let err = validate_readonly_query(sql).unwrap_err();
            assert!(
                matches!(err, QueryValidationError::BadRequest(_)),
                "{sql}: {err:?}"
            );
        }
    }

    #[test]
    fn validate_explains_only_a_select_or_a_with() {
        for sql in [
            "EXPLAIN SELECT* FROM t",
            "EXPLAIN(ANALYZE)SELECT 1",
            "EXPLAIN(ANALYZE)WITH\"x\"AS(SELECT 1)SELECT*FROM\"x\"",
            "explain query plan select 1",
            "EXPLAIN ANALYSE VERBOSE SELECT 1",
            "EXPLAIN /* c */ ( ANALYZE , FORMAT JSON ) /* c */ SELECT 1;",
            "EXPLAIN SELECT pragma, execute FROM t",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        for sql in [
            "EXPLAIN",
            "EXPLAIN PRAGMA table_info(t)",
            "EXPLAIN /* c */ PRAGMA writable_schema(1)",
            "EXPLAIN EXECUTE p",
            "EXPLAIN EXPLAIN SELECT 1",
            "EXPLAIN QUERY SELECT 1",
            "EXPLAIN PLAN SELECT 1",
            "EXPLAIN QUERY PLAN ANALYZE SELECT 1",
            "EXPLAIN VERBOSE ANALYZE SELECT 1",
            "EXPLAIN ANALYZE ANALYZE SELECT 1",
            "EXPLAIN ANALYZE (VERBOSE) SELECT 1",
            "EXPLAIN (ANALYZE) VERBOSE SELECT 1",
            "EXPLAIN (ANALYZE) (VERBOSE) SELECT 1",
            "EXPLAIN (ANALYZE (x) SELECT 1",
            "EXPLAIN (ANALYZE (x)) SELECT 1",
            "EXPLAIN (ANALYZE SELECT 1",
            "EXPLAIN SELECTED",
            "EXPLAIN SELECT$ 1",
            "EXPLAIN 'x' SELECT 1",
        ] {
            let err = validate_readonly_query(sql).unwrap_err();
            assert_eq!(
                err.message(),
                "EXPLAIN is only available for SELECT and WITH queries",
                "{sql}"
            );
            assert!(matches!(err, QueryValidationError::BadRequest(_)), "{sql}");
        }
    }

    #[test]
    fn validate_ends_the_first_word_where_an_identifier_ends() {
        for sql in [
            "SELECT* FROM t",
            "SELECT(1)",
            "SELECT'a'",
            "SELECT\"a\"FROM t",
            "SELECT-1",
            "SELECT/**/1",
            "WITH\"x\"AS(SELECT 1)SELECT*FROM\"x\"",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        for sql in [
            "SELECTX 1",
            "SELECT_ 1",
            "SELECT1",
            "SELECT$ 1",
            "SELECTé 1",
            "WITHX AS (SELECT 1) SELECT 1",
            "EXPLAINX SELECT 1",
            "PRAGMAX table_info(t)",
            "1SELECT 1",
            "(SELECT 1)",
            "\"SELECT\" 1",
            "*SELECT 1",
            // No code view: the word stands alone or is not the keyword.
            "SELECT* FROM `t`",
        ] {
            let err = validate_readonly_query(sql).unwrap_err();
            assert_eq!(
                err.message(),
                "Only SELECT, PRAGMA, EXPLAIN, and WITH queries are allowed",
                "{sql}"
            );
        }
    }

    #[test]
    fn validate_allows_a_pragma_table_function_only_by_the_pragma_whitelist() {
        for sql in [
            "SELECT * FROM pragma_table_info('t')",
            "SELECT m.name, c.name FROM sqlite_master m JOIN pragma_table_info(m.name) c",
            "SELECT * FROM \"pragma_index_list\"('t'), [PRAGMA_page_size], `Pragma_Page_Count`",
        ] {
            assert!(validate_readonly_query(sql).is_ok(), "{sql}");
        }
        for sql in [
            "SELECT * FROM pragma_optimize",
            "SELECT * FROM \"pragma_optimize\"",
            "SELECT * FROM [pragma_optimize]",
            "SELECT * FROM `pragma_optimize`",
            "SELECT * FROM PrAgMa_OpTiMiZe(-1)",
            "SELECT * FROM main.pragma_optimize",
            "EXPLAIN SELECT * FROM pragma_optimize",
            "SELECT * FROM pragma_table_info('t'), pragma_optimize",
            "SELECT * FROM pragma_table_info_x",
            "SELECT * FROM pragma_table_info$",
            "SELECT * FROM pragma_table_infoé",
            "SELECT * FROM pragma_",
            // Only a mention, refused all the same.
            "SELECT 'pragma_optimize'",
        ] {
            let err = validate_readonly_query(sql).unwrap_err();
            assert!(matches!(err, QueryValidationError::BadRequest(_)), "{sql}");
            assert!(
                err.message().contains("are pragma_table_info, pragma_"),
                "{sql}: {err:?}"
            );
        }
    }

    #[test]
    fn validate_refuses_a_query_over_the_length_limit() {
        let mut query = "SELECT 1".to_string();
        query.push_str(&" ".repeat(MAX_QUERY_BYTES - query.len()));
        assert!(validate_readonly_query(&query).is_ok());
        query.push(' ');
        let err = validate_readonly_query(&query).unwrap_err();
        assert!(matches!(err, QueryValidationError::BadRequest(_)));
        assert_eq!(
            err.message(),
            "This query is too long for the SQL editor (limit 100 KB)"
        );
        // The figure the JSON route publishes.
        let schema = schemars::schema_for!(contracts::AdminSqlQueryRequest);
        let schema = serde_json::to_string(&schema).unwrap();
        assert!(schema.contains("100 KB (100,000 bytes)"), "{schema}");
        assert_eq!(MAX_QUERY_BYTES, 100_000);
    }

    /// Each row repeats what a pass looks for, so that a pass which starts over
    /// at every occurrence reads the text once per occurrence. At 2 MiB that
    /// takes hours.
    #[test]
    fn validate_reads_a_long_query_once() {
        let rows = [
            ("SELECT ", "[", "]"),
            ("SELECT 1", "INTO", ""),
            ("SELECT x", "INTO", ""),
            ("SELECT ", "INTO_", "x"),
            ("SELECT `1", "INTO_", "x"),
            // No keyword, so that nothing ends the scan early.
            ("SELECT `x", "a_", ""),
            ("SELECT x", ".a", ""),
            ("EXPLAIN SELECT `x", "a_", ""),
            ("SELECT 1", ".1", "x"),
            ("SELECT ", ":a(", ""),
            ("SELECT ", ":a::", "("),
            ("SELECT ", "$a", ""),
            ("SELECT ", "REPLACE( ", ""),
            ("SELECT ", "''", ""),
            ("SELECT ", "/**/", ""),
            ("SELECT ", "u&", ""),
            ("SELECT ", "impresspress__", ""),
            ("SELECT ", "pragma_", ""),
            ("SELECT ", "pragma_page_size ", ""),
            ("PRAGMA table_info(", "(", ")"),
            ("EXPLAIN (", "(", ") SELECT 1"),
            ("EXPLAIN (", "ANALYZE,", ") SELECT 1"),
            ("EXPLAIN ", "ANALYZE ", "SELECT 1"),
            ("EXPLAIN SELECT `", "PRAGMA_PAGE_SIZE ", "`"),
            ("", "\u{a0}", ""),
            ("SELECT 1", ";", ""),
        ];
        for (before, unit, after) in rows {
            let text = |length: usize| {
                let count = (length - before.len() - after.len()) / unit.len();
                format!("{before}{}{after}", unit.repeat(count))
            };
            // The answers are the other tests' subject.
            let _ = validate_readonly_query(&text(MAX_QUERY_BYTES));
            let _ = validate_text(&text(2 << 20));
        }
    }

    /// The validator that scans the raw text of every statement, the oracle
    /// of `validate_accepts_beyond_the_raw_text_scan_only_with_a_code_view`.
    fn raw_text_validator(query: &str) -> Result<(), QueryValidationError> {
        let trimmed = query.trim();

        // Strip one trailing `;` (and any whitespace after it) before the
        // multi-statement check. Editors frequently auto-append a terminator,
        // and the no-semicolon rule exists to block *piggy-backed* writes
        // like `SELECT 1; DROP TABLE x` — a lone terminator carries none of
        // that risk and produces a footgun otherwise. After stripping, a
        // remaining `;` means there's more than one statement and we reject.
        let trimmed = trimmed
            .strip_suffix(';')
            .map(|s| s.trim_end())
            .unwrap_or(trimmed);

        // Reject multi-statement queries (prevent piggy-backed writes).
        if trimmed.contains(';') {
            return Err(QueryValidationError::Forbidden(
                "Multi-statement queries are not allowed".to_string(),
            ));
        }

        // A query that names a table holding authentication material is refused
        // whatever verb it uses and whatever it would have done with the rows.
        // Placed ahead of the keyword scan, the PRAGMA whitelist and the
        // first-word check so the refusal never depends on any of them reading the
        // statement the way the backend will: an `EXPLAIN`, a `PRAGMA`, or a shape
        // none of them recognise is refused here just the same.
        if crate::secret_tables::rejects_unicode_escape(trimmed) {
            return Err(QueryValidationError::Forbidden(
                "Unicode-escaped identifiers and string constants (U&\"…\" / U&'…') are not \
                 allowed: they can spell a table name this validator would not see"
                    .to_string(),
            ));
        }
        if let Some(entry) = crate::secret_tables::secret_table_named_in(trimmed) {
            return Err(QueryValidationError::Forbidden(entry.refusal()));
        }

        let query_upper = trimmed.to_uppercase();

        const FORBIDDEN_KEYWORDS: &[&str] = &[
            "INSERT",
            "UPDATE",
            "DELETE",
            "DROP",
            "ALTER",
            "CREATE",
            "REPLACE",
            "ATTACH",
            "DETACH",
            "REINDEX",
            "VACUUM",
            "SAVEPOINT",
            "RELEASE",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "RETURNING",
            // SEC-052: reject WITH RECURSIVE — unbounded recursive CTEs are a
            // cheap DoS vector against the admin SQL explorer. A plain
            // (non-recursive) WITH is still allowed via the first-word check.
            "RECURSIVE",
        ];
        for keyword in FORBIDDEN_KEYWORDS {
            let upper = query_upper.as_str();
            let kw = *keyword;
            let mut start = 0;
            while let Some(pos) = upper[start..].find(kw) {
                let abs_pos = start + pos;
                let before_ok =
                    abs_pos == 0 || !upper.as_bytes()[abs_pos - 1].is_ascii_alphanumeric();
                let after_pos = abs_pos + kw.len();
                let after_ok = after_pos >= upper.len()
                    || !upper.as_bytes()[after_pos].is_ascii_alphanumeric();
                if before_ok && after_ok {
                    return Err(QueryValidationError::Forbidden(format!(
                        "{keyword} is not allowed in read-only queries"
                    )));
                }
                start = abs_pos + kw.len();
            }
        }

        let first_word = query_upper.split_whitespace().next().unwrap_or("");

        if first_word == "PRAGMA" {
            const SAFE_PRAGMAS: &[&str] = &[
                "TABLE_INFO",
                "TABLE_LIST",
                "TABLE_XINFO",
                "INDEX_LIST",
                "INDEX_INFO",
                "FOREIGN_KEY_LIST",
                "DATABASE_LIST",
                "COMPILE_OPTIONS",
                "INTEGRITY_CHECK",
                "QUICK_CHECK",
                "PAGE_COUNT",
                "PAGE_SIZE",
                "FREELIST_COUNT",
            ];
            let pragma_name = query_upper
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .trim_start_matches('"')
                .split('(')
                .next()
                .unwrap_or("");
            if !SAFE_PRAGMAS.iter().any(|p| pragma_name.starts_with(p)) {
                return Err(QueryValidationError::BadRequest(
                    "Only read-only PRAGMA queries are allowed (table_info, index_list, etc.)"
                        .to_string(),
                ));
            }
        }

        match first_word {
            "SELECT" | "PRAGMA" | "EXPLAIN" | "WITH" => Ok(()),
            _ => Err(QueryValidationError::BadRequest(
                "Only SELECT, PRAGMA, EXPLAIN, and WITH queries are allowed".to_string(),
            )),
        }
    }
}
