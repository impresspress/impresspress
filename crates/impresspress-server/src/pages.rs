//! The project's own pages, read where they are.
//!
//! `wafer-run/web` serves them from the storage folder
//! [`SITE_STORAGE_FOLDER`]. On a native server that folder is not in the
//! storage: a service in front of it ([`Pages::in_front_of`]) answers for the folder
//! from the project's files, and hands every other request on.

use std::{
    collections::BTreeMap,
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
pub fn page_folder(project: &Path) -> Option<PathBuf> {
    PAGE_FOLDERS
        .iter()
        .map(|folder| project.join(folder))
        .find(|folder| folder.is_dir())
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
        sources.extend(folder.iter().map(|folder| (folder.clone(), String::new())));
        for (from, to) in overlays {
            let lay = || format!("lay {} over the pages at {to:?}", from.display());
            let is_folder = std::fs::metadata(&from).with_context(lay)?.is_dir();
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
                let there = below_path(&page, at).and_then(|rest| find(below, rest));
                if there.is_some_and(|there| there.is_dir() != is_folder) {
                    bail!("{}: a file and a folder cannot have the same path", lay());
                }
            }
            sources.push((from, page));
        }
        Ok(Self { folder, sources })
    }

    /// `storage` with these pages in front of it. `private` are the server's
    /// own files and folders, which may not lie among the pages.
    pub(crate) fn in_front_of(
        self,
        storage: Arc<dyn StorageService>,
        private: &[&str],
    ) -> Result<Arc<dyn StorageService>> {
        if self.sources.is_empty() {
            tracing::info!(
                "the project has no pages' folder; its pages are the ones in the storage"
            );
            return Ok(storage);
        }
        for (source, _) in &self.sources {
            let real = source
                .canonicalize()
                .with_context(|| format!("find {}", source.display()))?;
            for private in private {
                // One that does not exist holds nothing.
                if Path::new(private)
                    .canonicalize()
                    .is_ok_and(|private| private.starts_with(&real))
                {
                    bail!(
                        "{private} is in {}, whose files anybody can read as pages: move it out \
                         of there",
                        source.display()
                    );
                }
            }
        }
        let sources: Vec<_> = self.sources.iter().map(|(from, _)| from).collect();
        tracing::info!(folders = ?sources, "the project's pages are served from their files");
        Ok(Arc::new(PagesInFront {
            pages: self,
            storage,
        }))
    }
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

/// The file or folder of the page path `page` in `source`. Links in it are
/// passed over, as in a Cloudflare deploy: they can lead out of the project.
fn find(source: &Path, page: &str) -> Option<PathBuf> {
    let mut path = source.to_owned();
    if page.is_empty() {
        return Some(path);
    }
    for name in page.split('/') {
        if !is_servable(name) {
            return None;
        }
        path.push(name);
        if std::fs::symlink_metadata(&path).ok()?.is_symlink() {
            return None;
        }
    }
    Some(path)
}

/// Whether `error` says that there is no such file.
fn is_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename
    )
}

/// The error of a read of `path`. The path is for the log alone: a visitor can
/// see an error's text.
fn failed(path: &Path, error: impl std::fmt::Display) -> StorageError {
    tracing::error!(path = %path.display(), %error, "could not read the project's pages");
    StorageError::Internal("the page could not be read".into())
}

fn info(key: &str, metadata: &std::fs::Metadata) -> ObjectInfo {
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
fn add(from: &Path, key: &str, found: &mut BTreeMap<String, ObjectInfo>) -> std::io::Result<()> {
    let metadata = std::fs::metadata(from)?;
    if metadata.is_file() {
        found.insert(key.to_owned(), info(key, &metadata));
    }
    if !metadata.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| is_servable(name)) else {
            continue;
        };
        if entry.file_type()?.is_symlink() {
            continue;
        }
        let key = match key {
            "" => name.to_owned(),
            folder => format!("{folder}/{name}"),
        };
        match add(&entry.path(), &key, found) {
            Err(error) if !is_absent(&error) => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

impl PagesInFront {
    /// The project's file for the storage path `path`.
    fn file(&self, path: &str) -> Option<PathBuf> {
        let page = in_site(path)?;
        self.pages
            .sources
            .iter()
            .rev()
            .filter_map(|(from, at)| find(from, below_path(page, at)?))
            .find(|file| file.is_file())
    }

    /// The object `key` in `folder` if it is a page of the project's, and
    /// `None` if the storage is the one to ask.
    async fn page(
        &self,
        folder: &str,
        key: &str,
    ) -> Result<Option<(Vec<u8>, ObjectInfo)>, StorageError> {
        let path = format!("{folder}/{key}");
        if let Some(file) = self.file(&path) {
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
        if its || self.file(path).is_some() {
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
                match add(&from, &at, &mut found) {
                    Err(error) if !is_absent(&error) => return Err(failed(&from, error)),
                    _ => {}
                }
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
            let root = self.around.path().join("storage");
            Pages::new(page_folder(self.around.path()), overlays)?
                .in_front_of(self.storage.clone(), &[root.to_str().unwrap()])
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
        assert_eq!(page_folder(project.path()), None);
        for folder in ["public", "frontend/build"] {
            let folder = project.path().join(folder);
            fs::create_dir_all(&folder).unwrap();
            assert_eq!(page_folder(project.path()), Some(folder));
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

    /// The server's own files do not lie among the pages, also through a link.
    /// Pages in the storage folder are pages like any other.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_servers_files_among_the_pages_are_refused() {
        use std::os::unix::fs::symlink;

        for target in ["storage", "."] {
            let site = Site::new().await;
            let around = site.around.path();
            symlink(around.join(target), around.join("public")).unwrap();
            let error = site.start(&[]).err().unwrap().to_string();
            assert!(error.contains("storage is in "), "{error}");
        }
        let site = Site::new().await;
        site.write("storage/pages/index.html", "home");
        let around = site.around.path();
        symlink(around.join("storage/pages"), around.join("public")).unwrap();
        let server = site.start(&[]).unwrap();
        assert_eq!(page(&server, "index.html").await.unwrap(), "home");
    }
}
