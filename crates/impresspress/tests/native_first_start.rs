//! `impresspress serve` in a new project folder: nothing has to be there, and
//! the server's own environment says the rest.
//!
//! Every test runs the program itself, with only the environment it names:
//! the settings of a server are those of its process, and what it prints when
//! it does not start is what an operator reads.

use std::{
    ffi::{OsStr, OsString},
    net::TcpListener,
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use tokio::process::Child;

/// How long a server may take to answer.
const PATIENCE: Duration = Duration::from_secs(120);

/// A port nothing listens on right now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// A project folder with nothing in it.
struct Project {
    /// Holds the project folder, and what a test keeps outside of it.
    around: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        let around = tempfile::tempdir().expect("tempdir");
        // Where the search for a surrounding Cargo package stops.
        std::fs::create_dir(around.path().join(".git")).expect("create .git");
        let project = Self { around };
        std::fs::create_dir(project.path("")).expect("create the project folder");
        project
    }

    /// `name` in the project folder.
    fn path(&self, name: &str) -> PathBuf {
        self.around.path().join("project").join(name)
    }

    /// `impresspress serve` in this project, with `settings` as its whole
    /// environment.
    fn serve(&self, settings: &[(&str, &OsStr)]) -> tokio::process::Command {
        let mut program = tokio::process::Command::new(env!("CARGO_BIN_EXE_impresspress"));
        program
            .arg("serve")
            .current_dir(self.path(""))
            .env_clear()
            .envs(settings.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        program
    }

    /// Start a server with `settings` and wait until it answers. It listens on
    /// a free port of this machine.
    async fn started(&self, settings: &[(&str, &OsStr)]) -> Child {
        let port = free_port();
        let listen = OsString::from(format!("127.0.0.1:{port}"));
        let mut settings = settings.to_vec();
        settings.push(("IMPRESSPRESS_LISTEN", &listen));
        healthy(self.serve(&settings), port).await
    }
}

/// Run `program` and wait until it answers on `port`.
async fn healthy(mut program: tokio::process::Command, port: u16) -> Child {
    let mut server = program.spawn().expect("start the server");
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/health");
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(status) = server.try_wait().expect("ask for the server's status") {
                let ended = server.wait_with_output().await.expect("read its errors");
                let error = String::from_utf8_lossy(&ended.stderr).into_owned();
                panic!("the server stopped before answering ({status}): {error}");
            }
            if let Ok(response) = client.get(&url).send().await {
                assert_eq!(response.status(), 200, "{url}");
                return server;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the server did not answer")
}

/// The first start of a new site: an empty folder, and only an address to
/// listen on.
#[tokio::test]
async fn an_empty_folder_starts() {
    let project = Project::new();
    let _server = project.started(&[]).await;
    assert!(project.path("data/impresspress.db").is_file());
}

/// Only the server's own user can read the database and the two files SQLite
/// keeps beside it, and a database that others could read is closed to them
/// at the next start.
#[cfg(unix)]
#[tokio::test]
async fn the_database_belongs_to_the_server_alone() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    let project = Project::new();
    std::fs::create_dir(project.path("data")).expect("create the data folder");
    let files = ["", "-wal", "-shm"].map(|end| project.path(&format!("data/impresspress.db{end}")));
    let modes = || {
        files.each_ref().map(|file| {
            let file =
                std::fs::metadata(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            format!("{:o}", file.permissions().mode() & 0o777)
        })
    };

    let mut server = project.started(&[]).await;
    assert_eq!(modes(), ["600"; 3], "the files of a new database");
    server.kill().await.expect("stop the server");

    for file in &files {
        std::fs::set_permissions(file, Permissions::from_mode(0o644)).expect("open it to others");
    }
    let _server = project.started(&[]).await;
    assert_eq!(
        modes(),
        ["600"; 3],
        "the files of a database others could read"
    );
}

#[tokio::test]
async fn an_absolute_database_path_is_used_as_it_is() {
    let project = Project::new();
    let database = project.around.path().join("elsewhere/site.db");
    let _server = project
        .started(&[("IMPRESSPRESS_DB_PATH", database.as_os_str())])
        .await;
    assert!(database.is_file());
    assert!(!project.path("data/impresspress.db").exists());
}
