//! The deployment's own site: which directory it is, and where it lands.
//!
//! One answer for every server target. `wafer-run/web` serves the `/**`
//! fallback (and `/` itself when `WAFER_RUN_SHARED__HAS_LANDING_PAGE` is
//! true) from the storage folder [`SITE_STORAGE_FOLDER`], so each flow puts
//! the directory [`find_frontend_dir`] picks exactly there:
//!
//! * native (`sealed × native`, `embed × native`): copied into
//!   [`native_site_dir`], the folder inside the storage root the project's
//!   native server is configured with;
//! * Cloudflare (`embed × cloudflare`): staged under the logical key prefix
//!   [`SITE_STORAGE_FOLDER`] in the R2 release set
//!   (`helpers::cloudflare::assets::stage`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
pub use impresspress_core::flows::SITE_STORAGE_FOLDER;

/// The site source directories, relative to the repo root, in priority order.
pub const FRONTEND_DIRS: &[&str] = &["frontend/build", "public"];

/// Return the first frontend directory found under `repo_root`, in priority
/// order: `frontend/build/`, then `public/`. Returns `None` if neither exists.
pub fn find_frontend_dir(repo_root: &Path) -> Option<PathBuf> {
    FRONTEND_DIRS
        .iter()
        .map(|rel| repo_root.join(rel))
        .find(|p| p.is_dir())
}

/// Where the project's native server reads the site from: the folder
/// [`SITE_STORAGE_FOLDER`] in its storage root. `None` when it keeps its files
/// somewhere other than on this disk.
///
/// The settings are the server's own, read the way it reads them: this loads
/// the project's env file into the process environment, so what is started
/// afterwards inherits it.
pub fn native_site_dir(repo_root: &Path) -> Result<Option<PathBuf>> {
    impresspress_native::load_dotenv(repo_root).context("the env file cannot be loaded")?;
    let infra = impresspress_native::InfraConfig::from_env(repo_root)
        .context("read the IMPRESSPRESS_* infrastructure config")?;
    let on_disk = infra.storage_type == "local";
    Ok(on_disk.then(|| Path::new(&infra.storage_root).join(SITE_STORAGE_FOLDER)))
}

/// Copy the site (if the repo has one) into [`native_site_dir`], and return
/// that folder. The one native half of this module, shared by both native
/// flows. A site that the server would read from somewhere else is not copied,
/// and the output says so.
pub fn stage_native_site(repo_root: &Path) -> Result<Option<PathBuf>> {
    let site = find_frontend_dir(repo_root);
    let dir = native_site_dir(repo_root)?;
    match (&site, &dir) {
        (Some(src), Some(dst)) => copy_tree(src, dst)
            .with_context(|| format!("copy {} to {}", src.display(), dst.display()))?,
        (Some(src), None) => eprintln!(
            "{}: not copied, because IMPRESSPRESS_STORAGE_TYPE does not keep files on this disk; \
             the server reads the site from the folder {SITE_STORAGE_FOLDER} of its storage, so \
             put it there yourself",
            src.display()
        ),
        (None, _) => {}
    }
    Ok(dir)
}

/// Recursively copy `src` into `dst`. Creates `dst` if missing.
pub fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}
