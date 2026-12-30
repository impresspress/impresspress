#![cfg(feature = "site")]
//! A server that is a site of pages: `start_native`, the boot `run` performs
//! before it serves, with `site::hooks()`, and requests to its open port.

use std::{collections::HashMap, net::SocketAddr, sync::Arc};

use impresspress_core::{
    blocks::site::{
        config, store,
        versions::{self, FileEntry, NotPublished},
        SiteBlock, SiteShared,
    },
    flows::site_main,
    test_support::CapturedEvents,
    util::sha256_hex,
};
use impresspress_native::{InfraConfig, ListenerEnv};
use impresspress_server::{site, start_native, AppHooks, IMPRESSPRESS_LISTENER_FLOW};
use wafer_run::{
    context::Context, Block, BlockInfo, InputStream, LifecycleEvent, Message, OutputStream, Wafer,
    WaferError,
};

struct Server {
    address: SocketAddr,
    wafer: Arc<Wafer>,
    _folder: tempfile::TempDir,
}

impl Server {
    async fn start(env: &[(&str, &str)], hooks: AppHooks) -> Self {
        let folder = tempfile::tempdir().expect("tempdir");
        let storage = folder.path().join("storage");
        std::fs::create_dir_all(&storage).expect("create the storage root");
        let database = folder.path().join("site.sqlite3");
        let infra = InfraConfig {
            listen: "127.0.0.1:0".to_string(),
            db_type: wafer_sql_utils::Backend::Sqlite,
            db_path: database.to_str().expect("utf-8").to_string(),
            db_url: None,
            storage_type: "local".to_string(),
            storage_root: storage.to_str().expect("utf-8").to_string(),
            model_cache_dir: "data/models".to_string(),
            listener: ListenerEnv::default(),
        };
        let service =
            impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
                .await
                .expect("open the database");
        let env: HashMap<String, String> = env
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        let logged = CapturedEvents::install();
        let wafer = start_native(
            &infra,
            service,
            &env,
            Default::default(),
            IMPRESSPRESS_LISTENER_FLOW,
            hooks,
        )
        .await
        .expect("the server starts");
        Self {
            address: logged.listening_address().expect("the server listens"),
            wafer,
            _folder: folder,
        }
    }

    async fn page(&self, path: &str) -> (u16, String) {
        let answer = reqwest::get(format!("http://{}{path}", self.address))
            .await
            .expect("the server answers");
        let status = answer.status().as_u16();
        (status, answer.text().await.expect("read the answer"))
    }
}

/// The site block, with one address more: it publishes 101 files as the block
/// does and says what came of it.
struct Publisher {
    site: SiteBlock,
}

const FILES: usize = 101;

async fn publish(ctx: &dyn Context) -> Result<Result<i64, NotPublished>, WaferError> {
    let shared = SiteShared::default();
    let content = b"one page";
    let sha256 = sha256_hex(content);
    store::put(ctx, &shared, &sha256, content).await?;
    let files = (0..FILES)
        .map(|n| FileEntry {
            path: format!("page-{n}.html"),
            sha256: sha256.clone(),
            size: content.len() as u64,
        })
        .collect();
    let published = versions::publish(ctx, &shared, 0, files).await?;
    Ok(published.map(|version| version.number))
}

#[wafer_block::wafer_async_trait]
impl Block for Publisher {
    fn info(&self) -> BlockInfo {
        self.site.info()
    }

    async fn lifecycle(&self, ctx: &dyn Context, event: LifecycleEvent) -> Result<(), WaferError> {
        self.site.lifecycle(ctx, event).await
    }

    async fn handle(&self, ctx: &dyn Context, msg: Message, input: InputStream) -> OutputStream {
        if msg.path() == "/publish" {
            return OutputStream::respond(format!("{:?}", publish(ctx).await).into_bytes());
        }
        self.site.handle(ctx, msg, input).await
    }
}

fn publisher() -> AppHooks {
    AppHooks {
        register_blocks: Box::new(|builder| {
            let block = Publisher {
                site: SiteBlock::new(),
            };
            let routes = site_main::routes_with_site_at(SiteBlock::BLOCK_NAME);
            Ok(builder
                .extra_block(SiteBlock::BLOCK_NAME, Arc::new(block))
                .final_block_config("wafer-run/router", serde_json::json!({ "routes": routes })))
        }),
        ..AppHooks::none()
    }
}

#[tokio::test]
async fn a_setting_in_the_environment_reaches_the_block() {
    let set = Server::start(&[(config::MAX_FILES_KEY, "101")], publisher()).await;
    assert_eq!(set.page("/publish").await, (200, "Ok(Ok(1))".into()));
    assert_eq!(set.page("/page-100").await, (200, "one page".into()));
    set.wafer.shutdown().await;

    let unset = Server::start(&[], publisher()).await;
    let (_, answer) = unset.page("/publish").await;
    assert!(answer.contains("Refused"), "{answer}");
    unset.wafer.shutdown().await;
}

#[tokio::test]
async fn the_sandboxs_editing_is_not_in_a_live_site() {
    let server = Server::start(&[], site::hooks()).await;
    let (status, page) = server.page("/").await;
    assert_eq!(status, 404);
    assert!(page.contains("This site has no pages yet."), "{page}");

    let blocks = server.wafer.block_names();
    assert!(blocks.iter().any(|name| name == SiteBlock::BLOCK_NAME));
    let editing: Vec<_> = blocks
        .iter()
        .filter(|name| name.starts_with("impresspress/dev"))
        .collect();
    assert_eq!(editing, Vec::<&String>::new());
    assert_eq!(server.page("/b/dev").await.0, 404);
    server.wafer.shutdown().await;
}
