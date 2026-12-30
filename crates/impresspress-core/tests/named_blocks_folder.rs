//! What lies in the working directory of a runtime that names its blocks
//! (`ImpresspressBuilder::only_blocks`): a `wafer.lock` and the folders
//! `blocks/` and `flows/` bring blocks and flows that nobody named, so it
//! takes none of them. A runtime with every block takes them all, as before.
//!
//! One test in a binary of its own: the working directory and `HOME`, where
//! the cache of the locked blocks is, belong to the whole process.
//!
//! Compiled only with the `wasm` feature, without which no block is loaded
//! from a file. CI's `test-block-dev` job runs it.

#![cfg(feature = "wasm")]

use std::{path::Path, sync::Arc};

use impresspress_core::{
    builder::{fill_config_service, ImpresspressBuilder, RuntimeConfig},
    crypto::JwtSecret,
    test_support::{
        d1_shaped::{D1Shaped, Ledger},
        InMemoryStorageService,
    },
};
use wafer_core::{
    interfaces::network::service::{NetworkError, NetworkService, Request, Response},
    service_blocks::{config::EnvConfigService, logger::TracingLogger},
};
use wafer_run::Wafer;
use wafer_sql_utils::Backend;

/// `example/echo` 0.1.0, as `lockfile_e2e.rs` loads it.
const ECHO_WASM: &[u8] = include_bytes!("data/echo_block.wasm");
const ECHO: &str = "example/echo";
const FLOW: &str = "flow-of-the-folder";

struct NoNetwork;

#[wafer_block::wafer_async_trait]
impl NetworkService for NoNetwork {
    async fn do_request(&self, req: &Request) -> Result<Response, NetworkError> {
        Err(NetworkError::Other(format!("no network: {}", req.url)))
    }
}

/// The runtime of `names`, or of every block, built over a database in
/// `folder`.
fn built(folder: &Path, names: Option<&'static [&'static str]>) -> Wafer {
    let database = D1Shaped::open(&folder.join("site.sqlite3"), Arc::<Ledger>::default());
    let (builder, ()) = RuntimeConfig::new()
        .install(
            ImpresspressBuilder::new().database(Arc::new(database), Backend::Sqlite),
            |map| {
                (
                    fill_config_service(Arc::new(EnvConfigService::new()), map),
                    (),
                )
            },
        )
        .expect("install the config surfaces");
    let builder = builder
        .storage(Arc::new(InMemoryStorageService::new()))
        .network(Arc::new(NoNetwork))
        .logger(Arc::new(TracingLogger));
    let builder = match names {
        Some(names) => builder.only_blocks(names),
        None => {
            let secret = "folder-test-secret-0123456789abcdefghij".to_string();
            let crypto = wafer_block_crypto::service::Argon2JwtCryptoService::new(secret.clone());
            builder
                .crypto(Arc::new(crypto.expect("a crypto service")))
                .jwt_secret(JwtSecret::new(secret).expect("a usable secret"))
        }
    };
    builder.build().expect("the runtime builds")
}

fn write(file: &Path, content: impl AsRef<[u8]>) {
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("make the folder");
    std::fs::write(file, content).expect("write the file");
}

/// A `wafer.lock` that names the echo block, and the block in the cache below
/// the same folder.
fn lock_the_echo(folder: &Path) {
    let cache = folder.join(".wafer/cache/example/echo/0.1.0");
    write(&cache.join("echo.wasm"), ECHO_WASM);
    write(
        &cache.join("wafer.toml"),
        "[package]\norg = \"example\"\nname = \"echo\"\nversion = \"0.1.0\"\nabi = 1\n",
    );
    let digest = wafer_block::lockfile::sha256_hex(ECHO_WASM);
    let lock = format!(
        r#"version = 2

[[package]]
name = "example/echo"
version = "0.1.0"
sha256 = "{digest}"
wasm_sha256 = "{digest}"
source = "registry+https://example.test/registry"
"#
    );
    write(&folder.join("wafer.lock"), lock);
}

/// The echo block and a flow, as a deployment places its own.
fn place_the_echo(folder: &Path) {
    write(&folder.join("blocks/echo/target/block.wasm"), ECHO_WASM);
    let flow = serde_json::json!({
        "id": FLOW,
        "name": "A flow of the folder",
        "version": "0.1.0",
        "description": "",
        "steps": [{ "id": "echo", "block": ECHO }],
    });
    write(&folder.join("flows/echo.json"), flow.to_string());
}

#[test]
fn a_runtime_of_named_blocks_takes_nothing_from_its_folder() {
    // The lock and the folders bring the same block, so each has its own turn.
    for (fill, has_flow) in [
        (lock_the_echo as fn(&Path), false),
        (place_the_echo as fn(&Path), true),
    ] {
        let folder = tempfile::tempdir().expect("a folder");
        fill(folder.path());
        std::env::set_current_dir(folder.path()).expect("go to the folder");
        std::env::set_var("HOME", folder.path());
        std::env::remove_var("WAFER_LOCKFILE");
        let taken = |wafer: &Wafer| {
            let flows = wafer.flows_info();
            let flow = flows.iter().any(|flow| flow.id == FLOW);
            (wafer.has_block(ECHO), flow)
        };

        let every_block = built(folder.path(), None);
        assert_eq!(taken(&every_block), (true, has_flow));
        let named = built(folder.path(), Some(&["impresspress/system"]));
        assert_eq!(taken(&named), (false, false));

        // Out of the folder before it is deleted.
        std::env::set_current_dir(env!("CARGO_MANIFEST_DIR")).expect("go back");
    }
}
