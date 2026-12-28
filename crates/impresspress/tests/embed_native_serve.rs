//! `impresspress serve` in a project with its own server binary.
#![cfg(unix)]

use std::{
    io::Write,
    net::{SocketAddr, TcpStream},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use impresspress_core::test_support::SERVER_PATIENCE;

/// An app that listens on a port the system chooses, until something is sent to
/// it. The file `APP_ADDRESS` names has its address once it listens.
const APP: &str = r#"
use std::io::Read;
fn main() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let file = std::env::var("APP_ADDRESS").unwrap();
    let whole = format!("{file}.whole");
    std::fs::write(&whole, port.local_addr().unwrap().to_string()).unwrap();
    std::fs::rename(whole, file).unwrap();
    for client in port.incoming() {
        if client.unwrap().read(&mut [0]).unwrap_or(0) > 0 {
            return;
        }
    }
}
"#;

/// The address in `file`, once it is there, within the patience of a test.
fn address_in(file: &Path, mut waiting: impl FnMut() -> bool) -> SocketAddr {
    let began = Instant::now();
    while began.elapsed() < SERVER_PATIENCE && waiting() {
        if let Ok(address) = std::fs::read_to_string(file) {
            return address.parse().expect("an address");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the app did not listen");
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
    let file = project.path().join("address");

    let mut serve = Command::new(env!("CARGO_BIN_EXE_impresspress"))
        .args(["serve", "--target", "native"])
        .current_dir(project.path())
        .env("APP_ADDRESS", &file)
        .env_remove("CARGO_TARGET_DIR")
        .spawn()
        .expect("start impresspress");
    let running = || serve.try_wait().expect("ask for its status").is_none();
    let address = address_in(&file, running);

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
