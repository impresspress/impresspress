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
}
