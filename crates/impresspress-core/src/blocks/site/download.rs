//! The site as a zip, to keep, to put on a web host, or to open on the owner's
//! page of another site.
//!
//! | Entry | Without messages | With messages |
//! |---|---|---|
//! | the pages | at their own paths | in the folder `site/` |
//! | [`READ_ME`] | unless the site has one | always |
//! | [`ABOUT`] | always | always |
//! | [`MESSAGES`] | no | yes |
//!
//! Messages are personal, and whoever uploads a folder to a web host uploads
//! all of it. So the pages are in a folder of their own beside them.
//!
//! `ui/assets/unzip.js` reads it.

use serde::{Deserialize, Serialize};
use serde_json::json;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::{
    messages::{self, Kept},
    owner::{json_body, refused},
    store, versions,
};
use crate::{http::ResponseBuilder, site_address, zip::ZipWriter};

const READ_ME: &str = "README.txt";
/// No site can hold a file with this ending, nor with that of [`MESSAGES`].
const ABOUT: &str = "impresspress-site.json";
const MESSAGES: &str = "messages.json";
const PAGES_BESIDE_MESSAGES: &str = "site/";

/// What [`ABOUT`] says.
#[derive(Serialize)]
struct About {
    /// The form of the zip.
    format: u32,
    /// The folder of the pages, with a `/` at its end, or empty.
    pages: &'static str,
    /// Whether [`READ_ME`] is ours, and so no file of the site.
    readme: bool,
    /// Where the site is, when that is known.
    address: Option<String>,
    version: i64,
    published_at: String,
}

#[derive(Serialize)]
struct Messages {
    messages: Vec<Kept>,
}

/// What `POST /b/site/download` takes.
#[derive(Deserialize)]
struct Wanted {
    /// Whether the messages shall be in it too.
    messages: bool,
}

/// `POST /b/site/download`.
pub(super) async fn download(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let wanted: Wanted = match json_body(msg, input).await {
        Ok(wanted) => wanted,
        Err(refused) => return Ok(refused),
    };
    let Some(live) = versions::live(ctx).await? else {
        return Ok(refused(404, "nothing_online"));
    };
    let messages = match wanted.messages {
        true => Some(messages::all(ctx, msg).await?),
        false => None,
    };
    let folder = messages.as_ref().map_or("", |_| PAGES_BESIDE_MESSAGES);
    // As Windows and a Mac tell names apart when the zip is unpacked.
    let has_a_read_me = live.files.iter().any(|file| {
        let top = file.path.split('/').next();
        top.is_some_and(|name| name.eq_ignore_ascii_case(READ_ME))
    });
    let about = About {
        format: 1,
        pages: folder,
        readme: messages.is_some() || !has_a_read_me,
        address: site_address::described_at(ctx, msg).await?,
        version: live.number,
        published_at: live.published_at,
    };

    let mut zip = ZipWriter::new();
    if about.readme {
        zip.add(READ_ME, read_me(messages.is_some()).as_bytes())
            .map_err(not_packed)?;
    }
    zip.add(ABOUT, &as_json(&about)?).map_err(not_packed)?;
    if let Some(messages) = messages {
        zip.add(MESSAGES, &as_json(&Messages { messages })?)
            .map_err(not_packed)?;
    }
    for file in &live.files {
        match store::get(ctx, &file.sha256).await {
            Ok(bytes) => zip
                .add(&format!("{folder}{}", file.path), &bytes)
                .map_err(not_packed)?,
            Err(e) => {
                tracing::error!(
                    path = %file.path, sha256 = %file.sha256, error = %e,
                    "site: a file for the download was not read"
                );
                let answer = json!({ "error": "unreadable", "path": file.path });
                return Ok(ResponseBuilder::new().status(503).json(&answer));
            }
        }
    }
    Ok(ResponseBuilder::new()
        .set_header("Content-Disposition", "attachment; filename=\"site.zip\"")
        .set_header("X-Content-Type-Options", "nosniff")
        .body(zip.finish(), "application/zip"))
}

fn read_me(with_messages: bool) -> String {
    let (pages, messages) = if with_messages {
        (
            "the files in the folder \"site\", and nothing else from here",
            include_str!("templates/readme-messages.txt"),
        )
    } else {
        ("all files of this folder", "")
    };
    include_str!("templates/readme.txt").replace("{pages}", pages) + messages
}

fn as_json(content: &impl Serialize) -> Result<Vec<u8>, WaferError> {
    serde_json::to_vec_pretty(content).map_err(not_packed)
}

fn not_packed(e: impl std::fmt::Display) -> WaferError {
    WaferError::new(
        ErrorCode::Internal,
        format!("the site was not packed into a zip: {e}"),
    )
}
