//! The project's own pages, read where they are.
//!
//! `wafer-run/web` serves them from the storage folder
//! [`SITE_STORAGE_FOLDER`]. On a native server that folder is not in the
//! storage: a service in front of it ([`Pages::in_front_of`]) answers for the folder
//! from the project's files, and hands every other request on.

use std::{
    collections::BTreeMap,
    fs::Metadata,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use anyhow::{bail, Context, Result};
use impresspress_core::flows::SITE_STORAGE_FOLDER;
use wafer_block::{wafer_async_trait, InputStream, OutputStream};
use wafer_core::interfaces::storage::service::{
    FolderInfo, ListOptions, ObjectInfo, ObjectList, StorageError, StorageService,
    DEFAULT_MAX_OBJECT_BYTES,
};

/// The folders a project can have its pages in, in the order they are looked
/// for.
pub const PAGE_FOLDERS: &[&str] = &["frontend/build", "public"];

/// The folder of `project`'s own pages: the first of [`PAGE_FOLDERS`] it has.
/// One that cannot be looked at is an error, not a missing one.
pub fn page_folder(project: &Path) -> Result<Option<PathBuf>> {
    for folder in PAGE_FOLDERS {
        let folder = project.join(folder);
        match std::fs::metadata(&folder) {
            Ok(found) if found.is_dir() => return Ok(Some(folder)),
            Err(error) if !is_absent(&error) => {
                return Err(error).with_context(|| format!("read {}", folder.display()))
            }
            _ => {}
        }
    }
    Ok(None)
}

/// The pages a native server serves.
#[derive(Default)]
pub(crate) struct Pages {
    /// The folder of the project's own pages ([`page_folder`]). It is then the
    /// whole site, with the overlays: what the storage has in the site's
    /// folder is not served, and nothing can be stored there. Without one,
    /// the storage has the pages.
    folder: Option<PathBuf>,
    /// That folder, and the overlays, each with its path in the site. A later
    /// one lies over an earlier one.
    sources: Vec<(PathBuf, String)>,
}

impl Pages {
    /// The pages in `folder` under `overlays`, each of which has a path from
    /// the site's root.
    pub(crate) fn new(folder: Option<PathBuf>, overlays: Vec<(PathBuf, String)>) -> Result<Self> {
        let mut sources: Vec<(PathBuf, String)> = Vec::new();
        if let Some(folder) = &folder {
            readable(folder)?;
            sources.push((folder.clone(), String::new()));
        }
        for (from, to) in overlays {
            let lay = || format!("lay {} over the pages at {to:?}", from.display());
            let is_folder = readable(&from).with_context(lay)?;
            if to.starts_with('/') {
                bail!("{}: write the path without the first `/`", lay());
            }
            let names: Vec<&str> = to
                .split('/')
                .filter(|name| !matches!(*name, "" | "."))
                .collect();
            if !names.iter().all(|name| is_servable(name)) {
                bail!("{}: no page can have that path", lay());
            }
            let page = names.join("/");
            if page.is_empty() && !is_folder {
                bail!("{}: a file needs a path of its own", lay());
            }
            for (below, at) in &sources {
                let Some(rest) = below_path(&page, at) else {
                    continue;
                };
                let there = find(below, rest).with_context(lay)?;
                if there.is_some_and(|(_, there)| there.is_dir() != is_folder) {
                    bail!("{}: a file and a folder cannot have the same path", lay());
                }
            }
            sources.push((from, page));
        }
        Ok(Self { folder, sources })
    }

    /// Refuse pages with a file or folder of the server's own among them:
    /// `private`, whether it is there or the server would make it. Refuse
    /// pages with the folder of `project` in them too. Its settings, its code
    /// and its data would all be pages, and no list names every such file.
    pub(crate) fn refuse(&self, project: &Path, private: &[PathBuf]) -> Result<()> {
        for (source, _) in &self.sources {
            let real = source
                .canonicalize()
                .with_context(|| format!("find {}", source.display()))?;
            if places(project)?
                .iter()
                .any(|place| place.starts_with(&real))
            {
                bail!(
                    "the project's own folder is in {}, so anybody could read all of its files \
                     as pages: give the pages a folder of their own",
                    source.display()
                );
            }
            for private in private {
                if places(private)?
                    .iter()
                    .any(|place| place.starts_with(&real))
                {
                    bail!(
                        "{} is in {}, whose files anybody can read as pages: move it out of \
                         there, a database with the files beside it whose names begin with its \
                         own, and change the setting that names it",
                        private.display(),
                        source.display()
                    );
                }
            }
        }
        Ok(())
    }

    /// Say in the log where the project's pages are.
    pub(crate) fn log(&self) {
        if self.sources.is_empty() {
            tracing::info!(
                "the project has no pages' folder; its pages are the ones in the storage"
            );
        } else {
            let sources: Vec<_> = self.sources.iter().map(|(from, _)| from).collect();
            tracing::info!(folders = ?sources, "the project's pages are served from their files");
        }
    }

    /// `storage` with these pages in front of it.
    pub(crate) fn in_front_of(self, storage: Arc<dyn StorageService>) -> Arc<dyn StorageService> {
        if self.sources.is_empty() {
            return storage;
        }
        Arc::new(PagesInFront {
            pages: self,
            storage,
        })
    }
}

/// Read the file or folder `source` once, so that one the server may not read
/// stops the start. The answer is whether it is a folder.
fn readable(source: &Path) -> Result<bool> {
    let read = || {
        let is_folder = std::fs::metadata(source)?.is_dir();
        if is_folder {
            // Its names, and what one of them is: two permissions.
            std::fs::read_dir(source)?;
            std::fs::metadata(source.join("."))?;
        } else {
            std::fs::File::open(source)?;
        }
        Ok::<_, std::io::Error>(is_folder)
    };
    read().with_context(|| format!("read {}", source.display()))
}

/// The two places of `path`, which need not exist: the one it leads to, and
/// the one it is in itself when it is a link. SQLite and the migration lock
/// make files beside a database.
fn places(path: &Path) -> Result<[PathBuf; 2]> {
    let path = std::path::absolute(path).with_context(|| format!("find {}", path.display()))?;
    let itself = match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => leads_to(folder, MAX_LINKS).join(name),
        _ => path.clone(),
    };
    Ok([leads_to(&path, MAX_LINKS), itself])
}

/// How many links that lead to nothing yet [`leads_to`] follows.
const MAX_LINKS: usize = 40;

/// Where `path` is, or would be made: the real path of the nearest folder above
/// it that exists, and the names that are missing below it.
fn leads_to(path: &Path, links: usize) -> PathBuf {
    for above in path.ancestors() {
        let mut real = match (above.canonicalize(), above.read_link()) {
            (Ok(real), _) => real,
            // A link to what is not there: whoever writes to it makes that.
            (_, Ok(target)) if links > 0 => {
                leads_to(&above.parent().unwrap_or(above).join(target), links - 1)
            }
            _ => continue,
        };
        for name in path.strip_prefix(above).unwrap_or(path).components() {
            match name {
                Component::ParentDir => {
                    real.pop();
                }
                name => real.push(name),
            }
        }
        return real;
    }
    path.to_owned()
}

struct PagesInFront {
    pages: Pages,
    storage: Arc<dyn StorageService>,
}

/// The part of `path` below the folder `at`: empty for the folder itself,
/// `None` for a path outside it.
fn below_path<'a>(path: &'a str, at: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(at)?;
    if at.is_empty() || rest.is_empty() {
        Some(rest)
    } else {
        rest.strip_prefix('/')
    }
}

/// The part of the storage path `path` in the site.
fn in_site(path: &str) -> Option<&str> {
    below_path(path, SITE_STORAGE_FOLDER)
}

/// Whether the storage folder `folder` has the site, or a part of it, in it.
fn has_site(folder: &str) -> bool {
    in_site(folder).is_some() || below_path(SITE_STORAGE_FOLDER, folder).is_some()
}

/// Whether a page can have `name` in its path: the plain name of one file or
/// folder, and not a hidden one like `.env` or `.git`.
fn is_servable(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    parts.next() == Some(Component::Normal(name.as_ref()))
        && parts.next().is_none()
        && !name.contains('\\')
        // Windows opens `a.txt` under these names too.
        && !(cfg!(windows) && (name.ends_with(['.', ' ']) || name.contains(':')))
        && (!name.starts_with('.') || name == ".well-known")
}

/// The file or folder of the page path `page` in `source`, and what it is.
/// Links in it are passed over, as in a Cloudflare deploy: they can lead out of
/// the project.
fn find(source: &Path, page: &str) -> std::io::Result<Option<(PathBuf, Metadata)>> {
    let look = || {
        let mut path = source.to_owned();
        let mut found = std::fs::metadata(&path)?;
        for name in page.split('/').filter(|_| !page.is_empty()) {
            if !is_servable(name) {
                return Ok(None);
            }
            path.push(name);
            found = std::fs::symlink_metadata(&path)?;
            if found.is_symlink() {
                return Ok(None);
            }
        }
        Ok(Some((path, found)))
    };
    match look() {
        Err(error) if is_absent(&error) => Ok(None),
        found => found,
    }
}

/// Whether `error` says that there is no such file. Any other error is one of
/// the server's, which its operator has to see.
fn is_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound
            | ErrorKind::NotADirectory
            // A name that no file can have: too long, or with a NUL in it.
            | ErrorKind::InvalidFilename
            | ErrorKind::InvalidInput
    )
}

/// The error of a read of `path`. The path is for the log alone: a visitor can
/// see an error's text.
fn failed(path: &Path, error: impl std::fmt::Display) -> StorageError {
    tracing::error!(path = %path.display(), %error, "could not read the project's pages");
    StorageError::Internal("the page could not be read".into())
}

fn info(key: &str, metadata: &Metadata) -> ObjectInfo {
    ObjectInfo {
        key: key.to_owned(),
        size: metadata.len() as i64,
        content_type: wafer_core::mime::mime_for_ext(Path::new(key)).to_owned(),
        last_modified: metadata.modified().unwrap_or(std::time::UNIX_EPOCH).into(),
    }
}

/// The file at `path` as the object `key`, if there still is one.
async fn read(path: &Path, key: &str) -> Result<Option<(Vec<u8>, ObjectInfo)>, StorageError> {
    let read = async {
        let metadata = tokio::fs::metadata(path).await?;
        if metadata.len() > DEFAULT_MAX_OBJECT_BYTES {
            return Ok(Err(StorageError::TooLarge(format!(
                "{key} is over {DEFAULT_MAX_OBJECT_BYTES} bytes"
            ))));
        }
        let bytes = tokio::fs::read(path).await?;
        let mut info = info(key, &metadata);
        info.size = bytes.len() as i64;
        Ok(Ok((bytes, info)))
    };
    match read.await {
        Ok(page) => page.map(Some),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(failed(path, error)),
    }
}

/// Add every file in the folder `from`, or the file `from` itself, at `key`.
fn add(
    from: &Path,
    key: &str,
    found: &mut BTreeMap<String, ObjectInfo>,
) -> Result<(), StorageError> {
    let mut entries = || {
        let metadata = std::fs::metadata(from)?;
        if metadata.is_file() {
            found.insert(key.to_owned(), info(key, &metadata));
        }
        if !metadata.is_dir() {
            return Ok(Vec::new());
        }
        let mut below = Vec::new();
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name().into_string().ok();
            if let Some(name) = name.filter(|name| is_servable(name)) {
                if !entry.file_type()?.is_symlink() {
                    below.push((entry.path(), name));
                }
            }
        }
        Ok(below)
    };
    let below = match entries() {
        Err(error) if is_absent(&error) => return Ok(()),
        entries => entries.map_err(|error| failed(from, error))?,
    };
    for (path, name) in below {
        let key = match key {
            "" => name,
            folder => format!("{folder}/{name}"),
        };
        add(&path, &key, found)?;
    }
    Ok(())
}

impl PagesInFront {
    /// The project's file for the storage path `path`.
    fn file(&self, path: &str) -> Result<Option<PathBuf>, StorageError> {
        let Some(page) = in_site(path) else {
            return Ok(None);
        };
        for (from, at) in self.pages.sources.iter().rev() {
            let Some(rest) = below_path(page, at) else {
                continue;
            };
            let found = find(from, rest).map_err(|error| failed(&from.join(rest), error))?;
            if let Some((file, _)) = found.filter(|(_, found)| found.is_file()) {
                return Ok(Some(file));
            }
        }
        Ok(None)
    }

    /// The object `key` in `folder` if it is a page of the project's, and
    /// `None` if the storage is the one to ask.
    async fn page(
        &self,
        folder: &str,
        key: &str,
    ) -> Result<Option<(Vec<u8>, ObjectInfo)>, StorageError> {
        let path = format!("{folder}/{key}");
        if let Some(file) = self.file(&path)? {
            if let Some(page) = read(&file, key).await? {
                return Ok(Some(page));
            }
        }
        if self.pages.folder.is_some() && in_site(&path).is_some() {
            return Err(StorageError::NotFound);
        }
        Ok(None)
    }

    /// Refuse to change the storage path `path` where the project has the page.
    fn refuse_change(&self, path: &str) -> Result<(), StorageError> {
        let its = self.pages.folder.is_some() && in_site(path).is_some();
        if its || self.file(path)?.is_some() {
            return Err(files_of_the_project());
        }
        Ok(())
    }

    /// Every object in the storage folder `folder`, which has the site or a
    /// part of it, by its key there.
    async fn objects(&self, folder: &str) -> Result<BTreeMap<String, ObjectInfo>, StorageError> {
        let mut found = BTreeMap::new();
        let only_pages = self.pages.folder.is_some();
        let mut cursor = (!(only_pages && in_site(folder).is_some())).then(String::new);
        while cursor.is_some() {
            let page = ListOptions {
                limit: 1000,
                cursor,
                ..Default::default()
            };
            let list = self.storage.list(folder, &page).await?;
            for info in list.objects {
                if !(only_pages && in_site(&format!("{folder}/{}", info.key)).is_some()) {
                    found.insert(info.key.clone(), info);
                }
            }
            cursor = list.next_cursor;
        }
        for (page, mut info) in self.own().await? {
            let path = format!("{SITE_STORAGE_FOLDER}/{page}");
            if let Some(key) = below_path(&path, folder) {
                info.key = key.to_owned();
                found.insert(key.to_owned(), info);
            }
        }
        Ok(found)
    }

    /// Every page of the project's, by its path in the site.
    async fn own(&self) -> Result<BTreeMap<String, ObjectInfo>, StorageError> {
        let sources = self.pages.sources.clone();
        tokio::task::spawn_blocking(move || {
            let mut found = BTreeMap::new();
            for (from, at) in sources {
                add(&from, &at, &mut found)?;
            }
            Ok(found)
        })
        .await
        .map_err(|error| StorageError::Internal(error.to_string()))?
    }
}

fn files_of_the_project() -> StorageError {
    StorageError::InvalidArgument(
        "this page is a file of the project's: change it there, not in the storage".into(),
    )
}

#[wafer_async_trait]
impl StorageService for PagesInFront {
    async fn put(
        &self,
        folder: &str,
        key: &str,
        data: &[u8],
        content_type: &str,
    ) -> Result<(), StorageError> {
        self.refuse_change(&format!("{folder}/{key}"))?;
        self.storage.put(folder, key, data, content_type).await
    }

    async fn put_streaming(
        &self,
        folder: &str,
        key: &str,
        data: InputStream,
        content_type: &str,
    ) -> Result<(), StorageError> {
        self.refuse_change(&format!("{folder}/{key}"))?;
        self.storage
            .put_streaming(folder, key, data, content_type)
            .await
    }

    async fn get(&self, folder: &str, key: &str) -> Result<(Vec<u8>, ObjectInfo), StorageError> {
        match self.page(folder, key).await? {
            Some(page) => Ok(page),
            None => self.storage.get(folder, key).await,
        }
    }

    async fn get_streaming(
        &self,
        folder: &str,
        key: &str,
    ) -> Result<(OutputStream, ObjectInfo), StorageError> {
        match self.page(folder, key).await? {
            Some((bytes, info)) => Ok((OutputStream::respond(bytes), info)),
            None => self.storage.get_streaming(folder, key).await,
        }
    }

    async fn delete(&self, folder: &str, key: &str) -> Result<(), StorageError> {
        self.refuse_change(&format!("{folder}/{key}"))?;
        self.storage.delete(folder, key).await
    }

    async fn list(&self, folder: &str, opts: &ListOptions) -> Result<ObjectList, StorageError> {
        if !has_site(folder) {
            return self.storage.list(folder, opts).await;
        }
        let mut objects: Vec<ObjectInfo> = self.objects(folder).await?.into_values().collect();
        objects.retain(|info| info.key.starts_with(&opts.prefix));
        let total_count = objects.len() as i64;
        // The cursor is the last key of the page before.
        let start = match &opts.cursor {
            Some(last) => objects.partition_point(|info| info.key <= *last),
            None => usize::try_from(opts.offset).unwrap_or(0),
        };
        let mut objects = objects.split_off(start.min(objects.len()));
        let mut next_cursor = None;
        if let Some(limit) = usize::try_from(opts.limit).ok().filter(|limit| *limit > 0) {
            if objects.len() > limit {
                objects.truncate(limit);
                if opts.cursor.is_some() {
                    next_cursor = objects.last().map(|info| info.key.clone());
                }
            }
        }
        Ok(ObjectList {
            objects,
            total_count,
            next_cursor,
        })
    }

    async fn create_folder(&self, name: &str, public: bool) -> Result<(), StorageError> {
        self.refuse_change(name)?;
        self.storage.create_folder(name, public).await
    }

    async fn delete_folder(&self, name: &str) -> Result<(), StorageError> {
        if has_site(name) {
            let own = self.own().await?.into_keys();
            let mut own = own.map(|page| format!("{SITE_STORAGE_FOLDER}/{page}"));
            if own.any(|path| below_path(&path, name).is_some()) {
                return Err(files_of_the_project());
            }
        }
        self.storage.delete_folder(name).await
    }

    async fn list_folders(&self) -> Result<Vec<FolderInfo>, StorageError> {
        let mut folders = self.storage.list_folders().await?;
        // The site's is in it whether or not the storage has one.
        let first = SITE_STORAGE_FOLDER.split('/').next().unwrap_or_default();
        if folders.iter().all(|folder| folder.name != first) {
            folders.push(FolderInfo {
                name: first.to_owned(),
                public: false,
                created_at: std::time::UNIX_EPOCH.into(),
            });
        }
        Ok(folders)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A project with a storage folder beside it, in which an earlier version
    /// left a page.
    struct Site {
        around: tempfile::TempDir,
        storage: Arc<dyn StorageService>,
    }

    impl Site {
        async fn new() -> Self {
            let around = tempfile::tempdir().unwrap();
            let root = around.path().join("storage");
            let storage =
                impresspress_native::make_local_storage_service(root.to_str().unwrap()).unwrap();
            storage
                .put(SITE_STORAGE_FOLDER, "stored.html", b"stored", "text/html")
                .await
                .unwrap();
            Self { around, storage }
        }

        /// Write `text` in the file `name` of the project.
        fn write(&self, name: &str, text: &str) {
            let path = self.around.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// What a start of the project gives the server, with these overlays.
        fn start(&self, overlays: &[(&str, &str)]) -> Result<Arc<dyn StorageService>> {
            let overlays = overlays
                .iter()
                .map(|(from, to)| (self.around.path().join(from), (*to).to_owned()))
                .collect();
            let project = self.around.path();
            let pages = Pages::new(page_folder(project)?, overlays)?;
            pages.refuse(project, &[project.join("storage")])?;
            Ok(pages.in_front_of(self.storage.clone()))
        }
    }

    /// The page `key`, `None` when there is none.
    async fn page(server: &Arc<dyn StorageService>, key: &str) -> Option<String> {
        match server.get(SITE_STORAGE_FOLDER, key).await {
            Ok((bytes, info)) => {
                assert_eq!((info.key.as_str(), info.size), (key, bytes.len() as i64));
                Some(String::from_utf8(bytes).unwrap())
            }
            Err(StorageError::NotFound) => None,
            Err(error) => panic!("{key}: {error}"),
        }
    }

    async fn keys(
        server: &Arc<dyn StorageService>,
        folder: &str,
        opts: ListOptions,
    ) -> Vec<String> {
        let list = server.list(folder, &opts).await.unwrap();
        list.objects.into_iter().map(|info| info.key).collect()
    }

    #[test]
    fn the_first_folder_a_project_has_is_its_page_folder() {
        let project = tempfile::tempdir().unwrap();
        assert_eq!(page_folder(project.path()).unwrap(), None);
        for folder in ["public", "frontend/build"] {
            let folder = project.path().join(folder);
            fs::create_dir_all(&folder).unwrap();
            assert_eq!(page_folder(project.path()).unwrap(), Some(folder));
        }
    }

    /// A page is what its file is at that moment, and what the storage has in
    /// the site's folder is not served. An emptied folder has no pages, until
    /// it is filled again.
    #[tokio::test]
    async fn a_page_is_what_its_file_is_now() {
        let site = Site::new().await;
        site.write("public/index.html", "home");
        site.write("public/guide/index.html", "guide");
        let server = site.start(&[]).unwrap();
        assert_eq!(page(&server, "index.html").await.unwrap(), "home");
        assert_eq!(page(&server, "guide/index.html").await.unwrap(), "guide");
        for absent in ["stored.html", "guide", "index.html/more", "guide/none.html"] {
            assert_eq!(page(&server, absent).await, None, "{absent}");
        }

        site.write("public/index.html", "new");
        assert_eq!(page(&server, "index.html").await.unwrap(), "new");
        fs::remove_dir_all(site.around.path().join("public")).unwrap();
        assert_eq!(page(&server, "index.html").await, None);
        assert!(keys(&server, SITE_STORAGE_FOLDER, ListOptions::default())
            .await
            .is_empty());
        site.write("public/index.html", "back");
        assert_eq!(page(&server, "index.html").await.unwrap(), "back");
    }

    /// A project without a folder has its pages in the storage, also under
    /// its overlays.
    #[tokio::test]
    async fn without_a_folder_the_storage_has_the_pages() {
        let site = Site::new().await;
        site.write("banner.txt", "hello");
        for overlays in [&[][..], &[("banner.txt", "banner.txt")][..]] {
            let server = site.start(overlays).unwrap();
            assert_eq!(page(&server, "stored.html").await.unwrap(), "stored");
            let mut expected = vec!["stored.html"];
            if !overlays.is_empty() {
                expected.insert(0, "banner.txt");
                assert_eq!(page(&server, "banner.txt").await.unwrap(), "hello");
                let change = server.delete(SITE_STORAGE_FOLDER, "banner.txt").await;
                assert!(matches!(change, Err(StorageError::InvalidArgument(_))));
                let change = server.delete_folder("wafer-run/web").await;
                assert!(matches!(change, Err(StorageError::InvalidArgument(_))));
            }
            let listed = keys(&server, SITE_STORAGE_FOLDER, ListOptions::default()).await;
            assert_eq!(listed, expected);
            server
                .put(SITE_STORAGE_FOLDER, "stored.html", b"stored", "text/html")
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn overlays_lie_over_the_pages_at_their_paths() {
        let site = Site::new().await;
        site.write("public/index.html", "home");
        site.write("public/files/own.txt", "own");
        site.write("brand/home.html", "branded");
        site.write("media/a/b.txt", "deep");
        site.write("late/files/a/b.txt", "late");
        let overlays = [("brand/home.html", "index.html"), ("media", "./files/")];
        let server = site.start(&overlays).unwrap();
        for (key, text) in [
            ("index.html", "branded"),
            ("files/a/b.txt", "deep"),
            ("files/own.txt", "own"),
        ] {
            assert_eq!(page(&server, key).await.unwrap(), text);
        }
        assert_eq!(page(&server, "filesa/b.txt").await, None);
        let server = site
            .start(&[overlays[0], overlays[1], ("late", "")])
            .unwrap();
        assert_eq!(page(&server, "files/a/b.txt").await.unwrap(), "late");

        for (from, to) in [
            ("none.txt", "none.txt"),
            ("brand/home.html", ""),
            ("brand/home.html", "/index.html"),
            ("brand/home.html", "../index.html"),
            ("brand/home.html", ".env"),
            ("brand/home.html", "files"),
            ("media", "index.html"),
        ] {
            assert!(site.start(&[(from, to)]).is_err(), "{from} at {to:?}");
        }
        assert!(site
            .start(&[overlays[1], ("brand/home.html", "files/a")])
            .is_err());
    }

    /// Only plain names below the folder are pages, and hidden files are not.
    #[tokio::test]
    async fn only_plain_names_that_are_not_hidden_are_pages() {
        let site = Site::new().await;
        site.write("secret.txt", "secret");
        for file in [".env", ".git/config", "guide/.draft", ".well-known/a.txt"] {
            site.write(&format!("public/{file}"), file);
        }
        site.write("public/guide/index.html", "guide");
        // One name on Unix, and a path on Windows.
        site.write("public/guide\\index.html", "guide");
        let server = site.start(&[]).unwrap();
        let absolute = site.around.path().join("secret.txt");
        for refused in [
            ".env",
            ".git/config",
            "guide/.draft",
            "../secret.txt",
            "guide/../../secret.txt",
            "./guide/index.html",
            "guide//index.html",
            "guide\\index.html",
            "",
            absolute.to_str().unwrap(),
        ] {
            assert_eq!(page(&server, refused).await, None, "{refused}");
        }
        assert_eq!(
            keys(&server, SITE_STORAGE_FOLDER, ListOptions::default()).await,
            [".well-known/a.txt", "guide/index.html"]
        );
        assert!(page(&server, ".well-known/a.txt").await.is_some());
    }

    /// A link among the pages is no page, and neither is what it leads to. The
    /// folder itself can be one.
    #[cfg(unix)]
    #[tokio::test]
    async fn links_among_the_pages_are_passed_over() {
        use std::os::unix::fs::symlink;

        let site = Site::new().await;
        site.write("built/index.html", "home");
        site.write("elsewhere/a.txt", "a");
        let around = site.around.path();
        symlink("built", around.join("public")).unwrap();
        for (target, link) in [("../elsewhere/a.txt", "a.txt"), ("../elsewhere", "folder")] {
            symlink(target, around.join("built").join(link)).unwrap();
        }
        let server = site.start(&[]).unwrap();
        assert_eq!(page(&server, "index.html").await.unwrap(), "home");
        for link in ["a.txt", "folder/a.txt"] {
            assert_eq!(page(&server, link).await, None, "{link}");
        }
        assert_eq!(
            keys(&server, SITE_STORAGE_FOLDER, ListOptions::default()).await,
            ["index.html"]
        );
    }

    /// A page has the type of its name and the time of its file, read alone and
    /// in a list.
    #[tokio::test]
    async fn a_page_has_the_type_and_the_time_of_its_file() {
        let site = Site::new().await;
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        for (file, content_type) in [("index.html", "text/html"), ("site.css", "text/css")] {
            site.write("public/page", "text");
            let path = site.around.path().join("public").join(file);
            fs::rename(site.around.path().join("public/page"), &path).unwrap();
            let opened = fs::File::options().write(true).open(&path).unwrap();
            opened.set_modified(time).unwrap();
            let server = site.start(&[]).unwrap();
            let alone = server.get(SITE_STORAGE_FOLDER, file).await.unwrap().1;
            let all = ListOptions::default();
            let list = server.list(SITE_STORAGE_FOLDER, &all).await.unwrap();
            let listed = list.objects.into_iter().find(|info| info.key == file);
            for info in [alone, listed.unwrap()] {
                assert!(info.content_type.starts_with(content_type), "{info:?}");
                assert_eq!(std::time::SystemTime::from(info.last_modified), time);
            }
        }
    }

    /// A page is read into memory whole, so one over the limit is refused.
    #[tokio::test]
    async fn a_page_over_the_limit_is_refused() {
        let site = Site::new().await;
        site.write("public/big.bin", "");
        let big = site.around.path().join("public/big.bin");
        let big = fs::File::options().write(true).open(big).unwrap();
        big.set_len(DEFAULT_MAX_OBJECT_BYTES + 1).unwrap();
        let server = site.start(&[]).unwrap();
        let error = server.get(SITE_STORAGE_FOLDER, "big.bin").await.err();
        assert!(
            matches!(error, Some(StorageError::TooLarge(_))),
            "{error:?}"
        );
    }

    /// An address that no file can have is a missing page, not an error.
    #[tokio::test]
    async fn an_address_that_no_file_can_have_is_a_missing_page() {
        let site = Site::new().await;
        site.write("public/index.html", "home");
        let server = site.start(&[]).unwrap();
        for key in ["a".repeat(300), "a\0b".to_owned()] {
            assert_eq!(page(&server, &key).await, None, "{key:?}");
        }
    }

    /// The site is a folder of the storage also when the storage has none.
    #[tokio::test]
    async fn the_folders_have_the_sites_once() {
        let site = Site::new().await;
        site.write("public/index.html", "home");
        let server = site.start(&[]).unwrap();
        for stored in [true, false] {
            let first = SITE_STORAGE_FOLDER.split('/').next().unwrap();
            if !stored {
                site.storage.delete_folder(first).await.unwrap();
            }
            let folders = server.list_folders().await.unwrap();
            let names: Vec<_> = folders.iter().map(|folder| folder.name.as_str()).collect();
            assert_eq!(names, [first], "stored: {stored}");
        }
    }

    #[tokio::test]
    async fn a_list_has_pages_a_prefix_and_folders() {
        let site = Site::new().await;
        for file in ["a.txt", "b/c.txt", "b/d.txt", "bb.txt"] {
            site.write(&format!("public/{file}"), file);
        }
        let server = site.start(&[]).unwrap();
        let mut cursor = Some(String::new());
        let mut seen = Vec::new();
        while cursor.is_some() {
            let opts = ListOptions {
                limit: 3,
                cursor,
                ..Default::default()
            };
            let list = server.list(SITE_STORAGE_FOLDER, &opts).await.unwrap();
            seen.push(list.objects.len());
            cursor = list.next_cursor;
        }
        assert_eq!(seen, [3, 1]);
        let opts = ListOptions {
            prefix: "b".into(),
            offset: 1,
            limit: 1,
            ..Default::default()
        };
        assert_eq!(keys(&server, SITE_STORAGE_FOLDER, opts).await, ["b/d.txt"]);
        let below = format!("{SITE_STORAGE_FOLDER}/b");
        let listed = keys(&server, &below, ListOptions::default()).await;
        assert_eq!(listed, ["c.txt", "d.txt"]);
        let (bytes, _) = server.get(&below, "c.txt").await.unwrap();
        assert_eq!(bytes, b"b/c.txt");
    }

    /// With a folder of pages nothing can be stored among them, however the
    /// path is divided. Everything else is the storage's.
    #[tokio::test]
    async fn the_projects_pages_cannot_be_changed_through_the_storage() {
        let site = Site::new().await;
        site.write("public/guide/index.html", "home");
        let server = site.start(&[]).unwrap();
        let refused = |result: Result<(), StorageError>| {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("change it there"), "{error}");
        };
        for (folder, key) in [
            (SITE_STORAGE_FOLDER, "guide/index.html"),
            ("wafer-run/web", "site/guide/index.html"),
            ("wafer-run/web/site/guide", "index.html"),
        ] {
            refused(server.put(folder, key, b"x", "text/html").await);
            let body = InputStream::from_bytes(b"x".to_vec());
            refused(server.put_streaming(folder, key, body, "text/html").await);
            refused(server.delete(folder, key).await);
            assert_eq!(server.get(folder, key).await.unwrap().0, b"home");
        }
        refused(server.create_folder(SITE_STORAGE_FOLDER, false).await);
        for folder in [
            SITE_STORAGE_FOLDER,
            "wafer-run/web",
            "wafer-run/web/site/guide",
        ] {
            refused(server.delete_folder(folder).await);
        }
        server
            .put("wafer-run/web/other", "a.txt", b"a", "text/plain")
            .await
            .unwrap();
        assert_eq!(
            keys(&server, "wafer-run/web", ListOptions::default()).await,
            ["other/a.txt", "site/guide/index.html"]
        );
        let folders = server.list_folders().await.unwrap();
        assert_eq!(folders.len(), 1);

        for folder in ["wafer-run/web/sites", "impresspress/files"] {
            server
                .put(folder, "a.txt", b"a", "text/plain")
                .await
                .unwrap();
            assert_eq!(site.storage.get(folder, "a.txt").await.unwrap().0, b"a");
            assert_eq!(
                keys(&server, folder, ListOptions::default()).await,
                ["a.txt"]
            );
        }
    }

    /// The server's own files do not lie among the pages, whether they are
    /// there or not yet, and by whatever way their paths lead there. Pages in
    /// the storage folder are pages like any other.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_servers_files_among_the_pages_are_refused() {
        use std::os::unix::fs::symlink;

        let site = Site::new().await;
        site.write("public/index.html", "home");
        site.write("public/kept.env", "A=b");
        let project = site.around.path();
        for (target, link) in [
            ("public/files", "later"),
            ("later/deeper", "links"),
            ("public", "pages"),
            ("../elsewhere", "public/out"),
        ] {
            symlink(target, project.join(link)).unwrap();
        }
        let pages = Pages::new(page_folder(project).unwrap(), Vec::new()).unwrap();
        let refuse = |path: &str| pages.refuse(project, &[project.join(path)]);
        for path in [
            "public",
            "public/kept.env",
            "public/data/site.db",
            "none/../public/site.db",
            "pages/site.db",
            "later",
            "links/site.db",
            // It leads out, and has its lock file beside it.
            "public/out",
        ] {
            let error = refuse(path).unwrap_err().to_string();
            assert!(error.contains(" is in ") && error.contains(path), "{error}");
        }
        for path in [
            "storage",
            "data/site.db",
            "publicity/site.db",
            "public/../a.db",
        ] {
            refuse(path).unwrap();
        }

        let site = Site::new().await;
        site.write("storage/pages/index.html", "home");
        symlink("storage/pages", site.around.path().join("public")).unwrap();
        let server = site.start(&[]).unwrap();
        assert_eq!(page(&server, "index.html").await.unwrap(), "home");
    }

    /// The pages have a folder of their own: with the project's, or one above
    /// it, everything in the project would be a page.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_projects_own_folder_is_no_folder_of_pages() {
        for target in [".", ".."] {
            let site = Site::new().await;
            let project = site.around.path();
            std::os::unix::fs::symlink(target, project.join("public")).unwrap();
            let error = site.start(&[]).err().unwrap().to_string();
            assert!(error.contains("the project's own folder is in "), "{error}");
        }
        let site = Site::new().await;
        let error = site.start(&[(".", "all")]).err().unwrap().to_string();
        assert!(error.contains("the project's own folder is in "), "{error}");
    }

    /// Only a file that is not there is a missing page. A file or folder that
    /// the server may not read is an error, whose answer names no path, and
    /// stops the start when it is one that the project names.
    #[cfg(unix)]
    #[tokio::test]
    async fn pages_that_cannot_be_read_are_errors() {
        use std::os::unix::fs::PermissionsExt;

        let site = Site::new().await;
        site.write("public/index.html", "home");
        site.write("public/closed/a.html", "a");
        site.write("banner.txt", "hello");
        let mode = |file: &str, mode| {
            let file = site.around.path().join(file);
            fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
        };
        let server = site.start(&[]).unwrap();
        mode("public/closed", 0o000);
        mode("public/index.html", 0o000);
        let captured = |error: StorageError| {
            let error = error.to_string();
            assert!(error.contains("the page could not be read"), "{error}");
        };
        for key in ["closed/a.html", "index.html"] {
            let logged = impresspress_core::test_support::CapturedEvents::install();
            captured(server.get(SITE_STORAGE_FOLDER, key).await.err().unwrap());
            let file = site.around.path().join("public").join(key);
            assert!(
                logged.events().iter().any(|event| {
                    event.level == tracing::Level::ERROR
                        && event.fields["path"] == file.display().to_string()
                        && event.fields["error"].contains("denied")
                }),
                "{key}: {:?}",
                logged.events()
            );
        }
        let all = ListOptions::default();
        captured(server.list(SITE_STORAGE_FOLDER, &all).await.err().unwrap());
        assert_eq!(page(&server, "none.html").await, None);

        // Neither its names alone nor what they are alone is enough.
        for closed in [0o000, 0o400, 0o100] {
            mode("public", closed);
            let error = format!("{:#}", site.start(&[]).err().unwrap());
            assert!(
                error.contains("public") && error.contains("denied"),
                "{error}"
            );
        }
        mode("public", 0o700);
        mode("public/closed", 0o700);
        mode("banner.txt", 0o000);
        let error = site.start(&[("banner.txt", "a.txt")]).err().unwrap();
        assert!(format!("{error:#}").contains("denied"), "{error:#}");

        let site = Site::new().await;
        std::os::unix::fs::symlink("public", site.around.path().join("public")).unwrap();
        let error = format!("{:#}", site.start(&[]).err().unwrap());
        assert!(error.contains("public"), "{error}");
    }
}
