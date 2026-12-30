#![cfg(feature = "site")]
//! What a server that is a site of pages is made of: the settings of the site
//! block, and nothing of the sandbox's editing. Which addresses it has is in
//! `site_addresses.rs`.

use impresspress_core::blocks::site::{config, SiteBlock};
use impresspress_server::site;

mod live_site;
use live_site::{publisher, Server, NO_PAGES_YET};

#[tokio::test]
async fn a_setting_in_the_environment_reaches_the_block() {
    // One more than a site can have without a setting.
    let files = || {
        let pages = (0..101).map(|n| (format!("page-{n}.html"), "one page"));
        publisher(pages.collect())
    };
    let folder = tempfile::tempdir().expect("a folder");
    let setting = [(config::MAX_FILES_KEY, "101")];
    let set = Server::start(folder.path(), &setting, files()).await;
    assert_eq!(set.page("/publish").await, (200, "Ok(Ok(1))".into()));
    assert_eq!(set.page("/page-100").await, (200, "one page".into()));
    set.stop().await;

    let folder = tempfile::tempdir().expect("a folder");
    let unset = Server::start(folder.path(), &[], files()).await;
    let (_, answer) = unset.page("/publish").await;
    assert!(answer.contains("Refused"), "{answer}");
    unset.stop().await;
}

#[tokio::test]
async fn the_sandboxs_editing_is_not_in_a_live_site() {
    let folder = tempfile::tempdir().expect("a folder");
    let server = Server::start(folder.path(), &[], site::hooks()).await;
    let (status, page) = server.page("/").await;
    assert_eq!(status, 404);
    assert!(page.contains(NO_PAGES_YET), "{page}");

    let blocks = server.wafer.block_names();
    assert!(blocks.iter().any(|name| name == SiteBlock::BLOCK_NAME));
    let editing: Vec<_> = blocks
        .iter()
        .filter(|name| name.starts_with("impresspress/dev"))
        .collect();
    assert_eq!(editing, Vec::<&String>::new());
    assert_eq!(server.page("/b/dev").await.0, 404);
    server.stop().await;
}
