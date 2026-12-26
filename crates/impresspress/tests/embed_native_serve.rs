//! `impresspress serve` in a project with its own server binary.
#![cfg(unix)]

use std::{
    io::Write,
    net::{SocketAddr, TcpListener, TcpStream},
    process::Command,
    time::{Duration, Instant},
};

use impresspress_core::test_support::SERVER_PATIENCE;

/// An app that listens on `APP_ADDRESS` until something is sent to it.
const APP: &str = r#"
use std::io::Read;
fn main() {
    let port = std::net::TcpListener::bind(std::env::var("APP_ADDRESS").unwrap()).unwrap();
    for client in port.incoming() {
        if client.unwrap().read(&mut [0]).unwrap_or(0) > 0 {
            return;
        }
    }
}
"#;

/// Whether `address` is open, or becomes it, within the patience of a test.
fn opens(address: SocketAddr, mut waiting: impl FnMut() -> bool) -> bool {
    let began = Instant::now();
    while began.elapsed() < SERVER_PATIENCE && waiting() {
        if TcpStream::connect(address).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// A SIGTERM to `impresspress serve`, which a service manager and
/// `docker stop` send, stops the app.
#[test]
fn a_sigterm_to_serve_stops_the_app() {
    let project = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(project.path().join("src")).expect("create src");
    let manifest = "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";
    std::fs::write(project.path().join("Cargo.toml"), manifest).expect("write the manifest");
    std::fs::write(project.path().join("src/main.rs"), APP).expect("write the app");
    let address = TcpListener::bind("127.0.0.1:0")
        .and_then(|port| port.local_addr())
        .expect("a free port");

    let mut serve = Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .args(["serve", "--target", "native"])
        .current_dir(project.path())
        .env("APP_ADDRESS", address.to_string())
        .env_remove("CARGO_TARGET_DIR")
        .spawn()
        .expect("start impresspress");
    let running = || serve.try_wait().expect("ask for its status").is_none();
    assert!(opens(address, running), "the app did not listen");

    let killed = Command::new("kill")
        .args(["-TERM", &serve.id().to_string()])
        .status()
        .expect("run kill");
    assert!(killed.success());
    serve.wait().expect("wait for impresspress");

    let mut left = TcpStream::connect(address);
    if let Ok(app) = &mut left {
        app.write_all(b"stop").expect("stop the app that was left");
    }
    assert!(left.is_err(), "the app still listens");
}
