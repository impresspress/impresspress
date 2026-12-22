//! The part of a SQL statement that is code, for the read-only check of the
//! SQL explorer (`super::database::validate_readonly_query`).

/// `statement` with its comments replaced by a space and the content of its
/// `'…'` and `"…"` literals removed (the quotes stay), or `None` when the
/// backends this app runs on would not all agree on where those stretches
/// begin and end.
///
/// # The rule: ignore only what every backend ignores
///
/// The read-only check looks for write keywords and a second statement. Text
/// this function drops is text that check never sees, so a stretch may be
/// dropped only if SQLite (native, D1 and sql.js) AND PostgreSQL both lex it
/// as literal or comment content. The validator does not ask which backend it
/// is running on: a statement one of them reads differently is `None`, and
/// `None` makes the caller scan the raw text, literals and comments included.
/// That refuses some harmless statements. The other mistake lets a write
/// through, so a construct not known to be read alike belongs in the `None`
/// arm.
///
/// Each `None` below stands for a statement that hides a write (`b AS (DELETE
/// …)`, or a second statement after `;`) inside what the other backend calls a
/// literal or a comment:
///
/// - **A backslash, anywhere.** PostgreSQL's `E'…'`, and its plain `'…'` when
///   `standard_conforming_strings` is off, read `\'` as an escaped quote;
///   SQLite reads the quote as the end of the literal.
///   `WITH a AS (SELECT E'\''), b AS (DELETE FROM t RETURNING *) SELECT '' FROM b --'`
///   is one long literal to a lexer that ignores the escape, and a `DELETE` to
///   PostgreSQL.
/// - **`$`.** PostgreSQL's dollar quoting (`$$…$$`, `$tag$…$tag$`), which
///   SQLite lacks. In
///   `WITH a AS (SELECT $$'$$), b AS (DELETE FROM t RETURNING *) SELECT $$'$$ FROM b`
///   the two `'` are content, not a literal around the `DELETE`.
/// - **`:`, `@`, `#` (and `$`).** SQLite reads `:name(…)` as one bind variable
///   up to the `)`, quotes included, so in
///   `WITH a AS (SELECT :a(')) DELETE FROM t --'` the `'` opens nothing. To
///   PostgreSQL it opens a literal.
/// - **`[` and a backtick.** SQLite quotes identifiers with them, so the `'`
///   in ``SELECT 1 AS [']`` opens nothing; PostgreSQL reads an array subscript
///   and an operator.
/// - **`/*` inside a block comment.** PostgreSQL nests block comments, SQLite
///   ends the comment at the first `*/`. The nested opener may share its star
///   with the closer: `/* /*/` is closed to SQLite and two deep to PostgreSQL.
/// - **A carriage return in a `--` comment, unless a line feed follows it.**
///   PostgreSQL ends the comment there, SQLite at the line feed. `\r\n` ends
///   it for both, with nothing but whitespace between the two ends.
/// - **An unterminated literal or block comment, and a NUL byte**, where one
///   backend stops reading or refuses the statement.
///
/// `U&'…'` and `U&"…"` do not reach here: the caller refuses them outright
/// (`secret_tables::rejects_unicode_escape`).
///
/// What is left is read alike by both: a doubled quote is a quote inside its
/// literal, a `B`, `E`, `N` or `X` prefix moves neither end of a literal that
/// holds no backslash, and the first of a quote, `--` or `/*` wins, also when
/// it directly follows an operator character.
///
/// Sources: SQLite's `sqlite3GetToken` (`tokenize.c`); PostgreSQL's
/// `src/backend/parser/scan.l` and "Lexical Structure" in its manual.
/// `super::sql_explorer_proof` holds an attack for every arm and runs what the
/// validator accepts against both engines.
pub(super) fn code_view(statement: &str) -> Option<String> {
    if statement.contains(['\0', '\\']) {
        return None;
    }
    let bytes = statement.as_bytes();
    let mut view = String::with_capacity(statement.len());
    // Where the code not yet copied to `view` starts.
    let mut code = 0;
    let mut at = 0;
    // Every index below is at an ASCII byte or just past one, so the slices
    // are on character boundaries.
    while let Some(&byte) = bytes.get(at) {
        let (end, stands_for) = match byte {
            b'\'' => (literal_end(bytes, at)?, "''"),
            b'"' => (literal_end(bytes, at)?, "\"\""),
            b'-' if bytes.get(at + 1) == Some(&b'-') => (line_comment_end(bytes, at)?, " "),
            b'/' if bytes.get(at + 1) == Some(&b'*') => (block_comment_end(statement, at)?, " "),
            b'$' | b':' | b'@' | b'#' | b'[' | b'`' => return None,
            _ => {
                at += 1;
                continue;
            }
        };
        view.push_str(&statement[code..at]);
        view.push_str(stands_for);
        code = end;
        at = end;
    }
    view.push_str(&statement[code..]);
    Some(view)
}

/// Just past the quote that closes the literal opened at `open`, a doubled
/// quote being content; `None` when nothing closes it.
fn literal_end(bytes: &[u8], open: usize) -> Option<usize> {
    let quote = bytes[open];
    let mut at = open + 1;
    while let Some(&byte) = bytes.get(at) {
        if byte != quote {
            at += 1;
        } else if bytes.get(at + 1) == Some(&quote) {
            at += 2;
        } else {
            return Some(at + 1);
        }
    }
    None
}

/// The line break that ends the `--` comment at `open`, or the end of the
/// statement; `None` when a lone carriage return makes the end ambiguous.
fn line_comment_end(bytes: &[u8], open: usize) -> Option<usize> {
    let Some(length) = bytes[open..]
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
    else {
        return Some(bytes.len());
    };
    let end = open + length;
    (bytes[end] == b'\n' || bytes.get(end + 1) == Some(&b'\n')).then_some(end)
}

/// Just past the `*/` that closes the block comment at `open`; `None` when
/// nothing closes it, or when a `/*` inside it would nest on PostgreSQL.
fn block_comment_end(statement: &str, open: usize) -> Option<usize> {
    let body = &statement[open + 2..];
    let star = body.find("*/")?;
    // The closing star is included: `/*/` opens a nested comment with it.
    (!body[..=star].contains("/*")).then_some(open + 2 + star + 2)
}

#[cfg(test)]
mod tests {
    use super::code_view;

    fn view(statement: &str) -> String {
        code_view(statement).unwrap_or_else(|| panic!("ambiguous: {statement:?}"))
    }

    #[test]
    fn literals_are_emptied_and_comments_become_a_space() {
        for (statement, expected) in [
            ("SELECT 'a;b' x", "SELECT '' x"),
            ("SELECT 'it''s; DELETE' x", "SELECT '' x"),
            ("SELECT '' x", "SELECT '' x"),
            ("SELECT '''' x", "SELECT '' x"),
            ("SELECT \"a\"\"b;c\" FROM t", "SELECT \"\" FROM t"),
            ("SELECT '\"' x, \"'\" y", "SELECT '' x, \"\" y"),
            ("SELECT '--' x, '/*' y", "SELECT '' x, '' y"),
            ("SELECT 1 -- ' ; DELETE", "SELECT 1  "),
            ("-- it's\nSELECT 1", " \nSELECT 1"),
            ("-- it's\r\nSELECT 1", " \r\nSELECT 1"),
            ("SELECT/* ' -- */1", "SELECT 1"),
            ("SELECT 1/**/+/***/2", "SELECT 1 + 2"),
            ("SELECT 1 /*/ x */ y", "SELECT 1   y"),
            ("SELECT 2*/* c */3", "SELECT 2* 3"),
            ("SELECT 'é;' é", "SELECT '' é"),
            ("SELECT x'00', E'a'", "SELECT x'', E''"),
        ] {
            assert_eq!(view(statement), expected, "{statement:?}");
        }
    }

    #[test]
    fn a_statement_the_backends_read_differently_has_no_view() {
        for statement in [
            "SELECT 'a\\'",
            "SELECT \"a\\\"",
            "SELECT 1 \\",
            "SELECT 1 -- C:\\",
            "SELECT $$a$$",
            "SELECT $t$a$t$",
            "SELECT $1",
            "SELECT :a",
            "SELECT 1::text",
            "SELECT @a",
            "SELECT #a",
            "SELECT [a]",
            "SELECT `a`",
            "SELECT 1 /* /* */",
            "SELECT 1 /* /* */ */",
            "SELECT 1 /* /*/",
            "SELECT 1 /*",
            "SELECT 1 /*/",
            "SELECT 1 -- a\rb",
            "SELECT 1 -- a\r",
            "SELECT 1 -- a\r\r\n",
            "SELECT 'a",
            "SELECT 'a''",
            "SELECT \"a",
            "SELECT 1\0",
        ] {
            assert_eq!(code_view(statement), None, "{statement:?}");
        }
    }
}
