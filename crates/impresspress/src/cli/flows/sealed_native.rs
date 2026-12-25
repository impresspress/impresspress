//! Sealed × native: prebuilt server bin already on PATH (this CLI binary).
//! `build` builds the project's blocks. `serve` does the same, then boots the
//! in-process server using cwd's .env via `impresspress_server::run`, which
//! serves the project's pages from their folder; `--port` replaces the port of
//! its `IMPRESSPRESS_LISTEN` address.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::cli::{config, helpers::blocks};

pub async fn build(repo_root: &Path, _release: bool) -> Result<()> {
    prepare(repo_root).await?;
    println!("ready: run `impresspress serve`");
    Ok(())
}

/// Build the project's blocks, and return the overlays its `impresspress.toml`
/// lays over its pages: files and folders, each with its path in the site.
async fn prepare(repo_root: &Path) -> Result<Vec<(PathBuf, String)>> {
    // A malformed `impresspress.toml` fails the build here, before any work;
    // only an absent file means "no overlays".
    let cfg = config::find_and_load(repo_root)?;

    // wafer build per block. The server loads them with the feature `wasm`
    // of `impresspress-core`, which this program is built without.
    if !blocks::discover_blocks(repo_root)?.is_empty() {
        eprintln!(
            "blocks/: this program does not run the blocks in this folder; an app that embeds \
             `impresspress-server` does, with the feature `wasm` of `impresspress-core`"
        );
    }
    blocks::build_all(repo_root).await?;

    let overlays = cfg.into_iter().flat_map(|(cfg, root)| {
        let overlays = cfg.assets.overlay.into_iter();
        overlays.map(move |overlay| (root.join(overlay.from), overlay.to))
    });
    Ok(overlays.collect())
}

pub async fn serve(repo_root: &Path, _release: bool, port: Option<u16>) -> Result<()> {
    let overlays = prepare(repo_root).await?;
    impresspress_server::run_with_overlays(
        repo_root,
        impresspress_server::IMPRESSPRESS_LISTENER_FLOW,
        impresspress_server::AppHooks::none(),
        port,
        overlays,
    )
    .await
}
