//! A server that is a site of pages, for the tests of one: `start_native`, the
//! boot `run` performs before it serves, on a folder that can be started again,
//! and requests to its open port.
//!
//! Included with `mod live_site;`; without a `main.rs` it is no test of its own.

use std::{collections::HashMap, net::SocketAddr, path::Path, sync::Arc};

use impresspress_core::{
    blocks::site::{
        store,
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

/// What a site without a version says at each of its own addresses.
pub const NO_PAGES_YET: &str = "This site has no pages yet.";

/// Where the site in `folder` keeps its files.
pub fn storage_of(folder: &Path) -> std::path::PathBuf {
    folder.join("storage")
}

pub struct Server {
    address: SocketAddr,
    pub wafer: Arc<Wafer>,
}

impl Server {
    /// Start on what an earlier start left in `folder`.
    pub async fn start(folder: &Path, env: &[(&str, &str)], hooks: AppHooks) -> Self {
        let storage = storage_of(folder);
        std::fs::create_dir_all(&storage).expect("create the storage root");
        let database = folder.join("site.sqlite3");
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
        }
    }

    /// The answer to `method path`, without following it anywhere.
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> reqwest::Response {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a client");
        let method = method.parse().expect("a method");
        let mut request = client.request(method, format!("http://{}{path}", self.address));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = request.body(body.to_string()).send().await;
        answer.expect("the server answers")
    }

    /// What a browser gets at `path`.
    pub async fn page(&self, path: &str) -> (u16, String) {
        let headers = [("accept", "text/html,*/*;q=0.8")];
        let answer = self.send("GET", path, &headers, "").await;
        let status = answer.status().as_u16();
        (status, answer.text().await.expect("read the answer"))
    }

    pub async fn stop(self) {
        self.wafer.shutdown().await;
    }
}

/// A file of a site: its path, and what is in it.
pub type File = (String, &'static str);

/// The site block, with one address more: `/publish` publishes `files`, as the
/// block does, and says what came of it.
struct Publisher {
    site: SiteBlock,
    files: Vec<File>,
}

async fn publish(
    ctx: &dyn Context,
    files: &[File],
) -> Result<Result<i64, NotPublished>, WaferError> {
    let shared = SiteShared::default();
    let mut entries = Vec::new();
    for (path, content) in files {
        let content = content.as_bytes();
        let sha256 = sha256_hex(content);
        store::put(ctx, &shared, &sha256, content).await?;
        entries.push(FileEntry {
            path: path.clone(),
            sha256,
            size: content.len() as u64,
        });
    }
    let base = versions::live(ctx).await?.map_or(0, |live| live.number);
    let published = versions::publish(ctx, &shared, base, entries).await?;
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
            return OutputStream::respond(
                format!("{:?}", publish(ctx, &self.files).await).into_bytes(),
            );
        }
        self.site.handle(ctx, msg, input).await
    }
}

/// [`site::hooks`] with a [`Publisher`] of `files` as the site.
pub fn publisher(files: Vec<File>) -> AppHooks {
    AppHooks {
        register_blocks: Box::new(move |builder| {
            let block = Publisher {
                site: SiteBlock::new(),
                files,
            };
            let routes = site_main::routes_with_site_at(SiteBlock::BLOCK_NAME);
            Ok(builder
                .extra_block(SiteBlock::BLOCK_NAME, Arc::new(block))
                .final_block_config("wafer-run/router", serde_json::json!({ "routes": routes })))
        }),
        only_blocks: Some(site::BLOCKS),
        ..AppHooks::none()
    }
}
