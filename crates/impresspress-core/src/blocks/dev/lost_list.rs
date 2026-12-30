//! A start that finds the list of a site's files unreadable.
//!
//! `workspace.json` ([`workspace`]) says which files there are. Without it no
//! file can be opened, saved, deleted or exported. When what is stored there
//! is no list, that does not change by itself: every request that needs one
//! fails, now and after every later start. So a start looks at it once, before
//! anything else ([`on_boot`]).
//!
//! # The list is written again from the live site
//!
//! The generation that is live names the site's files too, and the ledger it
//! is in is the database's and not the store's. (An activation that was cut
//! off is newer: `activation::converge_on_boot` finishes it next, so the list
//! is that one's.) The content of each file is looked for in the store, then
//! in the published folder, then in the seed bundle this origin serves, and
//! stored again where it had to come from one of the last two. Then:
//!
//! * The list names every file of the site. One whose content is nowhere
//!   stays in it, and whoever needs it is told so by its name
//!   ([`crate::stored_content`]).
//! * The published folder has the files that have their content, each checked,
//!   and none of the others: what was there under their names is not theirs.
//! * The blocks run on, where their artifact is in the store or in the seed.
//!   Their sources had their paths in the list alone. Where blocks are
//!   offered, what the store still has of those, and of the sources of blocks
//!   that never were compiled, is listed under paths of its own
//!   ([`RECOVERED`]), so that the collector keeps it. That is content which no
//!   kept generation names. What one does name, also one that failed, is not
//!   listed, and is stored for as long as that generation is kept.
//!
//! The list is saved last. A start that ends before that finds no list again,
//! and does all of it over.
//!
//! Where somebody has worked on the site, one file that still reads back here
//! is enough for that: what is left is theirs, and they can write the others
//! again. Where none does, or where nobody has changed the site since it was
//! imported (such as every exported one), it is only as good as the seed, and
//! nobody would know what is missing. There all of its files are needed, and
//! all of its blocks.
//!
//! # When there is nothing to write it from
//!
//! [`Found::Nothing`]: nothing is live, or too little of it is left. The start
//! has to stop then, because the page that could repair a sandbox needs the
//! list as well. It takes nothing away: the list and the published folder stay
//! as they are until the person in front of it says otherwise.
//!
//! # A read that fails is not this case
//!
//! It says nothing about what is stored ([`crate::stored_content`]), and an origin
//! that does not answer says nothing about its seed. [`on_boot`] returns
//! either as an error. The start goes on, and the next one looks again.

use std::{fmt, sync::Arc};

use wafer_core::clients::storage;
use wafer_run::{context::Context, ErrorCode, WaferError};

#[cfg(feature = "block-dev")]
use super::gc;
use super::{
    activation, artifacts, blobs,
    generation::{GenerationManifest, SiteManifest},
    paths, publisher,
    repo::{
        generations::{GenerationCause, GenerationRow},
        seed_info,
    },
    seed::{SeedFetch, ServedContent},
    workspace::{self, FileEntry, Workspace},
    DevShared,
};
use crate::{pages_site, stored_content};

/// The most bytes a list can have: [`paths::MAX_FILES`] entries, each with its
/// path twice, a hash and a size. What is longer is no list, and is not read
/// to find that out.
const MAX_LIST_BYTES: usize = paths::MAX_FILES * (2 * pages_site::MAX_PATH_BYTES + 256);

/// Where a list that was written again has the content that no generation
/// names. Which block it was for, and where, nobody knows any more.
#[cfg(feature = "block-dev")]
pub const RECOVERED: &str = "blocks/recovered/";

/// What a start found where the list is stored ([`on_boot`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// A list, or nothing yet.
    List,
    /// Something else, and the list is written again.
    Relisted(Relisted),
    /// Something else, and there is nothing to write the list from.
    Nothing,
}

/// A list that was written again. Its `Display` is the line for the log.
#[derive(Debug, PartialEq, Eq)]
pub struct Relisted {
    /// How many files the list names.
    pub files: usize,
    /// How many of them had to be stored again.
    pub stored_again: usize,
    /// The files whose content is nowhere any more, by their workspace paths.
    pub lost: Vec<String>,
    /// The blocks that run on without their sources. Only a workspace could
    /// have used those, so a build without one names none.
    pub blocks: Vec<String>,
    /// The blocks that do not run any more: their artifact is nowhere either.
    pub lost_blocks: Vec<String>,
    /// How many files are under [`RECOVERED`].
    pub recovered: usize,
    /// How many more would be there, but do not read back.
    pub unreadable: usize,
}

impl fmt::Display for Relisted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the list of this site's files could not be read and was written again from the live \
             site: {} file(s), {} of them stored again",
            self.files, self.stored_again
        )?;
        if !self.lost.is_empty() {
            write!(
                f,
                "; the content of these is lost, write them again or delete them: {}",
                self.lost.join(", ")
            )?;
        }
        if !self.blocks.is_empty() {
            write!(
                f,
                "; these blocks run on, but their sources are not under their names any more: {}",
                self.blocks.join(", ")
            )?;
        }
        if !self.lost_blocks.is_empty() {
            write!(
                f,
                "; these blocks are lost, write them again or remove them: {}",
                self.lost_blocks.join(", ")
            )?;
        }
        if self.recovered + self.unreadable > 0 {
            write!(
                f,
                "; of what else was stored here, such as the sources of blocks, {} file(s) are \
                 in blocks/recovered/ now, and {} could not be read",
                self.recovered, self.unreadable
            )?;
        }
        Ok(())
    }
}

/// Look at the stored list, and write it again when it is none. See the
/// module docs.
///
/// The first step of a start: nothing is served yet, so nothing else reads or
/// writes the list meanwhile.
pub async fn on_boot(
    ctx: &dyn Context,
    shared: &Arc<DevShared>,
    fetch: &dyn SeedFetch,
) -> Result<Found, WaferError> {
    if is_list(ctx).await? {
        return Ok(Found::List);
    }
    let journal = activation::at_boot(ctx).await?;
    let mut served = ServedContent::new(fetch);
    let in_flight = match &journal.in_flight {
        Some(generation) => Some(find_content(ctx, generation, &mut served).await?),
        None => None,
    };
    let live = match &journal.live {
        Some(generation) => Some(find_content(ctx, generation, &mut served).await?),
        None => None,
    };
    let mut newest_first = [&in_flight, &live].into_iter().flatten();
    let Some(listed) = newest_first.find(|site| site.is_enough()) else {
        return Ok(Found::Nothing);
    };

    // The folder holds what is live now. An activation that is finished next
    // goes on from there.
    if let Some(live) = &live {
        publish_what_is_readable(ctx, live).await?;
    }
    let relisted = list_again(ctx, shared, listed).await?;
    // Which also counts what the store holds for the list.
    activation::maintain(ctx, shared).await;
    Ok(Found::Relisted(relisted))
}

/// Whether what is stored as the list is one. Nothing stored yet is as good:
/// that is what a fresh instance looks like ([`workspace::load`]). So is one
/// that a later version wrote, with more in it than this one knows: nothing is
/// wrong with it, so it is kept, and what cannot use it says so.
async fn is_list(ctx: &dyn Context) -> Result<bool, WaferError> {
    let body = match storage::get_stream(ctx, workspace::FOLDER, workspace::KEY).await {
        Ok(body) => body,
        Err(e) if e.code == ErrorCode::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    let bytes = stored_content::at_most(MAX_LIST_BYTES, body.info().size, body).await?;
    let list = bytes.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    Ok(list.is_some_and(|list| list["files"].is_object()))
}

/// A generation, and what became of the content of its site.
struct Site<'a> {
    manifest: &'a GenerationManifest,
    /// The site is a seed's, as its import staged it.
    imported: bool,
    /// The files whose content is in the store.
    readable: SiteManifest,
    /// How many of those were not, and are now.
    stored_again: usize,
    /// Whether any of them still read back here, and did not have to come
    /// from the seed.
    kept: bool,
    /// The others, by their workspace paths.
    lost: Vec<String>,
    /// The blocks whose artifact is nowhere, by their names.
    lost_blocks: Vec<String>,
}

impl Site<'_> {
    /// Whether a start can go on with this. The module docs say when it takes
    /// all of the site.
    fn is_enough(&self) -> bool {
        if self.imported {
            self.lost.is_empty() && self.lost_blocks.is_empty()
        } else {
            self.lost.is_empty() || self.kept
        }
    }
}

/// Have the content of `manifest`'s files and blocks in the store, as far as
/// it is anywhere.
async fn find_content<'a>(
    ctx: &dyn Context,
    (row, manifest): &'a (GenerationRow, GenerationManifest),
    served: &mut ServedContent<'_>,
) -> Result<Site<'a>, WaferError> {
    let mut site = Site {
        manifest,
        imported: row.cause == GenerationCause::Seed,
        readable: SiteManifest::default(),
        stored_again: 0,
        kept: false,
        lost: Vec::new(),
        lost_blocks: Vec::new(),
    };
    for file in &manifest.site.files {
        if stored_content::unless_lost(blobs::get(ctx, &file.sha256).await)?.is_some() {
            site.kept = true;
        } else {
            let published =
                stored_content::unless_lost(publisher::published_copy(ctx, file).await)?;
            site.kept |= published.is_some();
            let found = match published {
                Some(bytes) => Some(bytes),
                None => served.file(&file.sha256).await?,
            };
            let Some(bytes) = found else {
                site.lost.push(workspace_path(file));
                continue;
            };
            blobs::put_hashed(ctx, &file.sha256, &bytes).await?;
            site.stored_again += 1;
        }
        site.readable.files.push(file.clone());
    }
    for block in &manifest.blocks {
        let sha = &block.artifact_sha256;
        if stored_content::unless_lost(artifacts::get(ctx, sha).await)?.is_none() {
            match served.artifact(sha).await? {
                Some(bytes) => {
                    artifacts::put(ctx, &bytes).await?;
                }
                None => site.lost_blocks.push(block.name.clone()),
            }
        }
    }
    Ok(site)
}

/// Have in the published folder the files of the live site that have their
/// content, each of them right, and nothing under the names of the others.
async fn publish_what_is_readable(ctx: &dyn Context, live: &Site<'_>) -> Result<(), WaferError> {
    let in_folder =
        publisher::as_published(ctx, &live.manifest.site, &live.readable, |_| true).await;
    // The sandbox's own `llms.txt` is in the folder on the word of this record
    // alone, so the publish is told that it is not.
    seed_info::set_llms_published(ctx, None).await?;
    publisher::publish_site(ctx, Some(&in_folder), &live.readable).await?;
    Ok(())
}

/// Save a list of `site`'s files, and of what else somebody wrote.
async fn list_again(
    ctx: &dyn Context,
    shared: &DevShared,
    site: &Site<'_>,
) -> Result<Relisted, WaferError> {
    let mut ws = Workspace::default();
    for file in &site.manifest.site.files {
        ws.insert(&workspace_path(file), file.sha256.clone(), file.size);
    }
    let files = ws.files.len();
    let unreadable = list_unnamed(ctx, shared, &mut ws).await?;
    workspace::save(ctx, &ws).await?;
    let blocks = if cfg!(feature = "block-dev") {
        site.manifest.blocks.as_slice()
    } else {
        &[]
    };
    Ok(Relisted {
        files,
        recovered: ws.files.len() - files,
        unreadable,
        stored_again: site.stored_again,
        lost: site.lost.clone(),
        blocks: blocks
            .iter()
            .map(|block| &block.name)
            .filter(|name| !site.lost_blocks.contains(name))
            .cloned()
            .collect(),
        lost_blocks: site.lost_blocks.clone(),
    })
}

/// List what the store has and no generation names, under [`RECOVERED`], and
/// count what of it does not read back.
///
/// Only where blocks are offered: every save of a page is in a generation.
#[cfg(feature = "block-dev")]
async fn list_unnamed(
    ctx: &dyn Context,
    shared: &DevShared,
    ws: &mut Workspace,
) -> Result<usize, WaferError> {
    let mut unreadable = 0;
    let area = paths::WorkspaceArea::Block("recovered".to_string());
    if shared.workspace.offer.keeps(RECOVERED, &area).is_err() {
        return Ok(unreadable);
    }
    let (named, _) = gc::named_by_generations(ctx, shared).await?;
    for object in gc::list_all(ctx, blobs::FOLDER).await? {
        let sha = object.key;
        if named.contains(&sha) {
            continue;
        }
        match stored_content::unless_lost(blobs::get(ctx, &sha).await)? {
            Some(bytes) => {
                let path = format!("{RECOVERED}{}.txt", &sha[..12]);
                ws.insert(&path, sha, bytes.len() as u64);
            }
            None => unreadable += 1,
        }
    }
    Ok(unreadable)
}

/// A site without a workspace has no sources anybody could write.
#[cfg(not(feature = "block-dev"))]
async fn list_unnamed(
    _ctx: &dyn Context,
    _shared: &DevShared,
    _ws: &mut Workspace,
) -> Result<usize, WaferError> {
    Ok(0)
}

/// Where the workspace has the site's `file`.
fn workspace_path(file: &FileEntry) -> String {
    format!("{}{}", workspace::SITE_PREFIX, file.path)
}
