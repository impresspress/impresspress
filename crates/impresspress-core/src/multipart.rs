//! Request-side `multipart/form-data` parsing.
//!
//! Browsers upload files via `FormData`, which fetch/XHR send as a
//! `multipart/form-data` body: the file bytes are wrapped in a boundary
//! envelope with per-part headers. A handler that stores the raw request
//! body therefore stores the *envelope*, not the file. [`multipart_header`]
//! says which of the two a request sent, and [`extract_multipart_file`] finds
//! the file part so upload handlers can store the actual content.
//!
//! This is a deliberately small, synchronous parser over an already-buffered
//! body (upload handlers buffer through a quota-capped collect anyway) — NOT
//! a general streaming multipart implementation. It looks for the delimiters
//! in one pass over the body, and the content it finds is a slice of the
//! body, not a copy. It implements the subset of RFC 7578/2046 that real user
//! agents produce: CRLF line endings, `--{boundary}` delimiters at line
//! starts, and a closing `--{boundary}--` delimiter. Bodies that violate that
//! framing (e.g. a truncated body with no closing delimiter) yield `None`
//! rather than a guess, so callers can reject them as malformed.
//!
//! The counterpart request-body helpers for the other browser form encoding
//! (`application/x-www-form-urlencoded`) live in [`crate::util::parse_form_body`].

use memchr::memmem;

/// What separates the parts of a `multipart/form-data` body: 1 to 70 printable
/// ASCII characters, the last of them not a space. RFC 2046 §5.1.1 allows only
/// some of these, but clients in use send others, such as `*****`, and those
/// separate the parts just as well. A line break is not among them, so a
/// delimiter never spans two lines.
///
/// [`multipart_header`] is the only way to get one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary(String);

impl Boundary {
    fn new(value: String) -> Option<Self> {
        let usable = (1..=70).contains(&value.len())
            && value.bytes().all(|b| matches!(b, b' '..=b'~'))
            && !value.ends_with(' ');
        usable.then_some(Self(value))
    }
}

/// What a request's `Content-Type` says about its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultipartHeader {
    /// Any media type but `multipart/form-data`: the body is the content.
    NotMultipart,
    /// `multipart/form-data` without a usable boundary, so nothing can tell
    /// its parts apart. Carries what is wrong, for the client.
    Malformed(&'static str),
    /// `multipart/form-data`, and what separates its parts.
    Boundary(Boundary),
}

/// Read a request's `Content-Type`. The names in it are case-insensitive, and
/// the boundary may be in quotes.
pub fn multipart_header(content_type: &str) -> MultipartHeader {
    let media_type = content_type.split(';').next().unwrap_or_default();
    if !media_type
        .trim()
        .eq_ignore_ascii_case("multipart/form-data")
    {
        return MultipartHeader::NotMultipart;
    }
    let Some(value) = parameter(content_type, "boundary").and_then(read_value) else {
        return MultipartHeader::Malformed(
            "The Content-Type multipart/form-data has no readable boundary",
        );
    };
    match Boundary::new(value) {
        Some(boundary) => MultipartHeader::Boundary(boundary),
        None => MultipartHeader::Malformed(
            "The multipart boundary must be 1 to 70 printable ASCII characters and must not end \
             in a space",
        ),
    }
}

/// The file part of a `multipart/form-data` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartFile<'b> {
    /// The part's body — the actual file bytes, as they stand in the request.
    pub content: &'b [u8],
    /// `filename` parameter of the part's `Content-Disposition`. `None` when
    /// it has none, and when no quote ends the one it has.
    pub filename: Option<String>,
    /// The part's own `Content-Type` header, if present.
    pub content_type: Option<String>,
}

/// Find the file part of a buffered `multipart/form-data` body.
///
/// The file part is the first part whose `Content-Disposition` has a
/// `filename` parameter, whether or not the name in it can be read, falling
/// back to the first part named `file` (the field name the impresspress file
/// browser uses) when no part declares a filename. Returns `None` when the
/// framing is malformed or no file part exists.
pub fn extract_multipart_file<'b>(
    body: &'b [u8],
    boundary: &Boundary,
) -> Option<MultipartFile<'b>> {
    // The line break in front of a delimiter belongs to it, not to the
    // content before it, and tells it from the same characters further along
    // a line (RFC 2046 §5.1.1). Only a delimiter that opens the body has none.
    let opening = format!("--{}", boundary.0);
    let delimiter = format!("\r\n{opening}");

    // Where the part begins that the next delimiter ends.
    let mut start = body
        .starts_with(opening.as_bytes())
        .then_some(opening.len());
    let mut named_file = None;
    for end in memmem::find_iter(body, &delimiter) {
        let Some(start) = start.replace(end + delimiter.len()) else {
            continue; // Before the first delimiter there is no part.
        };
        let part = &body[start..end];
        if part.starts_with(b"--") {
            break; // The closing delimiter: only the epilogue comes after it.
        }
        let Some(part) = read_part(part) else {
            continue;
        };
        if part.has_filename {
            return Some(part.file);
        }
        if part.name.as_deref() == Some("file") {
            named_file.get_or_insert(part.file);
        }
    }
    named_file
}

/// What [`extract_multipart_file`] chooses the file part by, and the part as
/// the file it would be.
struct Part<'b> {
    /// `name` parameter of its `Content-Disposition`, if it has a readable one.
    name: Option<String>,
    /// Whether its `Content-Disposition` has a `filename` parameter.
    has_filename: bool,
    file: MultipartFile<'b>,
}

/// Read a part: all that stands between two delimiters. `None` when its
/// delimiter's line does not end where it should, or no empty line ends its
/// headers.
fn read_part(part: &[u8]) -> Option<Part<'_>> {
    let headers_end = memmem::find(part, b"\r\n\r\n")?;
    let headers = String::from_utf8_lossy(&part[..headers_end]);
    let mut lines = headers.split("\r\n");
    // First comes what is left of the delimiter's line: padding at most.
    if !lines.next()?.trim_matches([' ', '\t']).is_empty() {
        return None;
    }

    let mut disposition = "";
    let mut content_type = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case("content-disposition") {
            disposition = value;
        } else if name.eq_ignore_ascii_case("content-type") {
            content_type = Some(value.trim().to_string());
        }
    }

    let filename = parameter(disposition, "filename");
    Some(Part {
        name: parameter(disposition, "name").and_then(read_value),
        has_filename: filename.is_some(),
        file: MultipartFile {
            content: &part[headers_end + 4..],
            filename: filename.and_then(read_value),
            content_type,
        },
    })
}

/// The value, as it was sent, of the first parameter called `name`, whatever
/// its case, of a header value such as
/// `form-data; name="file"; filename="a;b.txt"`. `filename*` (RFC 5987) is
/// another name than `filename`.
fn parameter<'h>(header: &'h str, name: &str) -> Option<&'h str> {
    let mut rest = Some(header);
    let mut parameters = std::iter::from_fn(|| {
        let (parameter, behind) = split_parameter(rest?);
        rest = behind;
        Some(parameter)
    });
    parameters.find_map(|parameter| {
        let (found, value) = parameter.split_once('=')?;
        found
            .trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim())
    })
}

/// The first parameter of `header`, and what stands behind the `;` after it.
///
/// That is the first `;` behind the quotes around its value. Without quotes,
/// or when no quote ends the value, it is the first `;` there is, so a quote
/// that is left open hides no parameter.
fn split_parameter(header: &str) -> (&str, Option<&str>) {
    let behind_value = behind_name(header)
        .and_then(|rest| rest.strip_prefix('='))
        .and_then(|value| value.trim_start().strip_prefix('"'))
        .and_then(behind_quotes)
        .unwrap_or(header);
    match behind_value.split_once(';') {
        Some((_, rest)) => (&header[..header.len() - rest.len() - 1], Some(rest)),
        None => (header, None),
    }
}

/// What stands behind the `"` that ends a value. `quoted` is all that stands
/// behind the one that opens it.
///
/// It is the first `"` that [`ends_value`], whether or not a backslash stands
/// in front of it. A browser escapes no backslash: it sends the name `dir\` as
/// `"dir\"`. Other clients do not escape a quote. `None` when no quote ends
/// the value before the next one in quotes begins.
///
/// The time follows the length of the header, however many quotes it holds:
/// [`ends_value`] looks no further than to the next `"`, and what is read
/// again after `None` has no value in quotes in it.
fn behind_quotes(quoted: &str) -> Option<&str> {
    let mut rest = quoted;
    loop {
        let (text, behind) = rest.split_once('"')?;
        if ends_value(behind) {
            return Some(behind);
        }
        // The quote in `; filename="` opens another value.
        let parameter = text
            .rsplit_once(';')
            .and_then(|(_, next)| behind_name(next));
        if parameter.is_some_and(|rest| rest.trim_end() == "=") {
            return None;
        }
        rest = behind;
    }
}

/// Whether a `"` ends its value, by what stands behind it: the end of the
/// header, or a `;` and then the end or a parameter. Empty parameters may
/// stand between them (RFC 9110 §5.6.6), and that parameter may have no value.
fn ends_value(behind: &str) -> bool {
    let behind = behind.trim_start();
    if !behind.starts_with(';') {
        return behind.is_empty();
    }
    let next = behind.trim_start_matches(|c: char| c == ';' || c.is_whitespace());
    next.is_empty()
        || behind_name(next).is_some_and(|rest| rest.is_empty() || rest.starts_with(['=', ';']))
}

/// What stands behind the name of the parameter that `text` begins with. A
/// name is a token (RFC 9110 §5.6.2).
fn behind_name(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let rest = text
        .trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c));
    (rest.len() < text.len()).then(|| rest.trim_start())
}

/// The text of a parameter's value, in quotes or not. `None` for one that
/// opens with a quote and has no other that ends it.
fn read_value(value: &str) -> Option<String> {
    match value.strip_prefix('"') {
        Some(quoted) => quoted.strip_suffix('"').map(unescape),
        None => Some(value.to_string()),
    }
}

/// The text of a value in quotes, whether or not its client escapes.
///
/// One that does puts a backslash in front of every quote and backslash: `\"`
/// is a `"`, and `\\` a `\`. So a quote or a backslash that stands alone comes
/// from one that does not, and the text is what stands there: a browser sends
/// `C:\dir\x.txt` as it is. `%22` stays, because `a%22b.txt` may be what a file
/// is called.
fn unescape(quoted: &str) -> String {
    let mut text = String::with_capacity(quoted.len());
    let mut chars = quoted.chars().peekable();
    while let Some(c) = chars.next() {
        let escaped = match (c, chars.peek()) {
            ('\\', Some('"' | '\\')) => chars.next(),
            ('"' | '\\', _) => return quoted.to_string(),
            _ => None,
        };
        text.push(escaped.unwrap_or(c));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boundary a `Content-Type` gives, if it is a usable one.
    fn boundary_of(content_type: &str) -> Option<Boundary> {
        match multipart_header(content_type) {
            MultipartHeader::Boundary(boundary) => Some(boundary),
            MultipartHeader::NotMultipart | MultipartHeader::Malformed(_) => None,
        }
    }

    /// `content_type` is a form whose boundary cannot be used.
    fn assert_malformed(content_type: &str) {
        let header = multipart_header(content_type);
        assert!(
            matches!(header, MultipartHeader::Malformed(_)),
            "{content_type:?}: {header:?}"
        );
    }

    /// The file part of the request that sends `body` as `content_type`.
    fn file_of<'b>(body: &'b [u8], content_type: &str) -> Option<MultipartFile<'b>> {
        extract_multipart_file(body, &boundary_of(content_type)?)
    }

    /// The exact envelope shape observed live (WebKit `FormData` upload of
    /// `index.html` through the file browser): the extracted content must be
    /// the inner file bytes — NOT the envelope — plus the part's filename
    /// and content type.
    #[test]
    fn webkit_form_boundary_envelope_extracts_inner_file_bytes() {
        // An HTML *fragment* (no doctype/page-root tags): the parser is
        // content-agnostic, so keeping page-chrome markers out of the fixture
        // keeps the coarse `scripts/grep-guard-html.sh` guard happy.
        let file_bytes: &[u8] = b"<h1>hello from impresspress</h1>\n<p>an uploaded page</p>\n";
        let boundary = "----WebKitFormBoundaryqHHDhrDMqZoc7sHW";
        let mut body = Vec::new();
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            b"Content-Disposition: form-data; name=\"file\"; filename=\"index.html\"\r\n",
        );
        body.extend_from_slice(b"Content-Type: text/html\r\n\r\n");
        body.extend_from_slice(file_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let content_type = format!("multipart/form-data; boundary={boundary}");
        let file = file_of(&body, &content_type).expect("file part");
        assert_eq!(
            file.content, file_bytes,
            "must be the file, not the envelope"
        );
        assert_eq!(file.filename.as_deref(), Some("index.html"));
        assert_eq!(file.content_type.as_deref(), Some("text/html"));
    }

    /// Binary content survives intact: interior CRLFs, NUL bytes, and even a
    /// `\r\n--`-prefixed run that *almost* looks like a delimiter must not
    /// split or truncate the part.
    #[test]
    fn binary_content_with_crlf_and_near_boundary_bytes_is_preserved() {
        let file_bytes: &[u8] = b"\x00\x01\r\n--not-the-boundary\r\nmore\x00bytes\r\n";
        let boundary = "b0undary123";
        let mut body = Vec::new();
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            b"Content-Disposition: form-data; name=\"file\"; filename=\"blob.bin\"\r\n",
        );
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(file_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let file = file_of(&body, &format!("multipart/form-data; boundary={boundary}"))
            .expect("file part");
        assert_eq!(file.content, file_bytes);
    }

    /// A text field before the file (the common multi-field `FormData` shape)
    /// is skipped: the part WITH a filename wins.
    #[test]
    fn picks_the_file_part_not_a_preceding_text_field() {
        let boundary = "XyZ";
        let body = concat!(
            "--XyZ\r\n",
            "Content-Disposition: form-data; name=\"description\"\r\n",
            "\r\n",
            "a text field, not the file\r\n",
            "--XyZ\r\n",
            "Content-Disposition: form-data; name=\"upload\"; filename=\"a.txt\"\r\n",
            "Content-Type: text/plain\r\n",
            "\r\n",
            "file content\r\n",
            "--XyZ--\r\n",
        )
        .as_bytes();

        let file =
            file_of(body, &format!("multipart/form-data; boundary={boundary}")).expect("file part");
        assert_eq!(file.content, b"file content");
        assert_eq!(file.filename.as_deref(), Some("a.txt"));
    }

    /// No part has a filename, but one is named `file` (the field name the
    /// file browser uses) — that part is the fallback.
    #[test]
    fn falls_back_to_the_part_named_file_when_no_filename() {
        let body = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"\r\n",
            "\r\n",
            "content without filename\r\n",
            "--B--\r\n",
        )
        .as_bytes();

        let file = file_of(body, "multipart/form-data; boundary=B").expect("fallback file part");
        assert_eq!(file.content, b"content without filename");
        assert_eq!(file.filename, None);
        assert_eq!(file.content_type, None);
    }

    /// Of several parts named `file` the first is the fallback, whatever the
    /// case of its headers' names.
    #[test]
    fn falls_back_to_the_first_part_named_file() {
        let body = concat!(
            "--B\r\n",
            "CONTENT-DISPOSITION: form-data; name=\"file\"\r\n",
            "content-type: text/csv\r\n",
            "\r\n",
            "first\r\n",
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"\r\n",
            "Content-Type: text/plain\r\n",
            "\r\n",
            "second\r\n",
            "--B--\r\n",
        )
        .as_bytes();

        let file = file_of(body, "multipart/form-data; boundary=B").expect("fallback file part");
        assert_eq!(file.content, b"first");
        assert_eq!(file.content_type.as_deref(), Some("text/csv"));
    }

    /// A part without its own `Content-Type` header reports `None` so the
    /// caller can apply its fallback (extension-based detection).
    #[test]
    fn part_without_content_type_reports_none() {
        let body = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"x.bin\"\r\n",
            "\r\n",
            "data\r\n",
            "--B--\r\n",
        )
        .as_bytes();

        let file = file_of(body, "multipart/form-data; boundary=B").expect("file part");
        assert_eq!(file.content_type, None);
        assert_eq!(file.filename.as_deref(), Some("x.bin"));
    }

    /// Zero-length files are legal and round-trip as empty content.
    #[test]
    fn empty_file_part_yields_empty_content() {
        let body = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"empty.txt\"\r\n",
            "\r\n",
            "\r\n",
            "--B--\r\n",
        )
        .as_bytes();

        let file = file_of(body, "multipart/form-data; boundary=B").expect("file part");
        assert_eq!(file.content, b"");
    }

    /// Malformed / non-multipart inputs yield `None` instead of a guess.
    #[test]
    fn rejects_non_multipart_and_malformed_bodies() {
        // Not multipart at all.
        assert_eq!(file_of(b"raw body", "text/plain"), None);
        // Multipart mime but no boundary parameter.
        assert_eq!(file_of(b"x", "multipart/form-data"), None);
        // Truncated body: no closing delimiter, so the part has no end.
        let truncated = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n",
            "\r\n",
            "content that never terminates",
        )
        .as_bytes();
        assert_eq!(file_of(truncated, "multipart/form-data; boundary=B"), None);
        // No file part (text fields only).
        let no_file = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"note\"\r\n",
            "\r\n",
            "text\r\n",
            "--B--\r\n",
        )
        .as_bytes();
        assert_eq!(file_of(no_file, "multipart/form-data; boundary=B"), None);
        // A part behind the closing delimiter is none of the body's.
        let epilogue = [
            no_file,
            b"--B\r\nContent-Disposition: form-data; filename=\"a\"\r\n\r\nx\r\n--B--\r\n",
        ]
        .concat();
        assert_eq!(file_of(&epilogue, "multipart/form-data; boundary=B"), None);
        // No part begins behind a line that goes on after the boundary.
        for line in ["--Bx", "--B x"] {
            let body = format!(
                "--B\r\n\
                 Content-Disposition: form-data; name=\"note\"\r\n\
                 \r\n\
                 text\r\n\
                 {line}\r\n\
                 Content-Disposition: form-data; filename=\"inner.txt\"\r\n\
                 \r\n\
                 x\r\n\
                 --B--\r\n"
            );
            let file = file_of(body.as_bytes(), "multipart/form-data; boundary=B");
            assert_eq!(file, None, "{line}");
        }
    }

    #[test]
    fn boundary_parsing_handles_quotes_case_and_extra_params() {
        assert_eq!(
            boundary_of("multipart/form-data; boundary=abc"),
            Some(Boundary("abc".to_string()))
        );
        assert_eq!(
            boundary_of("multipart/form-data; boundary=\"quoted-b\""),
            Some(Boundary("quoted-b".to_string()))
        );
        assert_eq!(
            boundary_of("Multipart/Form-Data; charset=utf-8; Boundary=xyz"),
            Some(Boundary("xyz".to_string()))
        );
        assert_malformed("multipart/form-data");
        assert_malformed("multipart/form-data; boundary=");
        assert_eq!(
            multipart_header("application/json"),
            MultipartHeader::NotMultipart
        );
        assert_eq!(
            multipart_header("multipart/mixed; boundary=abc"),
            MultipartHeader::NotMultipart,
            "only form-data bodies are form uploads"
        );
    }

    #[test]
    fn a_boundary_is_1_to_70_printable_ascii_characters() {
        let longest = "b".repeat(70);
        for value in ["b", "*****", " b b", longest.as_str()] {
            assert_eq!(
                boundary_of(&format!("multipart/form-data; boundary=\"{value}\"")),
                Some(Boundary(value.to_string()))
            );
        }
        for c in ' '..='~' {
            let escape = if matches!(c, '"' | '\\') { "\\" } else { "" };
            assert_eq!(
                boundary_of(&format!("multipart/form-data; boundary=\"b{escape}{c}b\"")),
                Some(Boundary(format!("b{c}b")))
            );
        }
        let too_long = "b".repeat(71);
        for value in ["", " ", "b ", "b\u{fc}", too_long.as_str()] {
            assert_malformed(&format!("multipart/form-data; boundary=\"{value}\""));
        }
        // Quotes that hold only a part of the value.
        assert_malformed("multipart/form-data; boundary=\"abc");
        assert_malformed("multipart/form-data; boundary=\"abc\"def");
    }

    /// A boundary holds no line break, so no two delimiters of a body can
    /// overlap. Header values cannot carry one over HTTP either, but
    /// `multipart_header` is `pub` and does not count on that.
    #[test]
    fn a_boundary_with_a_line_break_is_refused() {
        assert_malformed("multipart/form-data; boundary=\"\r\n--\"");
    }

    /// Any ASCII control byte in the boundary (not just CR/LF) is rejected —
    /// RFC 2046 §5.1.1's `bcharsnospace` grammar doesn't allow control
    /// characters in a boundary at all.
    #[test]
    fn boundary_with_other_control_chars_is_rejected() {
        for control in ['\t', '\u{0007}', '\u{007f}'] {
            assert_malformed(&format!("multipart/form-data; boundary=\"a{control}b\""));
        }
    }

    /// `filename*` (RFC 5987) must not be confused with `filename`.
    #[test]
    fn extended_filename_star_param_does_not_match_filename() {
        assert_eq!(
            parameter("form-data; name=\"f\"; filename*=utf-8''x", "filename"),
            None
        );
        assert_eq!(
            parameter(
                "form-data; name=\"f\"; filename=\"plain.txt\"; filename*=utf-8''x",
                "filename"
            )
            .and_then(read_value),
            Some("plain.txt".to_string())
        );
    }

    /// Quotes hold a whole file name, in the ways clients write one.
    #[test]
    fn a_file_name_in_quotes_is_read_whole() {
        for (sent, name) in [
            (r#""a;b.txt""#, Some("a;b.txt")),
            (r#""a\"b;c.txt""#, Some(r#"a"b;c.txt"#)),
            (r#""a\";b.txt""#, Some(r#"a";b.txt"#)),
            (r#""a\"""#, Some(r#"a""#)),
            (r#""C:\\dir\\x.txt""#, Some(r"C:\dir\x.txt")),
            // Browsers escape no backslash. One that stands alone shows that.
            (r#""C:\dir\x.txt""#, Some(r"C:\dir\x.txt")),
            (r#""C:\dir\\x.txt""#, Some(r"C:\dir\\x.txt")),
            (r#""dir\""#, Some(r"dir\")),
            (r#""\\dir\""#, Some(r"\\dir\")),
            // A browser's `"`, or a name with `%22` in it: they look the same.
            (r#""a%22b.txt""#, Some("a%22b.txt")),
            // Some clients do not escape a quote.
            (r#""a"b.txt""#, Some(r#"a"b.txt"#)),
            (r#""a"b;c.txt""#, Some(r#"a"b;c.txt"#)),
            (r#""a"b\"c.txt""#, Some(r#"a"b\"c.txt"#)),
            (r#""a"b.txt"; size=1"#, Some(r#"a"b.txt"#)),
            // Behind the name: the name once more, as RFC 5987 writes it, an
            // empty parameter, one without a value, and words that are none.
            (r#""a;b.txt"; filename*=UTF-8''a%3Bb.txt"#, Some("a;b.txt")),
            (r#""a;b.txt";;"#, Some("a;b.txt")),
            (r#""a;b.txt"; x"#, Some("a;b.txt")),
            (r#""a.txt"; b c"#, Some("a.txt")),
            // Without quotes around it, a name ends at the first `;`.
            ("a.txt", Some("a.txt")),
            (r#"a"b.txt ; size="1""#, Some(r#"a"b.txt"#)),
            // No quote ends these. Their part is the file anyway.
            (r#""a.txt"#, None),
            (r#""a"b.txt"#, None),
            (r#"""#, None),
        ] {
            let body = format!(
                "--B\r\n\
                 Content-Disposition: form-data; name=\"upload\"; filename={sent}\r\n\
                 \r\n\
                 x\r\n\
                 --B--\r\n"
            );
            let file = file_of(body.as_bytes(), "multipart/form-data; boundary=B")
                .expect("the part with a `filename`");
            assert_eq!(file.filename.as_deref(), name, "{sent}");
        }
    }

    /// A value in quotes ends at the first quote behind which the header ends
    /// or goes on with a parameter, also when a backslash stands in front of it.
    #[test]
    fn a_value_in_quotes_ends_where_the_next_parameter_begins() {
        for (parameters, name, filename) in [
            // As a browser sends the field `dir\`.
            (r#"name="dir\"; filename="a.txt""#, r"dir\", "a.txt"),
            (r#"name="a\""; filename="b.txt""#, r#"a""#, "b.txt"),
            (r#"name="a;b" ; filename = "c.txt" ; "#, "a;b", "c.txt"),
            // What looks like a parameter in the quotes is a part of the name.
            (
                r#"name="a; filename=b"; filename="c.txt""#,
                "a; filename=b",
                "c.txt",
            ),
            (
                r#"name="a"; filename*=utf-8''x; filename="b.txt";"#,
                "a",
                "b.txt",
            ),
            // Empty parameters, and one without a value.
            (r#"name="a;b";; filename="c.txt" ; ;"#, "a;b", "c.txt"),
            (r#"name="a;b"; x; filename="c.txt"; x"#, "a;b", "c.txt"),
        ] {
            let header = format!("form-data; {parameters}");
            let text = |of| parameter(&header, of).and_then(read_value);
            assert_eq!(text("name").as_deref(), Some(name), "{header}");
            assert_eq!(text("filename").as_deref(), Some(filename), "{header}");
        }
        for behind in ["", ";", "; charset=utf-8", ";; charset=utf-8", "; x; y=z"] {
            let header = format!(r#"multipart/form-data; boundary="a"b;c\"{behind}"#);
            assert_eq!(
                boundary_of(&header),
                Some(Boundary(r#"a"b;c\"#.to_string())),
                "{header}"
            );
        }
    }

    /// A value that no quote ends reaches to the next `;`, as one without
    /// quotes does. It hides no parameter behind it.
    #[test]
    fn a_value_that_no_quote_ends_hides_no_parameter() {
        for parameters in [
            r#"name="a; filename="b.txt""#,
            r#"name="a; filename=b.txt"#,
            r#"name="a"b; filename="b.txt""#,
            r#"name="; x; filename="b.txt"; y="z""#,
        ] {
            let header = format!("form-data; {parameters}");
            let text = |of| parameter(&header, of).and_then(read_value);
            assert_eq!(text("name"), None, "{header}");
            assert_eq!(text("filename").as_deref(), Some("b.txt"), "{header}");
        }
        assert_eq!(
            boundary_of(r#"multipart/form-data; charset="utf-8; boundary="B""#),
            Some(Boundary("B".to_string()))
        );
    }

    /// A header can be as long as the body around it, and full of quotes. The
    /// time to read it follows its length: with a pass over the header for
    /// each quote or parameter, this test would run for hours.
    #[test]
    fn a_header_of_a_megabyte_is_read_in_the_time_its_length_takes() {
        let megabyte_of = |piece: &str| piece.repeat(1024 * 1024 / piece.len());
        for piece in [
            "\"",
            "\"; ",
            "\";;",
            "\"; a",
            "\\\"b;",
            "=\"b;",
            "\" ;=",
            "\"\t\t\t\t",
        ] {
            let value = format!("\"{}b\"", megabyte_of(piece));
            let header = format!("form-data; filename={value}; name=\"file\"");
            let filename = parameter(&header, "filename");
            assert!(filename == Some(&value), "{piece:?}: not the whole value");
            assert_eq!(parameter(&header, "name"), Some("\"file\""), "{piece:?}");
        }
        for piece in [
            "; ",
            "; a",
            ";=",
            "\"; a;",
            "; a=\"\"",
            "; a=\"\";;",
            "; a=\"b",
            "; a=\"b\"c",
            "; a=\";",
            "; a\"b=\"c",
        ] {
            let header = format!("form-data; a=\"{}", megabyte_of(piece));
            assert_eq!(parameter(&header, "filename"), None, "{piece:?}");
        }
    }

    /// Only `--{boundary}` at the start of a line ends a part. Whatever comes
    /// close to it is content, however often it is there.
    #[test]
    fn a_large_file_of_near_boundaries_comes_back_byte_for_byte() {
        let near = b"\r\n--XyZ12\r\n--XyZ12 3\r\n-XyZ123\r\n --XyZ123\n--XyZ123\r--XyZ123\r\n--xyz123\r\n\r\n";
        let content: Vec<u8> = near.iter().copied().cycle().take(1024 * 1024).collect();
        // A preamble, and padding behind the boundary, are legal around it.
        let mut body = b"preamble\r\n--XyZ123 \t\r\n".to_vec();
        body.extend_from_slice(b"Content-Disposition: form-data; filename=\"near.bin\"\r\n\r\n");
        body.extend_from_slice(&content);
        body.extend_from_slice(b"\r\n--XyZ123--\r\n");

        let file = file_of(&body, "multipart/form-data; boundary=XyZ123").expect("file part");
        assert!(file.content == content, "the content came back changed");
    }
}
