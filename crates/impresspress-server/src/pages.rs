//! The project's own pages, put where the server reads them.
//!
//! `wafer-run/web` serves them from the storage folder
//! [`SITE_STORAGE_FOLDER`], so every start brings that folder up to date with
//! the project's pages before the server takes a request. It does so through
//! the storage the server has opened: a folder on this disk and an S3 bucket
//! get them alike.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use futures::{stream, StreamExt, TryStreamExt};
use impresspress_core::{flows::SITE_STORAGE_FOLDER, util::sha256_hex};
use wafer_core::interfaces::storage::service::{
    ListOptions, ObjectInfo, StorageError, StorageService,
};

/// The folders a project can have its pages in, in the order they are looked
/// for.
pub const PAGE_FOLDERS: &[&str] = &["frontend/build", "public"];

/// Where [`stage`] keeps what it stored: each page's key and its SHA-256.
const RECORD_FOLDER: &str = "impresspress/server/pages";
const RECORD_KEY: &str = "stored.json";

/// Pages read, compared and stored at a time.
const AT_A_TIME: usize = 8;

/// The folder of `project`'s own pages: the first of [`PAGE_FOLDERS`] it has.
pub fn page_folder(project: &Path) -> Option<PathBuf> {
    PAGE_FOLDERS
        .iter()
        .map(|folder| project.join(folder))
        .find(|folder| folder.is_dir())
}

/// The pages a start puts in the site's storage folder.
#[derive(Debug, Default)]
pub struct Pages {
    /// The folder of the project's own pages ([`page_folder`]). Without one,
    /// no page is removed: a project that is run on another machine may have
    /// its pages only in its storage.
    pub folder: Option<PathBuf>,
    /// Files and folders laid over them, in this order, each at a path from
    /// the site's root.
    pub overlays: Vec<(PathBuf, String)>,
}

/// Bring the site's storage folder up to date with `pages`: store the ones
/// that are new or changed, and remove the ones an earlier start stored that
/// are gone. Files that something else put there stay, unless a page has the
/// same path. `on_disk` is the storage's folder, if it is on this disk.
pub(crate) async fn stage(
    pages: &Pages,
    storage: &dyn StorageService,
    on_disk: Option<&Path>,
) -> Result<()> {
    if pages.folder.is_none() && pages.overlays.is_empty() {
        return Ok(());
    }
    if let Some(root) = on_disk {
        refuse_overlap(pages, root)?;
    }
    let sources = sources(pages)?;

    let (recorded, recorded_at) = match storage.get(RECORD_FOLDER, RECORD_KEY).await {
        Ok((bytes, info)) => {
            // Without a record it can read, a start stores every page again.
            let recorded: BTreeMap<String, String> = serde_json::from_slice(&bytes)
                .inspect_err(|error| tracing::warn!("{RECORD_FOLDER}/{RECORD_KEY}: {error}"))
                .unwrap_or_default();
            (recorded, Some(info.last_modified))
        }
        Err(StorageError::NotFound) => Default::default(),
        Err(error) => return Err(error).context("read which pages are stored"),
    };
    let stored = stored(storage).await?;
    // The page as a start stored it: the record is written after the pages,
    // so what is newer than the record was put there by something else.
    let as_recorded = |key: &str| {
        let stored = stored.get(key)?;
        (Some(stored.last_modified) <= recorded_at)
            .then(|| recorded.get(key))
            .flatten()
    };

    let current: BTreeMap<String, (String, bool)> = stream::iter(sources)
        .map(|(key, path)| async move {
            let read = path.clone();
            let (bytes, sha256) = tokio::task::spawn_blocking(move || {
                std::fs::read(read).map(|bytes| {
                    let sha256 = sha256_hex(&bytes);
                    (bytes, sha256)
                })
            })
            .await?
            .with_context(|| format!("read the page {}", path.display()))?;
            let changed = as_recorded(&key) != Some(&sha256);
            if changed {
                let content_type = wafer_core::mime::mime_for_ext(&path);
                storage
                    .put(SITE_STORAGE_FOLDER, &key, &bytes, content_type)
                    .await
                    .with_context(|| format!("store the page {}", path.display()))?;
            }
            anyhow::Ok((key, (sha256, changed)))
        })
        .buffer_unordered(AT_A_TIME)
        .try_collect()
        .await?;

    let mut removed = 0;
    if pages.folder.is_some() {
        for key in recorded.keys().filter(|key| !current.contains_key(*key)) {
            if as_recorded(key).is_some() {
                storage
                    .delete(SITE_STORAGE_FOLDER, key)
                    .await
                    .with_context(|| format!("remove the page {key}"))?;
                removed += 1;
            }
        }
    }

    let changed = current.values().filter(|(_, changed)| *changed).count();
    let mut record: BTreeMap<String, String> = current
        .into_iter()
        .map(|(key, (sha256, _))| (key, sha256))
        .collect();
    if pages.folder.is_none() {
        for (key, sha256) in &recorded {
            record.entry(key.clone()).or_insert_with(|| sha256.clone());
        }
    }
    if changed > 0 || record != recorded {
        let bytes = serde_json::to_vec(&record)?;
        storage
            .put(RECORD_FOLDER, RECORD_KEY, &bytes, "application/json")
            .await
            .context("record which pages are stored")?;
        tracing::info!(
            changed,
            removed,
            "the project's pages are up to date in the storage"
        );
    }
    Ok(())
}

/// Every object in the site's storage folder, by its key.
async fn stored(storage: &dyn StorageService) -> Result<BTreeMap<String, ObjectInfo>> {
    let mut stored = BTreeMap::new();
    let mut cursor = Some(String::new());
    while cursor.is_some() {
        let page = ListOptions {
            limit: 1000,
            cursor,
            ..Default::default()
        };
        let list = storage
            .list(SITE_STORAGE_FOLDER, &page)
            .await
            .context("list the pages in the storage")?;
        stored.extend(
            list.objects
                .into_iter()
                .map(|info| (info.key.clone(), info)),
        );
        cursor = list.next_cursor;
    }
    Ok(stored)
}

/// The file behind each page, by the page's key. A later overlay wins.
fn sources(pages: &Pages) -> Result<BTreeMap<String, PathBuf>> {
    let mut sources = BTreeMap::new();
    if let Some(folder) = &pages.folder {
        add(folder, "", &mut sources)?;
    }
    for (from, to) in &pages.overlays {
        let to: Vec<&str> = to
            .split('/')
            .filter(|part| !matches!(*part, "" | "."))
            .collect();
        add(from, &to.join("/"), &mut sources)?;
    }
    Ok(sources)
}

/// Add the file `from`, or every file in the folder `from`, at `key`.
fn add(from: &Path, key: &str, sources: &mut BTreeMap<String, PathBuf>) -> Result<()> {
    if !from.is_dir() {
        sources.insert(key.to_owned(), from.to_owned());
        return Ok(());
    }
    let read = || format!("read the folder {}", from.display());
    for entry in std::fs::read_dir(from).with_context(read)? {
        let entry = entry.with_context(read)?;
        let path = entry.path();
        // Not followed: such a link can lead anywhere, also back to here.
        if entry.file_type().with_context(read)?.is_symlink() && path.is_dir() {
            bail!(
                "{} is a link to a folder, and pages have to be in the folder itself: \
                 copy them there, or remove the link",
                path.display()
            );
        }
        let name = entry.file_name();
        let name = name
            .to_str()
            .with_context(|| format!("the name of {} is not UTF-8", path.display()))?;
        let key = match key {
            "" => name.to_owned(),
            folder => format!("{folder}/{name}"),
        };
        add(&path, &key, sources)?;
    }
    Ok(())
}

/// Refuse pages in the storage folder, and a storage folder among the pages:
/// the server's files would become pages, or the pages its files.
fn refuse_overlap(pages: &Pages, storage_root: &Path) -> Result<()> {
    let real = |path: &Path| {
        path.canonicalize()
            .with_context(|| format!("find {}", path.display()))
    };
    let root = real(storage_root)?;
    for from in pages
        .folder
        .iter()
        .chain(pages.overlays.iter().map(|(from, _)| from))
    {
        let from = real(from)?;
        if from.starts_with(&root) || root.starts_with(&from) {
            bail!(
                "the pages in {} and the storage folder {} (IMPRESSPRESS_STORAGE_ROOT) lie in \
                 one another: move one of them out of the other",
                from.display(),
                root.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fs, sync::Arc, time::SystemTime};

    use super::*;

    /// A project with a storage folder beside it.
    struct Site {
        around: tempfile::TempDir,
        storage: Arc<dyn StorageService>,
    }

    impl Site {
        fn new() -> Self {
            let around = tempfile::tempdir().unwrap();
            let root = around.path().join("storage");
            let storage =
                impresspress_native::make_local_storage_service(root.to_str().unwrap()).unwrap();
            Self { around, storage }
        }

        /// Write `text` in the file `name` of the project.
        fn write(&self, name: &str, text: &str) {
            let path = self.around.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// What a start of the project does, with these overlays.
        async fn start(&self, overlays: &[(&str, &str)]) -> Result<()> {
            let pages = Pages {
                folder: page_folder(self.around.path()),
                overlays: overlays
                    .iter()
                    .map(|(from, to)| (self.around.path().join(from), (*to).to_owned()))
                    .collect(),
            };
            let root = self.around.path().join("storage");
            stage(&pages, self.storage.as_ref(), Some(&root)).await
        }

        /// The site's stored files with their text.
        async fn served(&self) -> BTreeMap<String, String> {
            let mut served = BTreeMap::new();
            for key in stored(self.storage.as_ref()).await.unwrap().into_keys() {
                let (bytes, _) = self.storage.get(SITE_STORAGE_FOLDER, &key).await.unwrap();
                served.insert(key, String::from_utf8(bytes).unwrap());
            }
            served
        }

        /// When each stored file, and the record, was written.
        async fn written(&self) -> HashMap<String, SystemTime> {
            let stored = stored(self.storage.as_ref()).await.unwrap();
            let (_, record) = self.storage.get(RECORD_FOLDER, RECORD_KEY).await.unwrap();
            let files = stored.into_values().chain([record]);
            files
                .map(|info| (info.key, info.last_modified.into()))
                .collect()
        }
    }

    fn files(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        let owned = |(key, text): &(&str, &str)| ((*key).to_owned(), (*text).to_owned());
        files.iter().map(owned).collect()
    }

    #[test]
    fn the_first_folder_a_project_has_is_its_page_folder() {
        let project = tempfile::tempdir().unwrap();
        assert_eq!(page_folder(project.path()), None);
        for folder in ["public", "frontend/build"] {
            let folder = project.path().join(folder);
            fs::create_dir_all(&folder).unwrap();
            assert_eq!(page_folder(project.path()), Some(folder));
        }
    }

    /// A start writes the pages that changed, in the project or in the
    /// storage, and leaves the others alone.
    #[tokio::test]
    async fn a_start_stores_only_the_pages_that_changed() {
        let site = Site::new();
        site.write("public/index.html", "home");
        site.write("public/css/site.css", "blue");
        site.write("public/about.html", "about");
        site.start(&[]).await.unwrap();
        let first = site.written().await;
        assert_eq!(first.len(), 4);

        site.start(&[]).await.unwrap();
        assert_eq!(site.written().await, first);

        // Past the clock's step between two writes.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        site.write("public/css/site.css", "teal");
        let changed_there = (SITE_STORAGE_FOLDER, "about.html");
        site.storage
            .put(changed_there.0, changed_there.1, b"other", "text/html")
            .await
            .unwrap();
        site.start(&[]).await.unwrap();
        let pages = [
            ("index.html", "home"),
            ("css/site.css", "teal"),
            ("about.html", "about"),
        ];
        assert_eq!(site.served().await, files(&pages));
        let second = site.written().await;
        assert_eq!(second["index.html"], first["index.html"]);
        assert!(second["css/site.css"] > first["css/site.css"]);
    }

    /// A page that is no longer in the project's folder goes at the next
    /// start. What something else stored stays, and so does everything when
    /// the project comes without its folder.
    #[tokio::test]
    async fn a_page_that_is_gone_from_the_project_goes_from_the_storage() {
        let site = Site::new();
        site.write("public/index.html", "home");
        site.write("public/old.html", "old");
        site.start(&[]).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        site.storage
            .put(SITE_STORAGE_FOLDER, "upload.txt", b"mine", "text/plain")
            .await
            .unwrap();

        let public = site.around.path().join("public");
        fs::rename(&public, site.around.path().join("elsewhere")).unwrap();
        site.write("banner.txt", "hello");
        site.start(&[("banner.txt", "banner.txt")]).await.unwrap();
        assert_eq!(site.served().await.len(), 4);

        fs::rename(site.around.path().join("elsewhere"), &public).unwrap();
        fs::remove_file(public.join("old.html")).unwrap();
        site.start(&[]).await.unwrap();
        let left = [("index.html", "home"), ("upload.txt", "mine")];
        assert_eq!(site.served().await, files(&left));
    }

    #[tokio::test]
    async fn overlays_lie_over_the_pages_at_their_paths() {
        let site = Site::new();
        site.write("public/index.html", "home");
        site.write("brand/home.html", "branded");
        site.write("media/a/b.txt", "deep");
        let overlays = [("brand/home.html", "/index.html"), ("media", "./files/")];
        site.start(&overlays).await.unwrap();
        let pages = [("index.html", "branded"), ("files/a/b.txt", "deep")];
        assert_eq!(site.served().await, files(&pages));
    }

    /// Pages and storage in one another are refused, also through a link, and
    /// no file is touched.
    #[cfg(unix)]
    #[tokio::test]
    async fn pages_and_storage_in_one_another_are_refused() {
        use std::os::unix::fs::symlink;

        // The folder `public` links to, from the project.
        for target in ["storage", "storage/wafer-run/web/site", "."] {
            let site = Site::new();
            site.storage
                .put(SITE_STORAGE_FOLDER, "index.html", b"home", "text/html")
                .await
                .unwrap();
            let around = site.around.path();
            symlink(around.join(target), around.join("public")).unwrap();
            let error = format!("{:#}", site.start(&[]).await.unwrap_err());
            assert!(error.contains("IMPRESSPRESS_STORAGE_ROOT"), "{error}");
            assert_eq!(site.served().await, files(&[("index.html", "home")]));
        }

        let site = Site::new();
        site.write("public/index.html", "home");
        let link = site.around.path().join("public/files");
        symlink(site.around.path().join("storage"), link).unwrap();
        let error = format!("{:#}", site.start(&[]).await.unwrap_err());
        assert!(error.contains("public/files is a link"), "{error}");
        assert_eq!(site.served().await, files(&[]));
    }

    /// How long a start takes over many pages.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "a measurement"]
    async fn time_of_many_pages() {
        let site = Site::new();
        for page in 0..10_000 {
            site.write(
                &format!("public/{}/{page}.html", page % 100),
                &"x".repeat(20_000),
            );
        }
        for start in ["first", "second"] {
            let began = std::time::Instant::now();
            site.start(&[]).await.unwrap();
            println!("{start} start: {:?}", began.elapsed());
        }
    }
}
