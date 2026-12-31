//! What a zip of a site says about itself: the same whether the site is online
//! or still where it is built. `ui/assets/unzip.js` reads it.

use serde::Serialize;

/// Where a zip says how to go on with it, in words.
pub const READ_ME: &str = "README.txt";

/// Where [`About`] is. No site can hold a file with this ending.
pub const ABOUT_PATH: &str = "impresspress-site.json";

/// What [`ABOUT_PATH`] holds.
#[derive(Serialize)]
pub struct About<'a> {
    /// The form of the zip.
    pub format: u32,
    /// The folder of the pages, with a `/` at its end, or empty.
    pub pages: &'a str,
    /// Whether [`READ_ME`] is ours, and so no file of the site.
    pub readme: bool,
    /// Where the site is, when that is known.
    pub address: Option<String>,
    /// The version that was online, or `None` when the pages were not.
    pub version: Option<i64>,
    pub published_at: Option<String>,
}

/// Whether a site with files at `paths` has something named [`READ_ME`] at its
/// top, as Windows and a Mac tell names apart when the zip is unpacked.
pub fn has_a_read_me<'a>(mut paths: impl Iterator<Item = &'a str>) -> bool {
    paths.any(|path| {
        let top = path.split('/').next();
        top.is_some_and(|name| name.eq_ignore_ascii_case(READ_ME))
    })
}
