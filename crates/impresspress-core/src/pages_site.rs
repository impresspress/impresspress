//! The rules of a site of pages: what it is made of, and how much of it.
//!
//! A site of pages is one that can go online with ImpressPress behind it and
//! no program of its own: pages, styles, pictures, fonts and documents.
//!
//! The rules are about the site and not about where its files are, so they
//! are stated once here, and every target compiles this module. A sandbox
//! that offers pages only (`blocks::dev::Offer`) holds what is written into
//! it to them, and the sentences here are the ones it refuses with.

use std::path::Path;

/// Most files a site of pages holds.
pub const MAX_FILES: usize = 100;

/// Most bytes the files of a site of pages hold together.
pub const MAX_SITE_BYTES: u64 = 10 * 1024 * 1024;

/// Most bytes one file of a site of pages holds.
pub const MAX_FILE_BYTES: usize = 512 * 1024;

/// What a site of pages is made of, by file extension, in lower case.
///
/// The extension decides because it also decides what a file is served as
/// (`wafer_core::mime`): a script under another name is not served as one.
pub const EXTENSIONS: &[&str] = &[
    "html", "htm", "css", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff",
    "woff2", "txt", "xml", "pdf",
];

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
        "This sandbox keeps what can go online as a site of pages: pages, styles, pictures, \
         fonts and PDF files. `{site_path}` is not one of those."
    ))
}

/// What refuses a change after which the site would have more files than
/// [`MAX_FILES`]. It says the rule and no number of the site's: several files
/// can come at once, and a site can have come with more.
pub fn too_many_files() -> String {
    format!("A site holds at most {MAX_FILES} files here.")
}

/// What refuses a change, of one file or of several, after which the site
/// would hold `would_be` bytes, more than [`MAX_SITE_BYTES`].
pub fn too_large(would_be: u64) -> String {
    format!(
        "With this change the site would hold {would_be} bytes. The limit here is {} MB, which is \
         what can go online.",
        MAX_SITE_BYTES / (1024 * 1024)
    )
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
}
