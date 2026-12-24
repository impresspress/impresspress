//! `impresspress serve --port` reaches a native server, and that server
//! serves the project's own files.
//!
//! The sealed flow used to drop the flag, so the server bound whatever
//! `IMPRESSPRESS_LISTEN` said; the embedded flow dropped it too, though it
//! cannot honor it (the app's own binary chooses its address) and now
//! refuses it instead.

use std::{net::TcpListener, time::Duration};

use impresspress::cli::flows::{embed_native, sealed_native};
use impresspress_core::test_support::SERVER_PATIENCE;

/// A port nothing listens on right now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// The `.env` points the listener at `env_port`; `--port` names another one,
/// and the server must answer there.
#[tokio::test]
async fn sealed_native_serves_on_the_port_flag_keeping_the_env_host() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let env_port = free_port();
    let flag_port = free_port();
    assert_ne!(env_port, flag_port);
    let env = format!(
        "IMPRESSPRESS_DB_PATH={db}\n\
         IMPRESSPRESS_STORAGE_ROOT={storage}\n\
         IMPRESSPRESS_MODEL_CACHE_DIR={models}\n\
         IMPRESSPRESS_LISTEN=127.0.0.1:{env_port}\n",
        db = root.join("impresspress.db").display(),
        storage = root.join("storage").display(),
        models = root.join("models").display(),
    );
    std::fs::write(root.join(".env"), env).expect("write .env");

    let probe = async {
        let client = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{flag_port}/health");
        loop {
            if let Ok(response) = client.get(&url).send().await {
                return response.status();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let status = tokio::time::timeout(SERVER_PATIENCE, async {
        tokio::select! {
            served = sealed_native::serve(root, false, Some(flag_port)) => {
                panic!("the server stopped before answering on --port: {served:?}")
            }
            status = probe => status,
        }
    })
    .await
    .expect("nothing answered on the --port port");
    assert!(status.is_success(), "/health on --port answered {status}");
}

/// A site file is served under the address its name has, whatever the name
/// holds: a space is `%20` in the address, and a `%` that is part of the name
/// is `%25`.
///
/// This runs the program itself. `serve` loads its env file into the process
/// environment, where the other test's values are, so a second server needs a
/// process of its own.
#[tokio::test]
async fn a_file_with_a_space_in_its_name_is_served() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    // Where the search for a surrounding Cargo package stops.
    std::fs::create_dir(root.join(".git")).expect("create .git");
    let images = root.join("public/images");
    std::fs::create_dir_all(&images).expect("create public/images");
    std::fs::write(images.join("My Photo.png"), b"a photo").expect("write a file");
    std::fs::write(images.join("50%20off.png"), b"a banner").expect("write a file");

    let port = free_port();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .args(["serve", "--port", &port.to_string()])
        .current_dir(root)
        .env("IMPRESSPRESS_LISTEN", format!("127.0.0.1:{port}"))
        .env("IMPRESSPRESS_DB_PATH", root.join("impresspress.db"))
        .env("IMPRESSPRESS_STORAGE_ROOT", root.join("data/storage"))
        .env("IMPRESSPRESS_MODEL_CACHE_DIR", root.join("models"))
        .kill_on_drop(true)
        .spawn()
        .expect("start the server");

    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    tokio::time::timeout(SERVER_PATIENCE, async {
        loop {
            if let Some(status) = server.try_wait().expect("ask for the server's status") {
                panic!("the server stopped before answering: {status}");
            }
            if client.get(format!("{base}/health")).send().await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the server did not answer");

    for (address, content) in [
        ("/images/My%20Photo.png", "a photo"),
        ("/images/50%2520off.png", "a banner"),
    ] {
        let response = client
            .get(format!("{base}{address}"))
            .send()
            .await
            .expect("send the request");
        assert_eq!(response.status(), 200, "{address}");
        assert_eq!(
            response.text().await.expect("read the file"),
            content,
            "{address}"
        );
    }
}

#[tokio::test]
async fn embed_native_refuses_the_port_flag() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let err = embed_native::serve(tmp.path(), false, Some(9123))
        .await
        .expect_err("an embedded native app accepted --port");
    let shown = format!("{err:#}");
    assert!(shown.contains("--port 9123"), "{shown}");
    assert!(shown.contains("IMPRESSPRESS_LISTEN"), "{shown}");
}
