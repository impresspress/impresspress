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
/// through, so a construct not known to be read alike belongs with the `None`s.
///
/// Each `None` stands for a way to hide code from one reader inside what the
/// other calls a literal or a comment. `super::sql_explorer_proof` holds an
/// attack for every one:
///
/// - **`\'` inside a `'…'` literal.** PostgreSQL's `E'…'`, and its plain `'…'`
///   when `standard_conforming_strings` is off, read an escaped quote; SQLite
///   reads the end of the literal. Any other escape consumes no quote, and a
///   backslash outside `'…'` escapes nothing, so neither moves an end.
/// - **`$$` and `$tag$`.** PostgreSQL's dollar quoting, which SQLite lacks: a
///   quote between the delimiters is content to one and a delimiter to the
///   other. `$1` opens nothing.
/// - **A quote or a comment opener inside `[…]`**, which SQLite reads as one
///   quoted identifier and PostgreSQL as a subscript with an expression in it.
///   A `[` never closed reaches to the end of the statement.
/// - **A quote or a comment opener inside `:name(…)`**, or after `@`, `#` or
///   `$` in place of the `:`. SQLite reads a bind variable with a
///   parenthesised suffix as one token, up to the first `)` or whitespace. Its
///   name takes `::` in; any `:` is taken here, which covers more. The cast in
///   `x::numeric(10,2)` has that shape and holds no opener; `@>`, `#>>` and
///   `::date` do not have it.
/// - **A backtick.** SQLite quotes identifiers with it; to PostgreSQL it is an
///   operator character.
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
/// # Why the rest is read alike
///
/// The scan drops text only from a quote, `--` or `/*` it meets in code, so it
/// is enough that both backends are in code there too. They are at the start.
/// Afterwards, a backend could be inside something else only if a token that
/// just one of them has (a dollar-quoted string, a backticked or bracketed
/// identifier, a variable's suffix) had opened earlier and still ran. Each of
/// those opens at a byte the scan also met in code, and there it returned
/// `None`, or for a bracket or a variable remembered how far the token reaches
/// (`swallowed`), and returns `None` at an opener before that. The scan steps
/// byte by byte through such a token instead of over it, so this holds without
/// deciding whether the byte really starts one.
///
/// A literal both are in ends alike: a doubled quote is a quote inside it, and
/// a `B`, `E`, `N` or `X` prefix moves neither end without a `\'`. A `--` or
/// `/*` also opens a comment directly after an operator character.
///
/// # Cost
///
/// Linear in the statement. The scan only moves forward, a literal or comment
/// is read once to find its end and once for what may not be in it, and each
/// search ahead (the next `]`, the end of a name, the end of a variable's
/// suffix) starts where the previous one of its kind stopped ([`next_at`]).
///
/// Sources: SQLite's `sqlite3GetToken` (`tokenize.c`); PostgreSQL's
/// `src/backend/parser/scan.l` and "Lexical Structure" in its manual.
pub(super) fn code_view(statement: &str) -> Option<String> {
    if statement.contains('\0') {
        return None;
    }
    let bytes = statement.as_bytes();
    let mut view = String::with_capacity(statement.len());
    // Where the code not yet copied to `view` starts.
    let mut code = 0;
    let mut at = 0;
    // Where the bracketed identifiers and variable suffixes met so far end, at
    // the furthest: a literal or comment opening before it is content to one
    // backend.
    let mut swallowed = 0;
    let (mut bracket, mut name_end, mut suffix_end) = (0, 0, 0);
    // Every index below is at an ASCII byte or just past one, so the slices
    // are on character boundaries.
    while let Some(&byte) = bytes.get(at) {
        let next = bytes.get(at + 1);
        let (end, stands_for) = match byte {
            b'\'' | b'"' | b'-' | b'/' if at < swallowed && opens(byte, next) => return None,
            b'\'' => {
                let end = literal_end(bytes, at)?;
                if statement[at..end].contains("\\'") {
                    return None;
                }
                (end, "''")
            }
            b'"' => (literal_end(bytes, at)?, "\"\""),
            b'-' if opens(byte, next) => (line_comment_end(bytes, at)?, " "),
            b'/' if opens(byte, next) => (block_comment_end(statement, at)?, " "),
            _ => {
                match byte {
                    b'`' => return None,
                    b'$' if is_dollar_quote(bytes, at) => return None,
                    b'$' | b':' | b'@' | b'#' => {
                        let name = at + 1;
                        let end = next_at(&mut name_end, bytes, name, |b| {
                            !is_identifier_byte(b) && b != b':'
                        });
                        if name < end && bytes.get(end) == Some(&b'(') {
                            let end = next_at(&mut suffix_end, bytes, end, |b| {
                                matches!(b, b')' | b' ' | b'\t'..=b'\r')
                            });
                            swallowed = swallowed.max(end);
                        }
                    }
                    b'[' => {
                        let end = next_at(&mut bracket, bytes, at + 1, |b| b == b']');
                        swallowed = swallowed.max(end);
                    }
                    _ => {}
                }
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

/// Whether `byte`, followed by `next`, opens a literal or a comment both
/// backends have.
fn opens(byte: u8, next: Option<&u8>) -> bool {
    match byte {
        b'\'' | b'"' => true,
        b'-' => next == Some(&b'-'),
        b'/' => next == Some(&b'*'),
        _ => false,
    }
}

/// Whether an identifier may hold `byte` on either backend.
pub(super) fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii()
}

/// The first byte `wanted` at or after `from`, or the end of `bytes`. `known`
/// is the answer the previous search of the same kind gave, for an earlier
/// `from`, and still holds when `from` has not passed it. `from` is never 0.
///
/// All searches of one kind together read `bytes` once.
fn next_at(known: &mut usize, bytes: &[u8], from: usize, wanted: fn(u8) -> bool) -> usize {
    if *known < from {
        *known = bytes[from..]
            .iter()
            .position(|b| wanted(*b))
            .map_or(bytes.len(), |length| from + length);
    }
    *known
}

/// Whether the `$` at `at` starts a PostgreSQL dollar-quote delimiter, `$$` or
/// `$tag$`. A tag is an identifier without a `$`, so it starts with no digit.
/// It reads up to the next `$`, so all calls together read the text once.
fn is_dollar_quote(bytes: &[u8], at: usize) -> bool {
    let tag = &bytes[at + 1..];
    let length = tag
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || !b.is_ascii())
        .count();
    tag.get(length) == Some(&b'$') && !tag[0].is_ascii_digit()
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

    /// Each opener repeated, so that a scan which looks ahead from every one of
    /// them afresh reads the text once per opener. At 2 MiB that takes hours.
    #[test]
    fn a_long_statement_is_read_once() {
        for unit in [
            "[", "[]", ":a(", ":a()", ":a::", ":", "$a", "$1", "@a", "#a(", "''", "\"\"", "'",
            "'\n", "-", "--\n", "--\r\n", "/", "/**/", "/*", "/* ", "`",
        ] {
            let text = unit.repeat((2 << 20) / unit.len());
            for statement in [text.clone(), format!("{text}]"), format!("SELECT '{text}")] {
                // Whether there is a view is for the tests below.
                let _ = code_view(&statement);
            }
        }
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
            ("SELECT '\\d;' x, \"a\\\" y", "SELECT '' x, \"\" y"),
            ("SELECT 1 -- C:\\\n+ 1", "SELECT 1  \n+ 1"),
            ("SELECT a::date, ';'", "SELECT a::date, ''"),
            (
                "SELECT a::numeric(10,2), ';'",
                "SELECT a::numeric(10,2), ''",
            ),
            (
                "SELECT a::numeric(10, 2), ';'",
                "SELECT a::numeric(10, 2), ''",
            ),
            ("SELECT :a, @b, $1, $c, ';'", "SELECT :a, @b, $1, $c, ''"),
            ("SELECT :a (';')", "SELECT :a ('')"),
            ("SELECT a @> ';' b #>> ';'", "SELECT a @> '' b #>> ''"),
            ("SELECT a[1], b[1:2], ';'", "SELECT a[1], b[1:2], ''"),
            ("SELECT [a b], ';'", "SELECT [a b], ''"),
            ("SELECT a[1; DELETE", "SELECT a[1; DELETE"),
        ] {
            assert_eq!(view(statement), expected, "{statement:?}");
        }
    }

    #[test]
    fn a_statement_the_backends_read_differently_has_no_view() {
        for statement in [
            "SELECT 'a\\'",
            "SELECT 'a\\'b'",
            "SELECT 'a\\\\'",
            "SELECT $$a$$",
            "SELECT $t$a$t$",
            "SELECT $é_1$a$é_1$",
            "SELECT $1$$a$$",
            "SELECT :a('",
            "SELECT :a(x\"",
            "SELECT @a(--)",
            "SELECT #a(/*)",
            "SELECT $a(')",
            "SELECT $1(')",
            "SELECT :é(')",
            "SELECT :a::b(')",
            "SELECT :a::(')",
            "SELECT 1::numeric('10')",
            "SELECT [']",
            "SELECT [\"]",
            "SELECT [a--]",
            "SELECT [a/*]",
            "SELECT ARRAY['a']",
            "SELECT a[1, 'x'",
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
