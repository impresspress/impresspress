#![cfg(feature = "site")]
//! A server that is a site of pages: `start_native`, the boot `run` performs
//! before it serves, with `site::hooks()`, and requests to its open port.

use std::{
    collections::{BTreeSet, HashMap},
    net::SocketAddr,
    sync::Arc,
};

use impresspress_core::{
    blocks::{
        all_block_infos,
        site::{
            config, store,
            versions::{self, FileEntry, NotPublished},
            SiteBlock, SiteShared,
        },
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

    /// What a browser gets at `path`, without following it anywhere.
    async fn page(&self, path: &str) -> (u16, String) {
        let answer = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a client")
            .get(format!("http://{}{path}", self.address))
            .header("accept", "text/html,*/*;q=0.8")
            .send()
            .await
            .expect("the server answers");
        let status = answer.status().as_u16();
        (status, answer.text().await.expect("read the answer"))
    }
}

/// The site block, with one address more: it publishes 100 pages and a page for
/// what is not there, as the block does, and says what came of it.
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
            path: match n {
                0 => "404.html".to_string(),
                n => format!("page-{n}.html"),
            },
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
        only_blocks: Some(site::BLOCKS),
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
    for address in ["/b/dev", "/b/auth/login", "/b/admin"] {
        let no_page = (404, NO_PAGE.to_string());
        assert_eq!(server.page(address).await, no_page, "{address}");
    }
    server.wafer.shutdown().await;
}

/// The answer below `/b/` where nothing is, whatever the site has.
const NO_PAGE: &str = "There is no page at this address.";

/// A live site has its pages, the contact form, `/health` and the form's
/// styles. The addresses of accounts, administration, inspector, shop and
/// portal are the plain 404 of an address nothing has ever had: everything
/// below `/b/` is the program's, so the site's own page for what is not there
/// answers only outside it.
#[tokio::test]
async fn a_live_site_answers_for_nothing_else() {
    let site = Server::start(&[(config::MAX_FILES_KEY, "101")], publisher()).await;
    assert_eq!(site.page("/publish").await, (200, "Ok(Ok(1))".into()));

    assert_eq!(site.page("/page-1").await, (200, "one page".into()));
    assert_eq!(site.page("/health").await.0, 200);
    assert_eq!(site.page("/b/contact/form.js").await.0, 200);
    let (status, form) = site.page("/b/contact/form").await;
    assert_eq!(status, 200);
    let styles: Vec<_> = form
        .split('"')
        .filter(|part| part.starts_with("/b/static/"))
        .collect();
    assert!(!styles.is_empty(), "{form}");
    for address in styles {
        assert_eq!(site.page(address).await.0, 200, "{address}");
    }

    let no_page = (404, NO_PAGE.to_string());
    for address in [
        "/b/auth/login",
        "/b/auth/signup",
        "/b/admin",
        "/b/admin/",
        "/b/admin/users",
        "/b/inspector",
        "/b/inspector/ui",
        "/b/products",
        "/b/products/",
        "/b/userportal",
        "/b/userportal/",
        "/b/nothing",
    ] {
        assert_eq!(site.page(address).await, no_page, "{address}");
    }
    // Every address that another block of this build declares.
    let others = all_block_infos();
    let others = others
        .iter()
        .filter(|block| !site::BLOCKS.contains(&block.name.as_str()))
        .flat_map(|block| &block.endpoints);
    let addresses: BTreeSet<String> = others
        .map(|endpoint| endpoint.path.replace(['{', '}'], ""))
        .collect();
    for shown in ["/b/auth/login", "/b/admin/users", "/b/products"] {
        let found = addresses.iter().any(|address| address.starts_with(shown));
        assert!(found, "{shown} is an address of this build");
    }
    for address in &addresses {
        let (status, answer) = site.page(address).await;
        assert!(
            status == 404 && answer.contains(NO_PAGE),
            "{address}: {status} {answer}"
        );
    }

    let own = (404, "one page".to_string());
    for address in ["/nothing", "/login", "/admin"] {
        assert_eq!(site.page(address).await, own, "{address}");
    }
    site.wafer.shutdown().await;
}
