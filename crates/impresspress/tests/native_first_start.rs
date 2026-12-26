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

use impresspress_core::{
    blocks::auth::config::{
        BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY, BOOTSTRAP_ADMIN_TOKEN_KEY,
    },
    platform_state::{
        block_settings::{self, BlockSettingsPatch},
        variables,
    },
    test_support::{bootstrap_token, SERVER_PATIENCE},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout},
};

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
    folder: OsString,
}

impl Project {
    fn new() -> Self {
        Self::named(OsStr::new("project"))
    }

    /// A project whose folder has this name.
    fn named(folder: &OsStr) -> Self {
        let around = tempfile::tempdir().expect("tempdir");
        // Where the search for a surrounding Cargo package stops.
        std::fs::create_dir(around.path().join(".git")).expect("create .git");
        let project = Self {
            around,
            folder: folder.to_os_string(),
        };
        std::fs::create_dir(project.path("")).expect("create the project folder");
        project
    }

    /// `name` in the project folder.
    fn path(&self, name: &str) -> PathBuf {
        self.around.path().join(&self.folder).join(name)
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

    /// Start a server with `settings` on `port` of this machine, to read what
    /// it logs.
    fn logged(&self, port: u16, settings: &[(&str, &OsStr)]) -> Logged {
        let mut server = self
            .serve(settings)
            .env("IMPRESSPRESS_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start the server");
        let log = server.stdout.take().expect("the server's log");
        Logged {
            server,
            log: BufReader::new(log).lines(),
        }
    }

    /// Start a server with `settings`, which it refuses: what it prints before
    /// it ends.
    async fn refused(&self, settings: &[(&str, &OsStr)]) -> String {
        let mut settings = settings.to_vec();
        settings.push(("IMPRESSPRESS_LISTEN", OsStr::new("127.0.0.1:0")));
        let ended = self.serve(&settings).stdout(Stdio::piped()).output();
        let ended = tokio::time::timeout(SERVER_PATIENCE, ended)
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

/// A server whose log is read while it runs.
struct Logged {
    server: Child,
    log: Lines<BufReader<ChildStdout>>,
}

impl Logged {
    /// The next lines, up to and with the first one that contains `text`.
    async fn lines_to(&mut self, text: &str) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        while !lines.last().is_some_and(|line| line.contains(text)) {
            match tokio::time::timeout(SERVER_PATIENCE, self.log.next_line()).await {
                Ok(Ok(Some(line))) => lines.push(line),
                other => panic!("{other:?} and no line with {text:?} after {lines:#?}"),
            }
        }
        lines
    }

    /// The lines of its start.
    async fn start(&mut self) -> Vec<String> {
        self.lines_to("open http").await
    }

    async fn stop(mut self) {
        self.server.kill().await.expect("stop the server");
    }
}

/// Run `program` and wait until it answers on `port`.
async fn healthy(mut program: tokio::process::Command, port: u16) -> Child {
    let mut server = program.spawn().expect("start the server");
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/health");
    tokio::time::timeout(SERVER_PATIENCE, async {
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

/// The pages in `public`, and what `impresspress.toml` lays over them, are
/// served as they are at that moment, and none is stored. The storage is in
/// the folder the `.env` file names, which nobody else on the machine can look
/// into.
#[tokio::test]
async fn the_projects_pages_are_served_from_their_folder() {
    let project = Project::new();
    for folder in ["public/docs", "public/blog"] {
        std::fs::create_dir_all(project.path(folder)).expect("create a folder of pages");
    }
    for (file, text) in [
        ("public/about.html", "about these pages"),
        ("public/docs/index.html", "the docs"),
        ("public/blog.html", "the blog"),
        ("public/blog/first.html", "a first post"),
        ("banner.txt", "hello"),
        ("impresspress.toml", OVERLAY),
        (
            ".env",
            "KEPT=kept\nIMPRESSPRESS_STORAGE_ROOT=${KEPT}/files\nKEPT=later\n",
        ),
    ] {
        std::fs::write(project.path(file), text).expect("write a file of the project");
    }

    let port = free_port();
    let mut program = project.serve(&[]);
    program.env("IMPRESSPRESS_LISTEN", format!("127.0.0.1:{port}"));
    let _server = healthy(program, port).await;
    std::fs::write(project.path("public/late.html"), "a new page").expect("add a page");
    for (page, text) in [
        ("about.html", "about these pages"),
        ("about", "about these pages"),
        ("docs", "the docs"),
        ("docs/", "the docs"),
        ("blog", "the blog"),
        ("blog/first", "a first post"),
        ("late.html", "a new page"),
        ("lines/top.txt", "hello"),
    ] {
        let answer = reqwest::get(format!("http://127.0.0.1:{port}/{page}"))
            .await
            .expect("ask for the page");
        assert_eq!(answer.status(), 200, "{page}");
        assert_eq!(answer.text().await.expect("the page"), text);
    }
    assert!(!project.path("data/storage").exists());
    assert!(!project.path("kept/files/wafer-run/web/site").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = std::fs::metadata(project.path("kept/files")).expect("the storage folder");
        assert_eq!(root.permissions().mode() & 0o777, 0o700);
    }
}

const OVERLAY: &str = r#"
[app]
name = "x"
title = "X"
boot_redirect = "/"

[[assets.overlay]]
from = "banner.txt"
to = "lines/top.txt"
"#;

/// A file of the server's own in `public` would be a page: the start is
/// refused before the server makes anything, there or in its data folder.
#[tokio::test]
async fn the_servers_files_in_public_are_refused() {
    for (setting, place) in [
        ("IMPRESSPRESS_STORAGE_ROOT", "public/files"),
        ("IMPRESSPRESS_DB_PATH", "public/site.db"),
        ("IMPRESSPRESS_DB_PATH", "public/new/site.db"),
        ("IMPRESSPRESS_MODEL_CACHE_DIR", "public/models"),
        ("IMPRESSPRESS_ENV_FILE", "public/site.env"),
        ("WAFER_LOCKFILE", "public/wafer.lock"),
        ("AWS_SHARED_CREDENTIALS_FILE", "public/credentials"),
        ("AWS_CONFIG_FILE", "public/config"),
        ("AWS_WEB_IDENTITY_TOKEN_FILE", "public/token"),
        ("PGPASSFILE", "public/pgpass"),
    ] {
        let project = Project::new();
        std::fs::create_dir(project.path("public")).expect("create public");
        std::fs::write(project.path("public/site.env"), "A=b").expect("write an env file");
        let printed = project.refused(&[(setting, OsStr::new(place))]).await;
        for part in [place, "anybody can read as pages"] {
            assert!(printed.contains(part), "{part} missing from: {printed}");
        }
        let names = |folder: &str| {
            let entries = std::fs::read_dir(project.path(folder)).expect("read the folder");
            let name = |entry: std::io::Result<std::fs::DirEntry>| entry.unwrap().file_name();
            entries.map(name).collect::<Vec<_>>()
        };
        assert_eq!(names("public"), ["site.env"], "{setting}");
        assert!(!project.path("data").exists(), "{setting}");
    }
}

/// The first start of a new site: an empty folder, and only an address to
/// listen on.
#[tokio::test]
async fn an_empty_folder_starts() {
    let project = Project::new();
    let _server = project.started(&[]).await;
    assert!(project.path("data/impresspress.db").is_file());
}

/// The first start as whoever started it reads it: nothing that is only there
/// to look for a fault, nothing about another step, and at the end the address
/// to open.
#[tokio::test]
async fn a_start_ends_with_the_address_to_open() {
    let port = free_port();
    let project = Project::new();
    let mut server = project.logged(port, &[]);

    let start = server.start().await;
    for unwanted in ["DEBUG", "ready: run"] {
        let lines: Vec<_> = start.iter().filter(|it| it.contains(unwanted)).collect();
        assert!(lines.is_empty(), "{lines:#?}");
    }
    let last = start.last().expect("a line");
    let address = format!("http://localhost:{port}");
    assert!(
        last.ends_with(&format!(" INFO impresspress_server: open {address}")),
        "{last}"
    );

    let health = reqwest::get(format!("{address}/health")).await;
    assert_eq!(health.expect("open the address").status(), 200);
    // The next line is the one of that request: the start had said all.
    let next = server.lines_to("flow completed").await;
    assert_eq!(next.len(), 1, "{next:#?}");
}

/// A log that goes into a file or to another program is plain text: the
/// colours are for a terminal.
#[tokio::test]
async fn a_log_that_is_not_read_on_a_terminal_has_no_colours() {
    let project = Project::new();
    let mut server = project.logged(free_port(), &[]);
    let start = server.start().await;
    let coloured: Vec<_> = start.iter().filter(|it| it.contains('\x1b')).collect();
    assert!(coloured.is_empty(), "{coloured:#?}");
}

/// A log that cannot be written, here because its disk is full, says so on
/// standard error, and the server runs on.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_log_that_cannot_be_written_says_so() {
    let project = Project::new();
    let port = free_port();
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full");
    let listen = OsString::from(format!("127.0.0.1:{port}"));
    let mut program = project.serve(&[("IMPRESSPRESS_LISTEN", &listen)]);
    program.stdout(full);
    let mut server = healthy(program, port).await;

    server.kill().await.expect("stop the server");
    let ended = server.wait_with_output().await.expect("read its errors");
    let errors = String::from_utf8_lossy(&ended.stderr);
    assert!(errors.contains("Unable to write an event"), "{errors}");
}

/// The JSON log ends with it as well, and all of its lines are JSON.
#[tokio::test]
async fn a_start_logged_as_json_ends_with_the_address_to_open() {
    let port = free_port();
    let project = Project::new();
    let mut server = project.logged(port, &[("IMPRESSPRESS_LOG_FORMAT", OsStr::new("json"))]);

    let start: Vec<serde_json::Value> = server
        .start()
        .await
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect();
    let last = start.last().expect("a line");
    assert_eq!(last["level"], "INFO", "{last}");
    assert_eq!(last["target"], "impresspress_server", "{last}");
    assert_eq!(
        last["fields"]["message"],
        format!("open http://localhost:{port}"),
        "{last}"
    );
}

/// Whoever looks for a fault asks for more lines.
#[tokio::test]
async fn rust_log_asks_for_the_debug_lines() {
    let project = Project::new();
    let mut server = project.logged(
        free_port(),
        &[("RUST_LOG", OsStr::new("impresspress=debug"))],
    );
    let start = server.start().await;
    assert!(
        start.iter().any(|line| line.contains("DEBUG impresspress")),
        "{start:#?}"
    );
}

/// Only the listener knows the port it got for port 0. Its own line names it,
/// and there is none about port 0.
#[tokio::test]
async fn port_0_is_not_an_address_to_open() {
    let project = Project::new();
    let mut server = project.logged(0, &[]);
    let mut lines = server.lines_to("listening").await;
    let address = lines
        .last()
        .and_then(|line| line.split("addr=").nth(1)?.split_whitespace().next())
        .expect("the address that is open");

    let health = reqwest::get(format!("http://{address}/health")).await;
    assert_eq!(health.expect("open the address").status(), 200);
    lines.extend(server.lines_to("flow completed").await);
    assert!(
        !lines.iter().any(|line| line.contains("open http")),
        "{lines:#?}"
    );
}

/// A site without an administrator says how to get one, at every start. Whoever
/// does what it says has one, and the next start does not say it again.
#[tokio::test]
async fn a_new_site_says_how_to_get_an_administrator() {
    let hint = |start: Vec<String>| {
        start.iter().find_map(|line| {
            let (_, how) = line.split_once("the site has no administrator. ")?;
            Some(how.to_string())
        })
    };
    let project = Project::new();
    let mut server = project.logged(free_port(), &[]);
    let said = hint(server.start().await).expect("the hint");
    for part in [BOOTSTRAP_ADMIN_TOKEN_KEY, "/b/auth/bootstrap"] {
        assert!(said.contains(part), "{said}");
    }
    server.stop().await;

    let token = bootstrap_token("first-start");
    let settings = [(BOOTSTRAP_ADMIN_TOKEN_KEY, OsStr::new(&token))];
    let mut server = project.logged(free_port(), &settings);
    let said = hint(server.start().await).expect("the hint");
    assert!(said.contains("/b/auth/bootstrap"), "{said}");
    server.stop().await;

    // Started again before anybody entered it.
    let port = free_port();
    let mut server = project.logged(port, &settings);
    assert_eq!(hint(server.start().await), Some(said));
    let page = format!("http://localhost:{port}/b/auth/bootstrap");
    let form = reqwest::get(&page).await.expect("open the page");
    let form = form.text().await.expect("read the page");
    // The long name may wrap at these.
    let shown = form.replace("<wbr>", "");
    assert!(shown.contains(BOOTSTRAP_ADMIN_TOKEN_KEY), "{form}");
    let csrf = form
        .split(r#"name="csrf_token" value=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's own token");
    let sent = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a client")
        .post(format!("http://localhost:{port}/b/auth/api/bootstrap"))
        .form(&[
            ("csrf_token", csrf),
            ("token", &token),
            ("email", "admin@example.com"),
            ("password", "correct-horse-battery"),
        ])
        .send()
        .await
        .expect("send the form");
    assert!(sent.status().is_redirection(), "{sent:?}");
    server.stop().await;

    let mut server = project.logged(free_port(), &settings);
    assert_eq!(hint(server.start().await), None);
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

/// Whoever copies the database of a stopped server copies one file, if no other
/// program has it open: SQLite's other two are gone, and what they held is in
/// it.
///
/// That needs every connection closed before the program ends, so it fails for
/// whatever keeps the database's service, or another connection to the file,
/// past the end of the runtime.
#[cfg(unix)]
#[tokio::test]
async fn a_stopped_server_leaves_its_database_in_one_file() {
    use impresspress_core::blocks::auth::{
        config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        repo::users,
    };

    const EMAIL: &str = "admin@example.com";
    let project = Project::new();
    let mut server = project
        .started(&[
            (BOOTSTRAP_ADMIN_EMAIL_KEY, OsStr::new(EMAIL)),
            (
                BOOTSTRAP_ADMIN_PASSWORD_KEY,
                OsStr::new("correct-horse-battery"),
            ),
        ])
        .await;
    let log = project.path("data/impresspress.db-wal");
    assert!(
        log.is_file(),
        "a running server has a log beside its database"
    );

    let pid = server.id().expect("a running server").to_string();
    let sent = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("send the signal");
    assert!(sent.success(), "{sent}");
    let ended = tokio::time::timeout(SERVER_PATIENCE, server.wait())
        .await
        .expect("the server did not stop")
        .expect("wait for the server");
    assert!(ended.success(), "{ended}");

    let mut left: Vec<_> = std::fs::read_dir(project.path("data"))
        .expect("list the data folder")
        .map(|entry| entry.expect("an entry").file_name())
        .filter(|name| name.to_string_lossy().starts_with("impresspress.db"))
        .collect();
    left.sort();
    assert_eq!(left, ["impresspress.db", "impresspress.db.migrate.lock"]);

    let copy = project.around.path().join("copy.db");
    std::fs::copy(project.path("data/impresspress.db"), &copy).expect("copy the file");
    let copy = copy.to_str().expect("a path that is text");
    let copy = impresspress_native::make_sqlite_database_service(copy).expect("open the copy");
    let user = users::TABLE;
    let found = copy.list(user, &Default::default()).await.expect("read it");
    let emails: Vec<_> = found.records.iter().map(|it| &it.data["email"]).collect();
    assert_eq!(emails, [EMAIL]);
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

/// The paths a server uses are text. In a project folder whose name is not, it
/// says once which settings it needs as absolute paths, and with them it
/// starts.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_folder_that_is_not_text_needs_absolute_paths() {
    let project = Project::named(not_text());
    let settings = [
        "IMPRESSPRESS_DB_PATH",
        "IMPRESSPRESS_STORAGE_ROOT",
        "IMPRESSPRESS_MODEL_CACHE_DIR",
    ];
    let printed = project.refused(&[]).await;
    assert!(
        printed
            .lines()
            .any(|line| settings.iter().all(|setting| line.contains(setting))),
        "{printed}"
    );

    let paths = settings.map(|setting| (setting, project.around.path().join(setting)));
    let settings = paths
        .each_ref()
        .map(|(setting, path)| (*setting, path.as_os_str()));
    let _server = project.started(&settings).await;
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

/// Behind a proxy that the server does not trust, all visitors have the
/// proxy's address. The log says so once, and nothing of what they sent.
#[tokio::test]
async fn a_proxy_that_is_not_trusted_is_named_once() {
    const SETTING: &str = "IMPRESSPRESS_TRUSTED_PROXIES";
    let client = reqwest::Client::new();
    for (trusted, forwarded_for, warned) in [
        ("", "203.0.113.7", 1),
        // Two proxies on this machine: the second adds the first one's address.
        ("", "203.0.113.7, 127.0.0.1", 1),
        ("10.0.0.0/8, 192.0.2.1", "203.0.113.7", 1),
        ("127.0.0.0/8", "203.0.113.7", 0),
        ("10.0.0.1, 127.0.0.1", "203.0.113.7", 0),
        // Not an address, so the listener takes the proxy's own.
        ("127.0.0.1", "203.0.113.7:4711", 0),
    ] {
        let port = free_port();
        let project = Project::new();
        let mut server = project.logged(port, &[(SETTING, OsStr::new(trusted))]);
        server.start().await;

        let mut lines = Vec::new();
        for sent in [None, Some(forwarded_for), Some(forwarded_for)] {
            let mut request = client.get(format!("http://127.0.0.1:{port}/health"));
            if let Some(sent) = sent {
                request = request.header("X-Forwarded-For", sent);
            }
            let answer = request.send().await.expect("the answer");
            assert_eq!(answer.status(), 200);
            let of_this_request = server.lines_to("flow completed").await;
            if sent.is_none() {
                assert_eq!(of_this_request.len(), 1, "{of_this_request:#?}");
            }
            lines.extend(of_this_request);
        }
        let warnings: Vec<_> = lines.iter().filter(|line| line.contains(SETTING)).collect();
        assert_eq!(warnings.len(), warned, "{trusted:?}: {lines:#?}");
        for warning in warnings {
            assert!(warning.contains(" WARN "), "{warning}");
            assert!(warning.contains("127.0.0.1"), "{warning}");
            assert!(!warning.contains("203.0.113.7"), "{warning}");
        }
        server.stop().await;
    }
}

/// Whether the text `secret` is anywhere in the files of the project's
/// database.
fn on_disk(project: &Project, secret: &str) -> bool {
    let files: Vec<_> = std::fs::read_dir(project.path("data"))
        .expect("the data folder")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.is_file())
        .collect();
    assert!(files.contains(&project.path("data/impresspress.db")));
    files.iter().any(|file| {
        let bytes = std::fs::read(file).expect("read a file of the database");
        let mut windows = bytes.windows(secret.len());
        windows.any(|bytes| bytes == secret.as_bytes())
    })
}

/// The password and the token for the first administrator, exported or in
/// `.env`, are in no file of the database: not while the first start runs, nor
/// after the second. The administrator they are for can sign in.
#[tokio::test]
async fn no_file_keeps_the_first_administrators_secrets() {
    const EMAIL: &str = "root@example.com";
    const PASSWORD: &str = "correct-horse-battery-7391";
    let token = bootstrap_token("first-start");
    let settings = [
        (BOOTSTRAP_ADMIN_EMAIL_KEY, OsStr::new(EMAIL)),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, OsStr::new(PASSWORD)),
        (BOOTSTRAP_ADMIN_TOKEN_KEY, OsStr::new(&token)),
    ];
    let lines: String = settings
        .iter()
        .map(|(key, value)| format!("{key}={}\n", value.to_str().expect("text")))
        .collect();
    for in_env_file in [false, true] {
        let project = Project::new();
        let exported = if in_env_file {
            std::fs::write(project.path(".env"), &lines).expect("write the env file");
            &[][..]
        } else {
            &settings[..]
        };
        for start in 1..=2 {
            let port = free_port();
            let mut server = project.logged(port, exported);
            server.start().await;
            let site = format!("http://127.0.0.1:{port}");
            let login = reqwest::Client::new()
                .post(format!("{site}/b/auth/api/login"))
                .header("origin", &site)
                .json(&serde_json::json!({ "email": EMAIL, "password": PASSWORD }))
                .send()
                .await
                .expect("sign in");
            assert_eq!(login.status(), 200, "start {start}");
            for secret in [PASSWORD, &token] {
                assert!(
                    !on_disk(&project, secret),
                    "start {start}, in the env file: {in_env_file}: {secret}"
                );
            }
            server.stop().await;
        }
    }
}

/// What an earlier version stored is out of the settings after one start of
/// the program, with the lines still in its environment or not.
#[tokio::test]
async fn a_start_removes_the_stored_secrets_of_the_first_administrator() {
    let token = bootstrap_token("stored");
    let secrets = [
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, "correct-horse-battery-7391"),
        (BOOTSTRAP_ADMIN_TOKEN_KEY, token.as_str()),
    ];
    for still_exported in [false, true] {
        let project = Project::new();
        let mut settings = vec![(BOOTSTRAP_ADMIN_EMAIL_KEY, OsStr::new("root@example.com"))];
        settings.extend(secrets.map(|(key, value)| (key, OsStr::new(value))));
        let _ = project.started(&settings).await;

        let file = project.path("data/impresspress.db");
        let open = || async {
            impresspress_native::make_database_service(
                wafer_sql_utils::Backend::Sqlite,
                file.to_str().expect("text"),
                None,
            )
            .await
            .expect("open the database")
        };
        let db = open().await;
        for (key, value) in secrets {
            variables::set(&db, key, value, "", "", None)
                .await
                .expect("store what an earlier version did");
        }
        // The settings are described anew, as after an upgrade.
        let anew = BlockSettingsPatch {
            seed_defaults_hash: Some("an earlier version".to_string()),
            ..Default::default()
        };
        block_settings::upsert_fields_via_service(&db, "impresspress/admin", anew)
            .await
            .expect("reopen the seed");
        drop(db);

        let _ = project
            .started(if still_exported { &settings } else { &[] })
            .await;
        let stored = variables::load_all(&open().await)
            .await
            .expect("the settings");
        for (key, _) in secrets {
            assert_eq!(stored.get(key), None, "{key}, exported: {still_exported}");
        }
    }
}
