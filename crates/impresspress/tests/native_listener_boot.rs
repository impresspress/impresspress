//! A native server whose HTTP listener cannot start does not boot.
//!
//! The listener is the block that opens the port. Its `Init` validates the
//! `IMPRESSPRESS_*` listener settings, and its `Start` opens the port. A
//! failure of either, as of any other block's, ends the start with the
//! reason: a process that went on would report itself started and serve
//! nothing. This drives the binary's own boot with a setting the listener
//! refuses (`build_native_runtime`, `register_http_listener`, `boot_native`)
//! and with a port that is taken (`start_native`, and the binary itself).

use std::{
    collections::HashMap,
    net::TcpListener,
    path::Path,
    sync::{Arc, Mutex},
};

use impresspress_core::test_support::SERVER_PATIENCE;
use impresspress_native::{register_http_listener, InfraConfig, ListenerEnv};
use impresspress_server::{
    boot_native, build_native_runtime, start_native, AppHooks, IMPRESSPRESS_LISTENER_FLOW,
};
use wafer_run::{
    context::Context, BlockInfo, ErrorCode, InputStream, LifecycleEvent, LifecycleType, Message,
    OutputStream, WaferError,
};

fn infra_for(
    listen: &str,
    db_path: &Path,
    storage_root: &Path,
    listener: ListenerEnv,
) -> InfraConfig {
    InfraConfig {
        listen: listen.to_string(),
        db_type: wafer_sql_utils::Backend::Sqlite,
        db_path: db_path
            .to_str()
            .expect("db path is valid utf-8")
            .to_string(),
        db_url: None,
        storage_type: "local".to_string(),
        storage_root: storage_root
            .to_str()
            .expect("storage root is valid utf-8")
            .to_string(),
        model_cache_dir: "data/models".to_string(),
        listener,
    }
}

async fn boot_with(listener: ListenerEnv) -> anyhow::Result<()> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("listener_boot.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let infra = infra_for("127.0.0.1:0", &db_path, &storage_root, listener);
    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    let mut wafer = build_native_runtime(
        &infra,
        database,
        &HashMap::new(),
        Default::default(),
        AppHooks::none(),
    )
    .await
    .expect("build impresspress runtime");
    register_http_listener(&mut wafer, &infra.listen, "site-main", &infra.listener);
    boot_native(&mut wafer).await.map(|_| ())
}

#[tokio::test]
async fn a_listener_setting_the_listener_refuses_fails_the_boot() {
    let error = boot_with(ListenerEnv {
        max_connections: Some("0".into()),
        ..Default::default()
    })
    .await
    .expect_err("a listener that cannot start must fail the boot");
    let message = format!("{error:#}");
    assert!(message.contains("refusing to start"), "{message}");
    assert!(message.contains("`wafer-run/http-listener`"), "{message}");
    assert!(message.contains("max_connections"), "{message}");
}

#[tokio::test]
async fn the_default_listener_boots() {
    boot_with(ListenerEnv::default())
        .await
        .expect("the listener starts on its defaults");
}

const RECORDER: &str = "test/recorder";

/// A block of the application's own. It records the lifecycle events it is
/// sent and answers its `Start` with `start`.
struct Recorder {
    start: Result<(), WaferError>,
    events: Arc<Mutex<Vec<LifecycleType>>>,
}

#[wafer_block::wafer_async_trait]
impl wafer_run::Block for Recorder {
    fn info(&self) -> BlockInfo {
        BlockInfo::new(
            RECORDER,
            "0.0.1",
            "http-handler@v1",
            "records its lifecycle",
        )
    }

    async fn lifecycle(&self, _ctx: &dyn Context, event: LifecycleEvent) -> Result<(), WaferError> {
        self.events
            .lock()
            .expect("the events")
            .push(event.event_type);
        match event.event_type {
            LifecycleType::Start => self.start.clone(),
            LifecycleType::Init | LifecycleType::Stop => Ok(()),
        }
    }

    async fn handle(&self, _ctx: &dyn Context, _msg: Message, _input: InputStream) -> OutputStream {
        OutputStream::respond(Vec::new())
    }
}

/// Start a server on `listen` with a [`Recorder`] that answers its `Start`
/// with `start`, and require that this fails. The reason, after checking that
/// the blocks were stopped again.
async fn refused_start(listen: &str, start: Result<(), WaferError>) -> String {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("listener_start.sqlite3");
    let storage_root = tmp.path().join("storage");
    std::fs::create_dir_all(&storage_root).expect("create storage root");
    let infra = infra_for(listen, &db_path, &storage_root, ListenerEnv::default());
    let database = impresspress_native::make_database_service(infra.db_type, &infra.db_path, None)
        .await
        .expect("construct sqlite database service");
    let events = Arc::default();
    let recorder = Arc::new(Recorder {
        start,
        events: Arc::clone(&events),
    });
    let hooks = AppHooks {
        pages: Default::default(),
        register_blocks: Box::new(move |builder| Ok(builder.extra_block(RECORDER, recorder))),
        register_post_build: Box::new(|_, _| Ok(())),
    };
    let started = start_native(
        &infra,
        database,
        &HashMap::new(),
        Default::default(),
        IMPRESSPRESS_LISTENER_FLOW,
        hooks,
    )
    .await;
    let error = format!("{:#}", started.err().expect("the start fails"));
    assert_eq!(
        *events.lock().expect("the events"),
        [
            LifecycleType::Init,
            LifecycleType::Start,
            LifecycleType::Stop
        ],
        "{error}"
    );
    error
}

#[tokio::test]
async fn a_port_that_is_taken_fails_the_start() {
    let taken = TcpListener::bind("127.0.0.1:0").expect("open a port");
    let address = taken.local_addr().expect("its address").to_string();
    let error = refused_start(&address, Ok(())).await;
    assert!(error.contains("`wafer-run/http-listener`"), "{error}");
    assert!(error.contains(&address), "{error}");
}

#[tokio::test]
async fn a_block_that_does_not_start_fails_the_start() {
    let reason = WaferError::new(ErrorCode::Unavailable, "its queue is not there");
    let error = refused_start("127.0.0.1:0", Err(reason)).await;
    assert!(error.contains("`test/recorder`"), "{error}");
    assert!(error.contains("its queue is not there"), "{error}");
}

/// The program ends, and its error output says why: a service manager that
/// watches it sees it stop.
#[tokio::test]
async fn the_program_exits_when_its_port_is_taken() {
    let taken = TcpListener::bind("127.0.0.1:0").expect("open a port");
    let address = taken.local_addr().expect("its address").to_string();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    // Where the search for a surrounding Cargo package stops.
    std::fs::create_dir(root.join(".git")).expect("create .git");

    let program = tokio::process::Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .arg("serve")
        .current_dir(root)
        .env("IMPRESSPRESS_LISTEN", &address)
        .env("IMPRESSPRESS_DB_PATH", root.join("impresspress.db"))
        .env("IMPRESSPRESS_STORAGE_ROOT", root.join("storage"))
        .env("IMPRESSPRESS_MODEL_CACHE_DIR", root.join("models"))
        .kill_on_drop(true)
        .output();
    let ended = tokio::time::timeout(SERVER_PATIENCE, program)
        .await
        .expect("the program ends")
        .expect("run the program");
    let error = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.code(), Some(1), "{error}");
    assert!(error.contains(&address), "{error}");
}
