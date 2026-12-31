//! The rules of a site of pages: what it is made of, how much of it, and what
//! its pages may load, run and send.
//!
//! A site of pages is one that can go online with ImpressPress behind it and
//! no program of its own: pages, styles, pictures, fonts and documents.
//!
//! The rules are about the site and not about where its files are, so they
//! are stated once here, and every target compiles this module. A sandbox
//! that offers pages only (`blocks::dev::Offer`) holds what is written into
//! it to them, and the sentences here are the ones it refuses with.
//!
//! [`refusals`] holds a whole site to all of them. What a part of a path may
//! be ([`check_segment`]) is the same for every file a sandbox keeps.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use icu_normalizer::ComposingNormalizerBorrowed;
use serde::Serialize;
use wafer_block::http_codec::canonical_path;

use crate::util::url_path_encode;

/// How much a site of pages holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Limits {
    /// Most files.
    pub max_files: usize,
    /// Most bytes the files hold together.
    pub max_site_bytes: u64,
    /// Most bytes one file holds.
    pub max_file_bytes: usize,
}

impl Limits {
    /// What holds where nothing else is said.
    pub const STANDARD: Self = Self {
        max_files: 100,
        max_site_bytes: 10 * 1024 * 1024,
        max_file_bytes: 512 * 1024,
    };
}

/// What a site of pages is made of, by file extension, in lower case.
///
/// The extension decides because it also decides what a file is served as
/// (`wafer_core::mime`): a script under another name is not served as one.
pub const EXTENSIONS: &[&str] = &[
    "html", "htm", "css", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff",
    "woff2", "txt", "xml", "pdf",
];

/// The script of the contact form (`impresspress/contact`), the one script of
/// ours that belongs in a page of the site.
pub const CONTACT_FORM_SCRIPT: &str = "/b/contact/form.js";

/// Where the contact form sends a message.
pub const CONTACT_FORM_MESSAGES: &str = "/b/contact/api/messages";

/// The content policy of a site of pages, for a request made to `host`.
///
/// A page gets its styles, pictures, fonts, sound and video from the site's
/// own address. It runs the contact form's script and sends the form's
/// message. What serves the site can need more than that: `more_scripts` are
/// paths of scripts a page may run besides, `more_sends` are paths it may send
/// to. It runs no other script, and no form of its own is sent.
///
/// It does not keep a visitor on the site: a page can lead to any other.
///
/// The policy belongs on every answer of the site and not on its pages alone.
/// A drawing or an XML file opened at its own address is a document as well,
/// and can hold a script.
///
/// `host` is the `Host` of the request. A policy can name a host only as a
/// name or four numbers, perhaps with a port. For any other the page runs no
/// script and sends nothing, and `host` is not repeated.
pub fn content_security_policy(host: &str, more_scripts: &[&str], more_sends: &[&str]) -> String {
    let at_host = |paths: &[&str]| {
        if can_be_named(host) {
            let sources: Vec<String> = paths.iter().map(|path| format!("{host}{path}")).collect();
            sources.join(" ")
        } else {
            "'none'".to_string()
        }
    };
    let scripts = at_host(&[&[CONTACT_FORM_SCRIPT], more_scripts].concat());
    let sends = at_host(&[&[CONTACT_FORM_MESSAGES], more_sends].concat());
    [
        "default-src 'none'",
        &format!("script-src {scripts}"),
        "style-src 'self' 'unsafe-inline'",
        "img-src 'self' data:",
        "font-src 'self'",
        "media-src 'self'",
        &format!("connect-src {sends}"),
        "manifest-src 'self'",
        "form-action 'none'",
        "base-uri 'self'",
        "frame-ancestors 'self'",
    ]
    .join("; ")
}

/// Whether `host` is letters, digits, dots and hyphens, and perhaps a port.
fn can_be_named(host: &str) -> bool {
    let (name, port) = host.split_once(':').unwrap_or((host, "80"));
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    !name.is_empty()
        && name.chars().all(is_name)
        && !port.is_empty()
        && port.chars().all(|c| c.is_ascii_digit())
}

/// Whether a site of pages can hold the file at `site_path`: whether its name
/// ends in one of [`EXTENSIONS`], in any case.
///
/// `Err` is the sentence to answer with. It names the file as `site_path`
/// does.
pub fn admits(site_path: &str) -> Result<(), String> {
    let extension = Path::new(site_path).extension().and_then(|e| e.to_str());
    if extension.is_some_and(|e| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(e))) {
        return Ok(());
    }
    Err(format!(
        "A site of pages is made of pages, styles, pictures, fonts and PDF files. {site_path} is \
         not one of those."
    ))
}

/// What refuses a change after which the site would have more files than
/// [`Limits::max_files`]. It says the rule and no number of the site's:
/// several files can come at once, and a site can have come with more.
pub fn too_many_files(limits: &Limits) -> String {
    format!("A site holds at most {} files.", limits.max_files)
}

/// What refuses a change, of one file or of several, after which the site
/// would hold `would_be` bytes, more than [`Limits::max_site_bytes`].
pub fn too_large(limits: &Limits, would_be: u64) -> String {
    format!(
        "With this change the site would hold {would_be} bytes. The limit is {} MB.",
        limits.max_site_bytes / (1024 * 1024)
    )
}

/// What refuses the file at `path`, which has `size` bytes, more than
/// [`Limits::max_file_bytes`].
pub fn file_too_large(limits: &Limits, path: &str, size: u64) -> String {
    format!(
        "{path} has {size} bytes. A file can have at most {} KB.",
        limits.max_file_bytes / 1024
    )
}

/// Longest a single `/`-separated path segment may be, in bytes.
pub const MAX_SEGMENT_BYTES: usize = 255;

/// Longest a whole path may be, in bytes.
pub const MAX_PATH_BYTES: usize = 1024;

/// Suffix the browser storage backend reserves for a file's metadata sidecar.
///
/// **Mirrored in `crates/impresspress-browser/js/bridge.js` as `META_SUFFIX`**
/// (used by `metaName` / `isMetaName`, and refused by `splitKey`). OPFS stores
/// no content type of its own, so the browser backend writes one beside every
/// blob under `<leaf>.__meta__` and hides those names from `list`. A storage
/// key that ends in it would name somebody's sidecar, so `splitKey` throws —
/// and that throw arrives *after* `workspace.json` has been saved, which is
/// why the suffix is refused here instead (see [`check_segment`]).
pub const META_SUFFIX: &str = ".__meta__";

/// How many characters a refusal shows of a name it does not take.
const MAX_SHOWN_CHARS: usize = 100;

/// `name` as a refusal shows it: whole up to [`MAX_SHOWN_CHARS`], and the
/// beginning of a longer one. A name that is refused can have any length.
fn shown(name: &str) -> String {
    match name.char_indices().nth(MAX_SHOWN_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", &name[..end]),
        None => name.to_string(),
    }
}

/// Why a path is no path of a file in a site. The `Display` text is what the
/// refusal carries, so it has to name the offending part rather than merely
/// restate the rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// The path exceeded [`MAX_PATH_BYTES`].
    TooLong,
    /// A `/`-separated segment was empty, relative (`.` / `..`), too long, or
    /// carried a backslash or a control character.
    BadSegment(String),
    /// A `/`-separated segment ended in [`META_SUFFIX`], which the browser
    /// storage backend reserves for its own metadata sidecars.
    MetadataSidecar(String),
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong => write!(f, "path must be at most {MAX_PATH_BYTES} bytes"),
            Self::BadSegment(segment) => write!(
                f,
                "path segment {:?} is not allowed: every segment must be non-empty, \
                 at most {MAX_SEGMENT_BYTES} bytes, and free of `.`, `..`, `\\` and control \
                 characters",
                shown(segment)
            ),
            Self::MetadataSidecar(segment) => write!(
                f,
                "path segment {:?} is not allowed: {META_SUFFIX:?} is reserved for the \
                 storage backend's own metadata sidecars; rename the file",
                shown(segment)
            ),
        }
    }
}

/// Whether `path` can name a file: its length, and [`check_segment`] for each
/// of its parts. A path that starts or ends with a `/` has an empty part.
pub fn check_path(path: &str) -> Result<(), PathError> {
    if path.len() > MAX_PATH_BYTES {
        return Err(PathError::TooLong);
    }
    path.split('/').try_for_each(check_segment)
}

/// Whether `segment` can be a part of a path, between two `/`.
///
/// The rules are deliberately narrow *and* deliberately not narrower: a space
/// is a legitimate character inside a segment (`site/my page.html` is a real
/// page a user may create), so only the shapes that break `/`-splitting or
/// escape the site are refused — an empty, `.` or `..` segment, a
/// backslash (which some filesystems and every Windows client treat as a
/// separator), and control characters.
///
/// # The metadata sidecar
///
/// [`META_SUFFIX`] is refused on **every** segment, not merely the last one
/// `bridge.js::splitKey` checks: a *directory* named `page.html.__meta__`
/// lands in the same OPFS directory as the sidecar of a sibling file named
/// `page.html`, so the two would fight over one name.
pub fn check_segment(segment: &str) -> Result<(), PathError> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.len() > MAX_SEGMENT_BYTES
        || segment.contains('\\')
        || segment.chars().any(char::is_control)
    {
        return Err(PathError::BadSegment(segment.to_string()));
    }
    if segment.ends_with(META_SUFFIX) {
        return Err(PathError::MetadataSidecar(segment.to_string()));
    }
    Ok(())
}

/// Whether the file at `path`, which [`check_path`] takes, is served at an
/// address. What serves the site says so itself. Of the paths that can name a
/// file it leaves out those with a dotfile's name in them, `.well-known`
/// excepted.
fn has_an_address(path: &str) -> bool {
    let segments: Vec<String> = path.split('/').map(url_path_encode).collect();
    let address = canonical_path(&format!("/{}", segments.join("/")));
    wafer_block_web::file_names(&address, "index.html").is_some()
}

/// `path` with each letter in the one form that has the fewest characters. Two
/// that look the same can be stored in different ones: a file that was named
/// on a computer from Apple often has its accents as characters of their own,
/// and a link that was typed does not.
pub fn composed(path: &str) -> Cow<'_, str> {
    const NFC: ComposingNormalizerBorrowed<'_> = ComposingNormalizerBorrowed::new_nfc();
    NFC.normalize(path)
}

/// The same for all paths that a folder on Windows or a Mac takes for one.
fn as_folders_tell(path: &str) -> String {
    composed(&composed(path).to_lowercase()).into_owned()
}

/// Whether a folder on Windows can hold something called `segment`.
fn windows_holds(segment: &str) -> bool {
    let word = segment.split('.').next().unwrap_or_default().trim_end();
    let word = word.to_ascii_lowercase();
    let is_numbered = |port| {
        let number = word.strip_prefix(port).unwrap_or_default();
        matches!(number.as_bytes(), [b'1'..=b'9'])
    };
    !segment.contains(['<', '>', ':', '"', '|', '?', '*'])
        && !segment.ends_with(['.', ' '])
        && !matches!(word.as_str(), "con" | "prn" | "aux" | "nul")
        && !is_numbered("com")
        && !is_numbered("lpt")
}

/// Every rule for a whole site: a sentence for each reason why `files`, each a
/// path without a leading `/` and a size in bytes, cannot go online as one.
/// Empty when they can. Too many files is the only sentence then, so that a
/// list of any length is answered at once.
///
/// A path that is no path in a site gets that one sentence and is not looked
/// at any further.
pub fn refusals<'a>(
    limits: &Limits,
    files: impl IntoIterator<Item = (&'a str, u64)>,
) -> Vec<String> {
    let files: Vec<_> = files.into_iter().collect();
    if files.len() > limits.max_files {
        return vec![too_many_files(limits)];
    }
    let mut refused = Vec::new();
    if files.is_empty() {
        refused.push("A site has at least one file.".to_string());
    }
    let mut bytes = 0_u64;
    let mut times: BTreeMap<&str, usize> = BTreeMap::new();
    for (path, size) in files {
        bytes = bytes.saturating_add(size);
        if let Err(error) = check_path(path) {
            refused.push(format!("{:?}: {error}", shown(path)));
            continue;
        }
        *times.entry(path).or_default() += 1;
        refused.extend(admits(path).err());
        if path.starts_with("b/") {
            refused.push(format!(
                "{path} cannot be opened on a site: addresses that begin with /b/ belong to \
                 ImpressPress."
            ));
        }
        if !has_an_address(path) {
            refused.push(format!(
                "{path} cannot be opened on a site: a name in it begins with a dot."
            ));
        }
        if !path.split('/').all(windows_holds) {
            refused.push(format!(
                "{path} cannot be kept on a computer with Windows: a name there has none of \
                 < > : \" | ? *, does not end with a dot or a space, and is not a word such as con \
                 or nul."
            ));
        }
        if usize::try_from(size).map_or(true, |size| size > limits.max_file_bytes) {
            refused.push(file_too_large(limits, path, size));
        }
    }

    // The site can be downloaded into a folder, and has to fit in there.
    let mut in_a_folder: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (path, times) in &times {
        if *times > 1 {
            refused.push(format!("{path} is there more than once."));
        }
        let same = in_a_folder.entry(as_folders_tell(path)).or_default();
        same.push(path);
    }
    for paths in in_a_folder.values().filter(|paths| paths.len() > 1) {
        refused.push(format!(
            "{} differ only in capital letters or in how an accent is stored, and many computers \
             cannot keep them in one folder.",
            paths.join(" and ")
        ));
    }
    let folders: BTreeSet<&str> = in_a_folder
        .keys()
        .flat_map(|path| path.match_indices('/').map(|(end, _)| &path[..end]))
        .collect();
    for (path, named) in &in_a_folder {
        if folders.contains(path.as_str()) {
            refused.push(format!("{} is a file and a folder at once.", named[0]));
        }
    }

    if bytes > limits.max_site_bytes {
        refused.push(too_large(limits, bytes));
    }
    refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_admitted_by_its_extension_in_any_case() {
        for extension in EXTENSIONS {
            assert_eq!(*extension, extension.to_ascii_lowercase());
            for name in [
                format!("site/a.{extension}"),
                format!("site/a.b/A.{}", extension.to_uppercase()),
            ] {
                assert_eq!(admits(&name), Ok(()), "{name}");
                // The type it is served as is read from the same extension.
                let served = wafer_core::mime::mime_for_ext(Path::new(&name));
                assert_ne!(served, wafer_core::mime::UNKNOWN, "{name}");
                assert!(!served.contains("javascript"), "{name}: {served}");
            }
        }
        for name in [
            "site/app.js",
            "site/html",
            "site/.html",
            "site/trailing.",
            "site/index.html.js",
            "site/pages.html/run",
            "site/a.html ",
            "",
        ] {
            assert!(admits(name).is_err(), "{name:?}");
        }
    }

    /// What the policy for `host` says about `directive`, with one more script
    /// and one more address to send to.
    fn said(host: &str, directive: &str) -> String {
        content_security_policy(host, &["/b/x.js"], &["/b/x"])
            .split("; ")
            .find_map(|part| part.strip_prefix(directive)?.strip_prefix(' '))
            .expect("the directive")
            .to_string()
    }

    #[test]
    fn a_page_runs_and_sends_what_is_named_by_its_full_address() {
        for host in [
            "bakery.example",
            "localhost:8788",
            "127.0.0.1:8788",
            "A-1.b",
        ] {
            assert_eq!(
                said(host, "script-src"),
                format!("{host}/b/contact/form.js {host}/b/x.js")
            );
            assert_eq!(
                said(host, "connect-src"),
                format!("{host}/b/contact/api/messages {host}/b/x")
            );
            let alone = content_security_policy(host, &[], &[]);
            assert!(alone.contains(&format!("; script-src {host}/b/contact/form.js; ")));
            assert!(alone.contains(&format!("; connect-src {host}/b/contact/api/messages; ")));
        }
    }

    /// Everything but a name and a port means something in a policy, or ends
    /// it, or ends the header.
    #[test]
    fn a_host_that_is_more_than_a_name_and_a_port_is_not_repeated() {
        let policy = |host| content_security_policy(host, &["/b/x.js"], &["/b/x"]);
        assert_eq!(said("", "script-src"), "'none'");
        assert_eq!(said("", "connect-src"), "'none'");
        for host in [
            "bakery.example ",
            "bakery.example *",
            "bakery.example;script-src *",
            "bakery.example,elsewhere.example",
            "bakery.example\r\nSet-Cookie: a=b",
            "bakery.example/b",
            "https://bakery.example",
            "somebody@bakery.example",
            "bakery.example:",
            "bakery.example:*",
            "bakery.example:80:80",
            ":8788",
            "[::1]:8788",
            "*",
            "*.example",
            "'self'",
            "b\u{fc}cher.example",
        ] {
            assert_eq!(policy(host), policy(""), "{host:?}");
        }
    }

    /// A site of `count` empty pages.
    fn pages(count: usize) -> Vec<(String, u64)> {
        (0..count).map(|n| (format!("{n}.html"), 0)).collect()
    }

    fn refused(limits: &Limits, files: &[(String, u64)]) -> Vec<String> {
        refusals(limits, files.iter().map(|(path, size)| (&**path, *size)))
    }

    #[test]
    fn the_limits_are_the_ones_passed_in() {
        const MIB: u64 = 1024 * 1024;
        let larger = Limits {
            max_files: 101,
            max_site_bytes: 20 * MIB,
            max_file_bytes: 1024 * 1024,
        };
        // Twenty files of 512 KiB are 10 MiB.
        let full: Vec<(String, u64)> = (0..20).map(|n| (format!("{n}.png"), MIB / 2)).collect();
        let one_byte_more = [full.clone(), vec![("a.txt".to_string(), 1)]].concat();
        let large = |size| vec![("a.pdf".to_string(), size)];

        for at_the_limit in [pages(100), full, large(MIB / 2)] {
            assert_eq!(
                refused(&Limits::STANDARD, &at_the_limit),
                Vec::<String>::new()
            );
        }
        for (files, sentence) in [
            (pages(101), "A site holds at most 100 files."),
            (
                one_byte_more,
                "With this change the site would hold 10485761 bytes. The limit is 10 MB.",
            ),
            (
                large(MIB / 2 + 1),
                "a.pdf has 524289 bytes. A file can have at most 512 KB.",
            ),
        ] {
            assert_eq!(refused(&Limits::STANDARD, &files), [sentence]);
            assert_eq!(refused(&larger, &files), Vec::<String>::new());
        }
        assert_eq!(
            refused(&larger, &pages(102)),
            ["A site holds at most 101 files."]
        );
        assert_eq!(
            refused(&larger, &large(MIB + 1)),
            ["a.pdf has 1048577 bytes. A file can have at most 1024 KB."]
        );
    }

    #[test]
    fn a_site_without_a_file_is_refused() {
        assert_eq!(
            refused(&Limits::STANDARD, &[]),
            ["A site has at least one file."]
        );
    }

    #[test]
    fn every_reason_is_named_not_the_first_alone() {
        let files = [("app.js", 1), ("large.png", 600_000), ("b/x.html", 1)];
        assert_eq!(
            refusals(&Limits::STANDARD, files),
            [
                "A site of pages is made of pages, styles, pictures, fonts and PDF files. app.js \
                 is not one of those.",
                "large.png has 600000 bytes. A file can have at most 512 KB.",
                "b/x.html cannot be opened on a site: addresses that begin with /b/ belong to \
                 ImpressPress.",
            ]
        );
        // Only the first folder of a path is where ours are.
        let others = [("b.html", 1), ("a/b/x.html", 1), ("bb/x.html", 1)];
        assert_eq!(refusals(&Limits::STANDARD, others), Vec::<String>::new());
    }

    #[test]
    fn a_file_with_a_name_that_begins_with_a_dot_is_refused() {
        for path in [".hidden.html", ".git/x.txt", "a/.b/c.css"] {
            assert_eq!(
                refusals(&Limits::STANDARD, [(path, 1)]),
                [format!(
                    "{path} cannot be opened on a site: a name in it begins with a dot."
                )]
            );
        }
        // One folder has such a name and is served, and a dot elsewhere in a
        // name, or an escape for one, is a character like any other.
        for path in [
            ".well-known/security.txt",
            "a.b/c.d.css",
            "%2Ehidden.html",
            "100%.html",
            "caf\u{e9} #1!.html",
        ] {
            assert_eq!(
                refusals(&Limits::STANDARD, [(path, 1)]),
                Vec::<String>::new(),
                "{path}"
            );
        }
        // The kinds of files there are hold for that folder too.
        let kind = refusals(&Limits::STANDARD, [(".well-known/agent.json", 1)]);
        assert_eq!(kind, [admits(".well-known/agent.json").unwrap_err()]);
    }

    #[test]
    fn the_same_path_twice_and_a_file_that_is_also_a_folder_are_refused() {
        let refused = |paths: &[&'static str]| {
            refusals(&Limits::STANDARD, paths.iter().map(|path| (*path, 1)))
        };
        assert_eq!(
            refused(&["a.html", "a.html", "a.html"]),
            ["a.html is there more than once."]
        );
        for files in [
            &["a.html", "a.html/b.css"][..],
            &["a.html/b.css", "a.html/c/d.css", "a.html"],
        ] {
            assert_eq!(refused(files), ["a.html is a file and a folder at once."]);
        }
        assert_eq!(refused(&["a.html", "a.html.css"]), Vec::<String>::new());
    }

    /// So that the folder of a download holds every file of the site.
    #[test]
    fn two_names_that_many_folders_hold_as_one_are_refused() {
        let refused = |paths: &[&'static str]| {
            refusals(&Limits::STANDARD, paths.iter().map(|path| (*path, 1)))
        };
        for (paths, both) in [
            (&["a.html", "A.html"][..], "A.html and a.html"),
            (&["a/x.css", "b.css", "A/X.css"], "A/X.css and a/x.css"),
            // As one letter, and as an e with an accent after it.
            (
                &["caf\u{e9}.html", "cafe\u{301}.html"],
                "cafe\u{301}.html and caf\u{e9}.html",
            ),
            (
                &["CAFE\u{301}.html", "caf\u{e9}.html"],
                "CAFE\u{301}.html and caf\u{e9}.html",
            ),
            (&["a.htm", "A.htm", "a.HTM"], "A.htm and a.HTM and a.htm"),
        ] {
            assert_eq!(
                refused(paths),
                [format!(
                    "{both} differ only in capital letters or in how an accent is stored, and \
                     many computers cannot keep them in one folder."
                )]
            );
        }
        assert_eq!(
            refused(&["a.html", "A.html/b.css"]),
            ["a.html is a file and a folder at once."]
        );
        for fine in [
            &["a/x.css", "A/y.css"][..],
            &["cafe.html", "caf\u{e9}.html"],
            &["\u{e9}.html", "\u{e8}.html"],
        ] {
            assert_eq!(refused(fine), Vec::<String>::new());
        }
    }

    #[test]
    fn a_name_that_no_folder_on_windows_holds_is_refused() {
        for path in [
            "what?.html",
            "a:b.html",
            "a*.html",
            "<a>.html",
            "a|b/c.html",
            "\"a\".html",
            "a./b.html",
            "a /b.html",
            "con.html",
            "a/Aux/b.html",
            "LPT1.old.html",
            "nul .html",
        ] {
            assert_eq!(
                refusals(&Limits::STANDARD, [(path, 1)]),
                [format!(
                    "{path} cannot be kept on a computer with Windows: a name there has none of \
                     < > : \" | ? *, does not end with a dot or a space, and is not a word such as \
                     con or nul."
                )]
            );
        }
        for path in [
            "contact.html",
            "com.html",
            "com10.html",
            "a con.html",
            "a.con.html",
        ] {
            assert_eq!(
                refusals(&Limits::STANDARD, [(path, 1)]),
                Vec::<String>::new(),
                "{path}"
            );
        }
    }

    #[test]
    fn a_path_out_of_the_site_is_refused() {
        for path in [
            "",
            "../x.html",
            "a/../x.html",
            "/x.html",
            "a//b.html",
            "a\\b.html",
            "a\u{0}.html",
            "a\n.html",
            "a.html.__meta__/b.html",
            &format!("{}.html", "a".repeat(MAX_SEGMENT_BYTES)),
        ] {
            let refused = refusals(&Limits::STANDARD, [(path, 1)]);
            assert!(!refused.is_empty(), "{path:?}");
            // What it says is one line, whatever is in the path.
            assert!(!refused.concat().contains(char::is_control), "{path:?}");
        }
        let fine = [("a b/\u{e9}.html", 1), ("a..b.html", 1)];
        assert_eq!(refusals(&Limits::STANDARD, fine), Vec::<String>::new());
    }

    #[test]
    fn a_path_that_is_too_long_is_refused_for_its_length() {
        let path = |bytes: usize| {
            let name = "b.html";
            let folders = "a/".repeat((bytes - name.len()) / 2);
            format!("{folders}{name}")
        };
        let longest = path(MAX_PATH_BYTES);
        assert_eq!(longest.len(), MAX_PATH_BYTES);
        assert_eq!(
            refusals(&Limits::STANDARD, [(longest.as_str(), 1)]),
            Vec::<String>::new()
        );
        let longer = path(MAX_PATH_BYTES + 2);
        assert_eq!(
            refusals(&Limits::STANDARD, [(longer.as_str(), 1)]),
            [format!(
                "\"{}\u{2026}\": path must be at most 1024 bytes",
                "a/".repeat(MAX_SHOWN_CHARS / 2)
            )]
        );
    }

    #[test]
    fn a_refusal_shows_the_beginning_of_a_long_name() {
        // Two bytes a character: the cut is between two of them.
        let whole = "\u{e9}".repeat(MAX_SHOWN_CHARS);
        let cut = format!("{whole}\u{2026}");
        assert_eq!(shown(&whole), whole);
        assert_eq!(shown(&format!("{whole}\u{e9}")), cut);

        let segment = "\u{e9}".repeat(100_000);
        let sidecar = format!("{segment}{META_SUFFIX}");
        for error in [
            PathError::BadSegment(segment.clone()),
            PathError::MetadataSidecar(sidecar),
        ] {
            let text = error.to_string();
            assert!(
                text.starts_with(&format!("path segment {cut:?} is not allowed: ")),
                "{text}"
            );
        }
        assert_eq!(
            refusals(&Limits::STANDARD, [(segment.as_str(), 1)]),
            [format!("{cut:?}: path must be at most 1024 bytes")]
        );
    }
}
