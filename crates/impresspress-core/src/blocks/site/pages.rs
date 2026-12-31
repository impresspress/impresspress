//! What a visitor of the site gets: a file of the live version, or 404.
//!
//! The live version is read for every request, so nobody is shown one that is
//! not live any more. Which files it has is in that row: the store is asked
//! only for a file that is there, and an address without one is answered the
//! same whether or not there is a store.

use std::path::Path;

use maud::html;
use wafer_run::{context::Context, Message, OutputStream};

use super::{
    store,
    versions::{self, FileEntry, Version},
    with_headers,
};
use crate::{
    http::{conditional, ResponseBuilder},
    pages_site::{self, composed},
    ui::templates,
};

/// A browser keeps a file and asks each time whether it is still the one.
const KEEP_AND_ASK: &str = "no-cache";

/// The file of a site that is shown where there is no other.
const NOT_FOUND_PAGE: &str = "404.html";

/// The answer to `msg`. Every one has the policy of a site of pages.
pub(super) async fn answer(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let policy = pages_site::content_security_policy(msg.header("host"), &[], &[]);
    let headers = [
        ("Content-Security-Policy", policy.as_str()),
        ("X-Content-Type-Options", "nosniff"),
    ];
    with_headers(without_headers(ctx, msg).await, &headers).await
}

async fn without_headers(ctx: &dyn Context, msg: &Message) -> OutputStream {
    let live = match versions::live(ctx).await {
        Ok(Some(live)) => live,
        Ok(None) => return plain(404, "This site has no pages yet.", false),
        Err(e) => {
            tracing::error!(error = %e, "site: the live version was not read");
            return unavailable();
        }
    };
    let file = wafer_block_web::file_names(msg.path(), "index.html")
        .and_then(|names| names.iter().find_map(|name| file_of(&live, name)));
    let Some(file) = file else {
        return not_found(ctx, &live).await;
    };
    if msg.action() != "retrieve" {
        return ResponseBuilder::new()
            .status(405)
            .set_header("Allow", "GET, HEAD")
            .empty();
    }
    let etag = format!("\"{}\"", file.sha256);
    if let Some(kept) = conditional::not_modified(msg, &etag, KEEP_AND_ASK) {
        return kept;
    }
    match content(ctx, file).await {
        Some(bytes) => ResponseBuilder::new()
            .set_header("Cache-Control", KEEP_AND_ASK)
            .set_header("ETag", &etag)
            .body(bytes, type_of(file)),
        None => unavailable(),
    }
}

/// The file at `path`, or the one whose name has the same letters in another
/// form of Unicode. No version that is published has two of those
/// ([`pages_site::refusals`]).
fn file_of<'a>(version: &'a Version, path: &str) -> Option<&'a FileEntry> {
    let mut files = version.files.iter();
    let exact = files.clone().find(|file| file.path == path);
    if exact.is_some() || path.is_ascii() {
        return exact;
    }
    let path = composed(path);
    files.find(|file| !file.path.is_ascii() && composed(&file.path) == path)
}

fn type_of(file: &FileEntry) -> &'static str {
    wafer_core::mime::mime_for_ext(Path::new(&file.path))
}

/// The content of `file`, or `None` and a line in the log.
async fn content(ctx: &dyn Context, file: &FileEntry) -> Option<Vec<u8>> {
    store::get(ctx, &file.sha256)
        .await
        .map_err(|e| {
            tracing::error!(
                path = %file.path, sha256 = %file.sha256, error = %e,
                "site: a file of the live version was not read"
            );
        })
        .ok()
}

/// 404, with the site's own page for it when it has one that can be read.
async fn not_found(ctx: &dyn Context, live: &Version) -> OutputStream {
    if let Some(file) = file_of(live, NOT_FOUND_PAGE) {
        if let Some(bytes) = content(ctx, file).await {
            return ResponseBuilder::new()
                .status(404)
                .set_header("Cache-Control", "no-store")
                .body(bytes, type_of(file));
        }
    }
    plain(404, "There is no page at this address.", true)
}

/// 503: the page is there and cannot be read now.
fn unavailable() -> OutputStream {
    plain(
        503,
        "This page cannot be shown right now. Please try again in a minute.",
        false,
    )
}

/// A page of ours, with one sentence and perhaps a link to the start page.
fn plain(status: u16, sentence: &str, with_link: bool) -> OutputStream {
    let page = templates::plain_page(
        sentence,
        html! { @if with_link { p { a href="/" { "Go to the start page" } } } },
    );
    ResponseBuilder::new()
        .status(status)
        .set_header("Cache-Control", "no-store")
        .body(page.into_string().into_bytes(), "text/html; charset=utf-8")
}
