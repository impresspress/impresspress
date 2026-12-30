//! A site of pages, published by its owner, on this computer.
//!
//! `cargo run -p impresspress-server --features site --example live-site`
//! starts it in the current folder and logs the address to open. Its database
//! and files go to `data/` there.

use impresspress_server::{run, site, IMPRESSPRESS_LISTENER_FLOW};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let folder = std::env::current_dir()?;
    run(&folder, IMPRESSPRESS_LISTENER_FLOW, site::hooks(), None).await
}
