//! `run` keeps a project's data in the folder it is given, and serves the pages
//! that are there, whatever folder the process was started in.
//!
//! The server is a process of its own, because the folder a process is in
//! belongs to all of its threads: the test runs this test binary again as the
//! server ([`serve_the_project`], which does nothing unless the parent names a
//! project for it).

use std::{net::TcpListener, path::PathBuf, time::Duration};

use impresspress_core::test_support::SERVER_PATIENCE;
use impresspress_server::{run, AppHooks, IMPRESSPRESS_LISTENER_FLOW};

/// The env var naming the project the child process serves.
const PROJECT_VAR: &str = "IMPRESSPRESS_TEST_SERVE_PROJECT";

#[tokio::test]
async fn relative_paths_start_at_the_folder_run_is_given() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("project");
    let elsewhere = tmp.path().join("elsewhere");
    for folder in [&project, &elsewhere] {
        std::fs::create_dir(folder).expect("create a folder");
    }
    std::fs::create_dir(project.join("public")).expect("create public");
    std::fs::write(project.join("public/about.html"), "about these pages").expect("a page");
    // A port nothing listens on right now.
    let address = TcpListener::bind("127.0.0.1:0")
        .and_then(|port| port.local_addr())
        .expect("a free port");

    let mut server =
        tokio::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["serve_the_project", "--exact", "--ignored", "--nocapture"])
            .current_dir(&elsewhere)
            .env_clear()
            .env(PROJECT_VAR, &project)
            .env("IMPRESSPRESS_LISTEN", address.to_string())
            .kill_on_drop(true)
            .spawn()
            .expect("start the server");

    let client = reqwest::Client::new();
    let url = format!("http://{address}/health");
    let status = tokio::time::timeout(SERVER_PATIENCE, async {
        loop {
            if let Some(status) = server.try_wait().expect("ask for the server's status") {
                panic!("the server stopped before answering: {status}");
            }
            if let Ok(response) = client.get(&url).send().await {
                return response.status();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the server did not answer");
    assert_eq!(status, 200);

    let page = client.get(format!("http://{address}/about.html"));
    let page = page.send().await.expect("ask for the page");
    assert_eq!(page.text().await.expect("the page"), "about these pages");

    assert!(project.join("data/impresspress.db").is_file());
    assert!(project.join("data/storage").is_dir());
    let left_behind: Vec<_> = std::fs::read_dir(&elsewhere)
        .expect("read the folder the server was started in")
        .map(|entry| entry.expect("read an entry").path())
        .collect();
    assert_eq!(left_behind, Vec::<PathBuf>::new());
}

/// The server [`relative_paths_start_at_the_folder_run_is_given`] runs as a
/// process of its own. Does nothing when run any other way.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a helper process, run by relative_paths_start_at_the_folder_run_is_given"]
async fn serve_the_project() {
    let Some(project) = std::env::var_os(PROJECT_VAR) else {
        return;
    };
    run(
        &PathBuf::from(project),
        IMPRESSPRESS_LISTENER_FLOW,
        AppHooks::none(),
        None,
    )
    .await
    .expect("serve the project");
}
