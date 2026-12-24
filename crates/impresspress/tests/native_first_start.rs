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

/// How long a server may take to answer, or to end.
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

    /// Start a server with `settings`, which it refuses: what it prints before
    /// it ends.
    async fn refused(&self, settings: &[(&str, &OsStr)]) -> String {
        let mut settings = settings.to_vec();
        settings.push(("IMPRESSPRESS_LISTEN", OsStr::new("127.0.0.1:0")));
        let ended = self.serve(&settings).stdout(Stdio::piped()).output();
        let ended = tokio::time::timeout(PATIENCE, ended)
            .await
            .expect("the server started with a setting it must refuse")
            .expect("run the server");
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&ended.stdout),
            String::from_utf8_lossy(&ended.stderr)
        );
        assert_eq!(ended.status.code(), Some(1), "{printed}");
        printed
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

/// Only the server's own user can open the database and the files beside it,
/// the two of SQLite and the lock of the migrations, and files that others
/// could open are closed to them at the next start.
#[cfg(unix)]
#[tokio::test]
async fn the_database_belongs_to_the_server_alone() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    let project = Project::new();
    std::fs::create_dir(project.path("data")).expect("create the data folder");
    let files = ["", "-wal", "-shm", ".migrate.lock"]
        .map(|end| project.path(&format!("data/impresspress.db{end}")));
    let modes = || {
        files.each_ref().map(|file| {
            let file =
                std::fs::metadata(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            format!("{:o}", file.permissions().mode() & 0o777)
        })
    };

    let mut server = project.started(&[]).await;
    assert_eq!(modes(), ["600"; 4], "the files of a new database");
    server.kill().await.expect("stop the server");

    for file in &files {
        std::fs::set_permissions(file, Permissions::from_mode(0o644)).expect("open it to others");
    }
    let _server = project.started(&[]).await;
    assert_eq!(
        modes(),
        ["600"; 4],
        "the files of a database others could open"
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

/// `NAME=` in an env file or a shell sets nothing: a server that is given
/// every setting but one, and all of them empty, has the defaults.
#[tokio::test]
async fn an_empty_setting_is_unset() {
    let project = Project::new();
    let settings = [
        "IMPRESSPRESS_ENV_FILE",
        "IMPRESSPRESS_LOG_FORMAT",
        "IMPRESSPRESS_REQUEST_LOG",
        "IMPRESSPRESS_DB_TYPE",
        "IMPRESSPRESS_DB_PATH",
        "IMPRESSPRESS_DB_URL",
        "IMPRESSPRESS_STORAGE_TYPE",
        "IMPRESSPRESS_STORAGE_ROOT",
        "IMPRESSPRESS_MODEL_CACHE_DIR",
        "IMPRESSPRESS_TRUSTED_PROXIES",
        "IMPRESSPRESS_HEADER_READ_TIMEOUT_SECS",
        "IMPRESSPRESS_BODY_READ_TIMEOUT_SECS",
        "IMPRESSPRESS_MAX_CONNECTIONS",
        "IMPRESSPRESS_WRITE_TIMEOUT_SECS",
        "IMPRESSPRESS_SHUTDOWN_GRACE_SECS",
        "IMPRESSPRESS_PASSWORD_PEPPER_KEY",
        "IMPRESSPRESS_PASSWORD_PEPPER_PREVIOUS_KEYS",
        // The first administrator, read while the site has none.
        "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_EMAIL",
        "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD",
        "WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_TOKEN",
    ]
    .map(|setting| (setting, OsStr::new("")));
    let _server = project.started(&settings).await;
    assert!(project.path("data/impresspress.db").is_file());
    assert!(project.path("data/storage").is_dir());
}

/// The one that is missing there: whether a password hash needs the pepper is
/// `true` or `false`, and an empty answer is not taken for either.
#[tokio::test]
async fn an_empty_pepper_requirement_is_refused() {
    const REQUIRED: &str = "IMPRESSPRESS_PASSWORD_PEPPER_REQUIRED";
    let printed = Project::new().refused(&[(REQUIRED, OsStr::new(""))]).await;
    assert!(printed.contains(REQUIRED), "{printed}");
}

/// A service file that names a setting without a value leaves it to the
/// project's `.env`.
#[tokio::test]
async fn an_empty_setting_gets_the_env_files_value() {
    let project = Project::new();
    std::fs::write(project.path(".env"), "IMPRESSPRESS_DB_PATH=site.db\n")
        .expect("write the env file");
    let _server = project
        .started(&[("IMPRESSPRESS_DB_PATH", OsStr::new(""))])
        .await;
    assert!(project.path("site.db").is_file());
    assert!(!project.path("data/impresspress.db").exists());
}

/// The address too: an empty one is the default address, whose port `--port`
/// replaces.
#[tokio::test]
async fn an_empty_listen_address_is_the_default_one() {
    let project = Project::new();
    let port = free_port();
    let mut program = project.serve(&[("IMPRESSPRESS_LISTEN", OsStr::new(""))]);
    program.args(["--port", &port.to_string()]);
    healthy(program, port).await;
}

/// A value that is not text, with a part that is.
#[cfg(unix)]
fn not_text() -> &'static OsStr {
    use std::os::unix::ffi::OsStrExt;

    OsStr::from_bytes(b"\xff\xfehidden-part")
}

#[cfg(unix)]
#[tokio::test]
async fn another_programs_variable_does_not_matter() {
    let project = Project::new();
    let _server = project.started(&[("LEGACY_PASSWORD", not_text())]).await;
}

/// The server's own setting is named, and its value is not shown: it can be a
/// secret. That holds for a setting of the server and for one of the site.
#[cfg(unix)]
#[tokio::test]
async fn a_setting_that_is_not_text_is_named() {
    for key in [
        "IMPRESSPRESS_PASSWORD_PEPPER_KEY",
        "WAFER_RUN_SHARED__SITE_NAME",
    ] {
        let printed = Project::new().refused(&[(key, not_text())]).await;
        assert!(printed.contains(key), "{printed}");
        assert!(!printed.contains("hidden-part"), "{printed}");
    }
}

/// Every connection of the server would have such a database to itself, so
/// none would see what another wrote.
#[tokio::test]
async fn an_in_memory_database_is_refused() {
    for path in [":memory:", "file:x?mode=memory"] {
        let printed = Project::new()
            .refused(&[("IMPRESSPRESS_DB_PATH", OsStr::new(path))])
            .await;
        assert!(printed.contains("IMPRESSPRESS_DB_PATH"), "{printed}");
        assert!(printed.contains(path), "{printed}");
    }
}
