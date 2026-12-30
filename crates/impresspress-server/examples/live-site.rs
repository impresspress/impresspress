//! A site of pages, published by its owner, on this computer.
//!
//! `cargo run -p impresspress-server --features site --example live-site`
//! starts it in the current folder and logs the address to open. Its database
//! and files go to `data/` there. An argument is the address to listen on, in
//! the place of `127.0.0.1:8090`.

use impresspress_server::site::{start, Start};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let listen = std::env::args().nth(1);
    start(Start {
        folder: std::env::current_dir()?,
        listen: listen.unwrap_or_else(|| "127.0.0.1:8090".to_string()),
    })
    .await
}
