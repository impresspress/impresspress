//! `impresspress site`: what the program prints, which folder it takes, and
//! which one-time code makes the key of the site.
//!
//! Every test runs the program itself, with only the environment it names. A
//! terminal is a pseudo-terminal, because the program shows a code on nothing
//! else.
#![cfg(all(unix, feature = "site"))]

use std::{
    fs::File,
    io::Read,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use impresspress_core::{
    blocks::{
        auth::config::{BOOTSTRAP_ADMIN_EMAIL_KEY, BOOTSTRAP_ADMIN_PASSWORD_KEY},
        site::config::{CODE_FINGERPRINT_KEY, MAX_FILES_KEY},
    },
    platform_state::variables,
    test_support::SERVER_PATIENCE,
    util::sha256_hex,
};
use rustix::{
    process::{kill_process, Pid, Signal},
    pty,
};
use serde_json::{json, Value};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::{introspect::build_list_tables, Backend};

/// The program as somebody types it in the folder they unpacked it to.
const TYPED: &str = "./impresspress";

/// A port for one program: nobody else is given it while the socket is there,
/// and a program can listen on it, as the socket does not.
fn own_port() -> (tokio::net::TcpSocket, u16) {
    let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
    socket.set_reuseaddr(true).expect("share the port");
    let any = ([127, 0, 0, 1], 0).into();
    socket.bind(any).expect("bind an ephemeral port");
    let port = socket.local_addr().expect("local addr").port();
    (socket, port)
}

/// A key as the page makes one.
fn a_key(name: &str) -> String {
    format!("site_{name:0>32}")
}

#[derive(Clone, Copy, PartialEq)]
enum Output {
    Terminal,
    Pipe,
}

/// The folder somebody starts the program in.
struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        // Where the search for a surrounding Cargo package stops.
        std::fs::create_dir(folder.path().join(".git")).expect("create .git");
        Self(folder)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// `impresspress` with these arguments, and `env` as its whole environment.
    fn program(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut program = Command::new(env!("CARGO_BIN_EXE_impresspress"));
        program
            .arg0(TYPED)
            .args(args)
            .current_dir(self.0.path())
            .env_clear()
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stderr(Stdio::piped());
        // Only a run that measures coverage has it. Without it the program would
        // write its measurements to its folder, or an error to what it says.
        if let Some(file) = std::env::var_os("LLVM_PROFILE_FILE") {
            program.env("LLVM_PROFILE_FILE", file);
        }
        program
    }

    /// `impresspress site --port PORT` and `args`, until it says that it runs.
    async fn site_with(&self, args: &[&str], env: &[(&str, &str)], output: Output) -> Running {
        let (own, port) = own_port();
        let port_text = port.to_string();
        let args = [&["site", "--port", &port_text], args].concat();
        let running = Running::start(self.program(&args, env), port, output, own);
        running
            .says(&["To stop, press Ctrl+C.\n", " --new-key\n"])
            .await;
        running
    }

    async fn site(&self, args: &[&str]) -> Running {
        self.site_with(args, &[], Output::Terminal).await
    }

    /// The whole program, with accounts.
    async fn everything(&self, env: &[(&str, &str)]) -> Running {
        let (own, port) = own_port();
        let listen = format!("127.0.0.1:{port}");
        let env = [&[("IMPRESSPRESS_LISTEN", listen.as_str())], env].concat();
        let running = Running::start(self.program(&[], &env), port, Output::Pipe, own);
        running.says(&["open http://localhost:"]).await;
        running
    }

    /// What `impresspress` says with these arguments, which it refuses.
    fn refused(&self, args: &[&str], env: &[(&str, &str)]) -> String {
        let mut program = self.program(args, env);
        let mut process = program.stdout(Stdio::piped()).spawn().expect("start it");
        if ended(&mut process).is_none() {
            process.kill().expect("end it");
            panic!("the program goes on with {args:?}");
        }
        let ended = process.wait_with_output().expect("read what it said");
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        assert_eq!(ended.status.code(), Some(1), "{said}");
        assert_eq!(String::from_utf8_lossy(&ended.stdout), "");
        said
    }

    fn database(&self) -> Arc<dyn DatabaseService> {
        let file = self.path("data/impresspress.db");
        impresspress_native::make_sqlite_database_service(file.to_str().expect("utf-8"))
            .expect("open the database")
    }

    async fn setting(&self, key: &str) -> Option<String> {
        let row = variables::find_by_key(&self.database(), key).await;
        row.expect("read a setting").map(|row| row.value)
    }
}

/// How `process` ends, `None` when it does not.
fn ended(process: &mut Child) -> Option<ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < SERVER_PATIENCE {
        let status = process.try_wait().expect("ask for its status");
        if status.is_some() {
            return status;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// The program while it runs, and what it has printed.
struct Running {
    process: Child,
    printed: Arc<Mutex<String>>,
    errors: Arc<Mutex<String>>,
    port: u16,
    _own: tokio::net::TcpSocket,
}

/// Collects what `from` gives until it ends, which a terminal does with an
/// error.
fn collect(mut from: impl Read + Send + 'static) -> Arc<Mutex<String>> {
    let all = Arc::new(Mutex::new(String::new()));
    let into = all.clone();
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(length @ 1..) = from.read(&mut part) {
            let text = String::from_utf8_lossy(&part[..length]).replace('\r', "");
            into.lock().expect("the text").push_str(&text);
        }
    });
    all
}

/// The two ends of a new terminal: what the program prints to, and where it is
/// read.
fn terminal() -> (File, File) {
    let flags = pty::OpenptFlags::RDWR | pty::OpenptFlags::NOCTTY;
    let screen = pty::openpt(flags).expect("a terminal");
    pty::grantpt(&screen).expect("grant the terminal");
    pty::unlockpt(&screen).expect("unlock the terminal");
    let name = pty::ptsname(&screen, Vec::new()).expect("the terminal's name");
    let mut open = File::options();
    let printer = open.write(true).open(name.to_str().expect("utf-8"));
    (printer.expect("open the terminal"), File::from(screen))
}

impl Running {
    fn start(mut program: Command, port: u16, output: Output, own: tokio::net::TcpSocket) -> Self {
        let (mut process, printed) = match output {
            Output::Terminal => {
                let (printer, screen) = terminal();
                let process = program.stdout(printer).spawn().expect("start the program");
                (process, collect(screen))
            }
            Output::Pipe => {
                let mut process = program.stdout(Stdio::piped()).spawn().expect("start it");
                let printed = collect(process.stdout.take().expect("its output"));
                (process, printed)
            }
        };
        let errors = collect(process.stderr.take().expect("its errors"));
        Self {
            process,
            printed,
            errors,
            port,
            _own: own,
        }
    }

    fn printed(&self) -> String {
        self.printed.lock().expect("the text").clone()
    }

    /// Wait until it has printed one of `texts`.
    async fn says(&self, texts: &[&str]) {
        let start = Instant::now();
        loop {
            let printed = self.printed();
            if texts.iter().any(|text| printed.contains(text)) {
                return;
            }
            let errors = self.errors.lock().expect("the text").clone();
            assert!(
                start.elapsed() < SERVER_PATIENCE && errors.is_empty(),
                "no {texts:?} in {printed}{errors}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The code in the link it printed.
    fn code(&self) -> String {
        let link = format!("  http://localhost:{}/b/site#", self.port);
        let printed = self.printed();
        let code = printed.lines().find_map(|line| line.strip_prefix(&link));
        code.unwrap_or_else(|| panic!("no link in {printed}"))
            .to_string()
    }

    /// What a page of the site at `path` sends and gets.
    async fn send(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        body: Vec<u8>,
    ) -> reqwest::Response {
        let origin = format!("http://localhost:{}", self.port);
        let method = method.parse().expect("a method");
        reqwest::Client::new()
            .request(method, format!("http://127.0.0.1:{}{path}", self.port))
            .header("host", format!("localhost:{}", self.port))
            .header("origin", origin)
            .header("sec-fetch-site", "same-origin")
            .header("content-type", "application/json")
            .header("cookie", cookie)
            .body(body)
            .send()
            .await
            .expect("an answer")
    }

    async fn get(&self, path: &str) -> (u16, String) {
        let answer = self.send("GET", path, "", Vec::new()).await;
        let status = answer.status().as_u16();
        (status, answer.text().await.expect("read the answer"))
    }

    /// Make `key` with `code`: the status, and the cookie of the session.
    async fn make_key(&self, code: &str, key: &str) -> (u16, String) {
        let body = json!({ "code": code, "key": key }).to_string();
        let answer = self
            .send("POST", "/b/site/api/key", "", body.into_bytes())
            .await;
        let cookie = answer.headers().get("set-cookie");
        let cookie = cookie.map(|cookie| cookie.to_str().expect("text").to_string());
        let cookie = cookie.unwrap_or_default();
        let session = cookie.split(';').next().unwrap_or_default().to_string();
        (answer.status().as_u16(), session)
    }

    async fn opens_with(&self, key: &str) -> bool {
        let body = json!({ "key": key }).to_string().into_bytes();
        let answer = self.send("POST", "/b/site/api/session", "", body).await;
        answer.status() == 204
    }

    /// How the site answers a message from `visitor`, whom an https server that
    /// reaches the site at `host` names in `X-Forwarded-For`.
    async fn message(&self, host: &str, visitor: &str) -> u16 {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        // The same one twice is taken as one.
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let message = json!({
            "name": "Ann",
            "email": "ann@example.com",
            "message": format!("Order {number}"),
        });
        let address = format!("http://{host}:{}/b/contact/api/messages", self.port);
        let answer = reqwest::Client::new()
            .post(address)
            .header("host", "bakery.example")
            .header("origin", "https://bakery.example")
            .header("x-forwarded-for", visitor)
            .json(&message)
            .send()
            .await
            .expect("an answer");
        answer.status().as_u16()
    }

    /// Press Ctrl+C: everything it printed.
    fn stop(mut self) -> String {
        let pid = Pid::from_child(&self.process);
        kill_process(pid, Signal::INT).expect("press Ctrl+C");
        let status = ended(&mut self.process).expect("it stops");
        assert!(status.success(), "{status}");
        assert_eq!(*self.errors.lock().expect("the text"), "");
        self.printed()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Nothing to end when `stop` did.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A folder whose site has the key `a_key("1")`.
async fn with_a_key() -> Folder {
    let folder = Folder::new();
    let site = folder.site(&[]).await;
    assert_eq!(site.make_key(&site.code(), &a_key("1")).await.0, 204);
    site.stop();
    folder
}

#[tokio::test]
async fn the_program_without_the_word_site_is_what_it_was() {
    let folder = Folder::new();
    let (email, password) = ("admin@example.com", "correct-horse-battery-staple");
    let env = [
        (MAX_FILES_KEY, "7"),
        (BOOTSTRAP_ADMIN_EMAIL_KEY, email),
        (BOOTSTRAP_ADMIN_PASSWORD_KEY, password),
    ];
    let everything = folder.everything(&env).await;
    assert_eq!(everything.get("/b/site").await.0, 404);
    assert_eq!(everything.get("/b/auth/login").await.0, 200);

    let login = json!({ "email": email, "password": password }).to_string();
    let login = everything
        .send("POST", "/b/auth/api/login", "", login.into_bytes())
        .await;
    let login: Value = login.json().await.expect("JSON");
    let cookie = format!(
        "auth_token={}",
        login["access_token"].as_str().expect("one")
    );
    let settings = everything
        .send("GET", "/b/admin/api/settings", &cookie, Vec::new())
        .await;
    assert_eq!(settings.status(), 200);
    let settings = settings.text().await.expect("the settings");
    assert!(settings.contains("WAFER_RUN_SHARED__"), "{settings}");
    assert!(!settings.contains("IMPRESSPRESS__SITE__"), "{settings}");
    everything.stop();

    assert_eq!(folder.setting(MAX_FILES_KEY).await, None);
    let tables = folder
        .database()
        .query_raw(&build_list_tables(Backend::Sqlite), &[])
        .await
        .expect("the tables");
    let is_the_sites = |name: &str| name.starts_with("impresspress__site__");
    let names: Vec<_> = tables.iter().map(|table| &table.data["name"]).collect();
    assert!(names.len() > 20, "{names:?}");
    assert!(
        !names
            .iter()
            .any(|name| name.as_str().is_some_and(is_the_sites)),
        "{names:?}"
    );
}

#[tokio::test]
async fn the_printed_link_makes_the_key() {
    let folder = Folder::new();
    let site = folder.site(&[]).await;
    assert_eq!(site.get("/").await.0, 404, "it has no pages yet");
    assert_eq!(site.get("/b/site").await.0, 200);
    assert_eq!(site.make_key(&site.code(), &a_key("1")).await.0, 204);
    site.stop();

    let again = folder.site(&[]).await;
    assert!(again.opens_with(&a_key("1")).await);
    assert!(!again.stop().contains("code_"));
}

#[tokio::test]
async fn a_code_that_was_not_used_ends_with_the_next_start() {
    let folder = Folder::new();
    let first = folder.site(&[]).await;
    let a = first.code();
    first.stop();
    let second = folder.site(&[]).await;
    let b = second.code();
    assert_eq!(second.make_key(&a, &a_key("a")).await.0, 401);
    assert_eq!(second.make_key(&b, &a_key("b")).await.0, 204);
    second.stop();

    let new_key = folder.site(&["--new-key"]).await;
    let c = new_key.code();
    new_key.stop();
    let without = folder.site(&[]).await;
    assert_eq!(without.make_key(&c, &a_key("c")).await.0, 401);
    assert!(without.opens_with(&a_key("b")).await);
}

#[tokio::test]
async fn a_new_key_ends_the_old_one() {
    let folder = with_a_key().await;
    let site = folder.site(&["--new-key"]).await;
    assert!(site.opens_with(&a_key("1")).await, "until it is replaced");
    assert_eq!(site.make_key(&site.code(), &a_key("2")).await.0, 204);
    assert!(!site.opens_with(&a_key("1")).await);
    assert!(site.opens_with(&a_key("2")).await);
}

#[tokio::test]
async fn the_environments_fingerprint_counts_and_prints_no_code() {
    let folder = Folder::new();
    // What an earlier start stored gives way to it.
    let before = folder.site(&[]).await;
    let old = before.code();
    before.stop();

    let code = format!("code_{:0>32}", "7");
    let fingerprint = sha256_hex(code.as_bytes());
    let env = [(CODE_FINGERPRINT_KEY, fingerprint.as_str())];
    for args in [&[][..], &["--new-key"]] {
        let site = folder.site_with(args, &env, Output::Terminal).await;
        let printed = site.printed();
        assert!(!printed.contains("code_"), "{printed}");
        assert!(printed.contains(CODE_FINGERPRINT_KEY), "{printed}");
        assert_eq!(site.make_key(&old, &a_key("1")).await.0, 401);
        assert_eq!(site.make_key(&code, &a_key("7")).await.0, 204);
    }
    let site = folder.site_with(&[], &env, Output::Terminal).await;
    let printed = site.stop();
    assert_eq!(printed.lines().count(), 3, "nothing is new: {printed}");
}

#[tokio::test]
async fn a_start_prints_the_sentences_and_nothing_else() {
    let folder = Folder::new();
    let data = folder.path("data");
    let data = data.display();
    // The second time, there is a database and still no key.
    for _ in 0..2 {
        let site = folder.site(&[]).await;
        let (port, code) = (site.port, site.code());
        assert_eq!(
            site.stop(),
            format!(
                "Your site runs at http://localhost:{port}\n\
                 It has no key yet. Open this link in a browser on this computer. It works \
                 once, and gives you the key:\n  http://localhost:{port}/b/site#{code}\n\
                 Then publish your pages there. Until then visitors read \"This site has no pages \
                 yet.\"\n\
                 Does this computer have no screen, or do you want others to see the site? Stop the \
                 program and start it with --address and your https address first.\n\
                 Everything is kept in the folder {data}. To make a copy, stop the program and \
                 copy that folder.\nTo stop, press Ctrl+C.\n"
            )
        );
    }

    let site = folder.site(&["--address", "https://bakery.example/"]).await;
    let printed = site.stop();
    let start = "Your site runs at https://bakery.example\nIt has no key yet. Open this link in \
                 a browser. It works once, and gives you the key:\n  \
                 https://bakery.example/b/site#code_";
    assert!(printed.starts_with(start), "{printed}");
    assert!(!printed.contains("--address"), "{printed}");

    let folder = with_a_key().await;
    let site = folder.site(&["--new-key"]).await;
    let port = site.port;
    let printed = site.stop();
    let start = format!(
        "Your site runs at http://localhost:{port}\nOpen this link in a browser on this \
         computer. It works once, and gives you a new key. Until then the old key works:\n  \
         http://localhost:{port}/b/site#code_"
    );
    assert!(printed.starts_with(&start), "{printed}");

    let site = folder.site(&[]).await;
    let port = site.port;
    assert_eq!(
        site.stop(),
        format!(
            "Your site runs at http://localhost:{port}\nTo change it, open \
             http://localhost:{port}/b/site\nLost the key? Stop the program and start it with: \
             ./impresspress site --port {port} --new-key\n"
        )
    );
}

#[tokio::test]
async fn the_code_is_only_in_the_printed_link() {
    let folder = Folder::new();
    let trace = [("RUST_LOG", "trace")];
    let site = folder.site_with(&[], &trace, Output::Terminal).await;
    let code = site.code();
    assert_eq!(site.make_key(&code, &a_key("1")).await.0, 204);
    assert!(site.opens_with(&a_key("1")).await);
    let printed = site.stop();
    assert!(printed.contains("DEBUG"), "it logs");
    let lines: Vec<_> = printed.lines().filter(|l| l.contains("code_")).collect();
    // The names of a column and of a setting have it too.
    let secret = lines.iter().filter(|line| line.contains(&code[5..]));
    assert_eq!(secret.count(), 1, "{lines:#?}");
    assert!(!printed.contains(&a_key("1")), "the key is not printed");
}

/// Whoever starts it as a service or sends its output to a file keeps what it
/// prints, and others can read that.
#[tokio::test]
async fn without_a_terminal_the_link_is_in_a_file() {
    let folder = Folder::new();
    let file = folder.path("data/impresspress.db.link-to-the-key.txt");
    let trace = [("RUST_LOG", "trace")];
    // What a program that was killed left there.
    std::fs::create_dir(folder.path("data")).expect("a folder");
    std::fs::write(&file, "an old link").expect("a file");

    let site = folder.site_with(&[], &trace, Output::Pipe).await;
    assert!(site.printed().contains(&format!("  {}\n", file.display())));
    let mode = std::fs::metadata(&file).expect("the file").permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
    let link = std::fs::read_to_string(&file).expect("the link");
    let (address, code) = link.trim_end().split_once('#').expect("a code");
    assert_eq!(address, format!("http://localhost:{}/b/site", site.port));
    assert_eq!(site.make_key(code, &a_key("1")).await.0, 204);
    assert!(!site.stop().contains(&code[5..]));
    assert!(!file.exists(), "it is of no use any more");

    let again = folder.site_with(&[], &[], Output::Pipe).await;
    assert!(!file.exists());
    assert!(!again.stop().contains("link-to-the-key"));
}

#[tokio::test]
async fn a_site_whose_output_and_errors_nobody_reads_goes_on() {
    let folder = Folder::new();
    let (own, port) = own_port();
    // With a log at every request.
    let trace = [("RUST_LOG", "trace")];
    let mut program = folder.program(&["site", "--port", &port.to_string()], &trace);
    let mut process = program.stdout(Stdio::piped()).spawn().expect("start it");
    drop(process.stdout.take());
    drop(process.stderr.take());
    let mut site = Running {
        process,
        printed: Arc::default(),
        errors: Arc::default(),
        port,
        _own: own,
    };
    let start = Instant::now();
    let health = format!("http://127.0.0.1:{port}/health");
    while reqwest::get(&health).await.is_err() {
        assert!(start.elapsed() < SERVER_PATIENCE, "no answer");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The link is written before the sentences are.
    while !folder
        .path("data/impresspress.db.link-to-the-key.txt")
        .exists()
    {
        assert!(start.elapsed() < SERVER_PATIENCE, "no link");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let answer = reqwest::get(&health).await.expect("it still answers");
    assert_eq!(answer.status(), 200);
    let ended = site.process.try_wait().expect("ask for its status");
    assert_eq!(ended, None);
}

#[tokio::test]
async fn a_second_start_on_the_folder_is_refused() {
    let folder = Folder::new();
    let site = folder.site(&[]).await;
    let (_own, port) = own_port();
    // On the same port too: that it runs already says more.
    for port in [site.port, port] {
        let said = folder.refused(&["site", "--port", &port.to_string()], &[]);
        assert_eq!(
            said,
            "This site is running already. Stop that program first.\n"
        );
    }
    assert_eq!(site.make_key(&site.code(), &a_key("1")).await.0, 204);
}

#[tokio::test]
async fn a_taken_port_is_said_in_one_sentence() {
    let folder = Folder::new();
    folder.site(&[]).await.stop();
    let stored = folder.setting(CODE_FINGERPRINT_KEY).await;
    assert!(stored.as_ref().is_some_and(|row| row.len() == 64));

    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("another program");
    let (_own, free) = own_port();
    let _also_taken = std::net::TcpListener::bind(("::1", free)).expect("another program");
    for port in [taken.local_addr().expect("its address").port(), free] {
        let said = folder.refused(&["site", "--port", &port.to_string(), "--new-key"], &[]);
        let sentence = format!(
            "Another program uses port {port}. Choose another one: ./impresspress site --new-key \
             --port "
        );
        let other = said.trim_end().strip_prefix(&sentence);
        let other: u16 = other.and_then(|it| it.parse().ok()).expect(&said);
        assert!(other > port, "{said}");
    }
    assert_eq!(folder.setting(CODE_FINGERPRINT_KEY).await, stored);
}

/// The link says `localhost`, and a browser tries `::1` for it before
/// `127.0.0.1`.
#[tokio::test]
async fn nobody_else_gets_the_requests_for_localhost() {
    let folder = Folder::new();
    let site = folder.site(&[]).await;
    let other = std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], site.port));
    let refused = tokio::net::TcpStream::connect(other).await;
    let refused = refused.expect_err("a browser goes on to 127.0.0.1").kind();
    assert_eq!(refused, std::io::ErrorKind::ConnectionRefused);
    // The standard library's listener shares a port as far as that goes.
    let taken = std::net::TcpListener::bind(other).expect_err("the site keeps it");
    assert_eq!(taken.kind(), std::io::ErrorKind::AddrInUse);
    // Also with the port in `localhost` itself.
    let by_name = format!("http://localhost:{}/b/site", site.port);
    let answer = reqwest::get(by_name).await.expect("an answer");
    assert_eq!(answer.status(), 200);
    site.stop();
    std::net::TcpListener::bind(other).expect("the port is free again");

    // The other way round, and where the listener has both already.
    for (listen, other) in [("[::]:8090", "127.0.0.1"), ("0.0.0.0:8090", "::1")] {
        let env = [("IMPRESSPRESS_LISTEN", listen)];
        let site = folder.site_with(&[], &env, Output::Terminal).await;
        assert!(site.printed().contains("  http://localhost:"), "{listen}");
        std::net::TcpListener::bind((other, site.port)).expect_err(listen);
        assert_eq!(site.get("/health").await.0, 200, "{listen}");
    }
}

/// Two sites whose databases are in one folder.
#[tokio::test]
async fn each_database_has_a_lock_and_a_link_of_its_own() {
    let folder = Folder::new();
    let mut links = Vec::new();
    let mut sites = Vec::new();
    for name in ["a", "b"] {
        let (database, storage) = (format!("data/{name}.db"), format!("data/{name}"));
        let env = [
            ("IMPRESSPRESS_DB_PATH", database.as_str()),
            ("IMPRESSPRESS_STORAGE_ROOT", &storage),
        ];
        sites.push(folder.site_with(&[], &env, Output::Pipe).await);
        let link = folder.path(&format!("{database}.link-to-the-key.txt"));
        links.push(std::fs::read_to_string(link).expect("its link"));
    }
    assert_ne!(links[0], links[1]);
}

#[tokio::test]
async fn a_start_that_fails_leaves_no_link() {
    let folder = Folder::new();
    std::fs::create_dir(folder.path("data")).expect("a folder");
    std::fs::write(folder.path("data/storage"), "a file").expect("a file");
    let (_own, port) = own_port();
    folder.refused(&["site", "--port", &port.to_string()], &[]);
    assert!(folder.path("data/impresspress.db").exists(), "it began");
    let link = folder.path("data/impresspress.db.link-to-the-key.txt");
    assert!(!link.exists());
}

#[test]
fn a_folder_that_cannot_be_written_says_to_choose_another() {
    let folder = Folder::new();
    let closed = std::fs::Permissions::from_mode(0o500);
    std::fs::set_permissions(folder.0.path(), closed).expect("close the folder");
    let said = folder.refused(&["site"], &[("HOME", "/home/ana")]);
    let sentence = format!(
        "The site cannot write to the folder {}: Permission denied (os error 13). Choose another \
         folder: ./impresspress site --folder /home/ana/my-site\n",
        folder.0.path().display()
    );
    assert_eq!(said, sentence);
}

#[tokio::test]
async fn a_folder_with_accounts_is_refused_and_unchanged() {
    let folder = Folder::new();
    folder.everything(&[]).await.stop();
    let database = || std::fs::read(folder.path("data/impresspress.db")).expect("the database");
    let before = database();
    let said = folder.refused(&["site", "--folder", "."], &[]);
    assert_eq!(
        said,
        "This folder holds another ImpressPress, not a site. Start your site in a folder of its \
         own: ./impresspress site --folder my-site\n"
    );
    assert!(database() == before, "the database is as it was");
    assert!(!folder.path("data/impresspress.db.site.lock").exists());

    // Named by a setting, another folder would not help.
    let elsewhere = Folder::new();
    let named = folder.path("data/impresspress.db").display().to_string();
    let env = [("IMPRESSPRESS_DB_PATH", named.as_str())];
    assert_eq!(
        elsewhere.refused(&["site"], &env),
        "The database of your settings holds another ImpressPress, not a site. Give your site a \
         database of its own.\n"
    );

    // And that folder of its own is one.
    let site = folder.site(&["--folder", "my-site"]).await;
    let data = format!("in the folder {}.", folder.path("my-site/data").display());
    assert!(site.stop().contains(&data));
}

#[tokio::test]
async fn a_site_survives_a_start_without_the_word_site() {
    let folder = Folder::new();
    let site = folder.site(&[]).await;
    let (_, session) = site.make_key(&site.code(), &a_key("1")).await;
    let page = b"<h1>The bakery</h1>";
    let sha256 = sha256_hex(page);
    let file = format!("/b/site/api/files/{sha256}");
    let sent = site.send("PUT", &file, &session, page.to_vec()).await;
    assert_eq!(sent.status(), 204);
    let files = json!([{ "path": "index.html", "sha256": sha256, "size": page.len() }]);
    let version = json!({ "base": 0, "files": files }).to_string();
    let published = site
        .send("POST", "/b/site/api/versions", &session, version.into())
        .await;
    assert_eq!(published.status(), 201);
    let (status, shown) = site.get("/").await;
    assert!(status == 200 && shown.contains("The bakery"), "{shown}");
    site.stop();

    let everything = folder.everything(&[]).await;
    assert_eq!(everything.get("/b/auth/login").await.0, 200);
    everything.stop();

    let site = folder.site(&[]).await;
    assert_eq!(site.get("/").await, (200, shown));
    assert!(site.opens_with(&a_key("1")).await);
    assert!(!site.stop().contains("code_"));
}

#[tokio::test]
async fn an_address_that_is_none_of_a_site_is_refused() {
    let folder = Folder::new();
    for address in [
        "http://bakery.example",
        "http://192.168.1.5:8090",
        "bakery.example",
        "https://bakery.example/shop",
        "https://bakery.example/#shop",
    ] {
        let said = folder.refused(&["site", "--address", address], &[]);
        let sentence = "The address has to look like https://bakery.example, with nothing after \
                        it.\n";
        assert_eq!(said, sentence, "{address}");
    }
    assert!(!folder.path("data").exists());
    let site = folder.site(&["--address", "http://localhost:9000"]).await;
    let printed = site.stop();
    assert!(printed.contains("  http://localhost:9000/b/site#code_"));
}

/// The key travels over https or not at all, so a link to an address in the
/// network would lead nowhere.
#[tokio::test]
async fn an_address_in_the_network_needs_one_with_https() {
    let folder = Folder::new();
    for args in [&["site"][..], &["site", "--port", "8411"]] {
        let said = folder.refused(args, &[("IMPRESSPRESS_LISTEN", "8411")]);
        let sentence = "IMPRESSPRESS_LISTEN=8411 has to be an address with a port, for example \
                        127.0.0.1:8090\n";
        assert_eq!(said, sentence);
    }
    let env = [("IMPRESSPRESS_LISTEN", "192.168.1.5:8090")];
    let said = folder.refused(&["site"], &env);
    assert!(said.contains("--address https://bakery.example"), "{said}");
    assert!(!folder.path("data").exists());
}

#[tokio::test]
async fn port_replaces_only_the_port() {
    let folder = Folder::new();
    let env = [("IMPRESSPRESS_LISTEN", "0.0.0.0:8090")];
    let site = folder.site_with(&[], &env, Output::Terminal).await;
    let everywhere = format!("http://127.0.0.2:{}/health", site.port);
    let answer = reqwest::get(&everywhere).await.expect("an answer");
    assert_eq!(answer.status(), 200);
    site.stop();

    let site = folder.site(&[]).await;
    let everywhere = format!("http://127.0.0.2:{}/health", site.port);
    assert!(reqwest::get(&everywhere).await.is_err(), "only 127.0.0.1");
}

/// An https server on this computer is where every visitor seems to come from.
#[tokio::test]
async fn behind_a_proxy_on_this_computer_each_visitor_has_a_limit() {
    for host in ["127.0.0.1", "[::1]"] {
        let folder = Folder::new();
        let listen = format!("{host}:8090");
        let env = [("IMPRESSPRESS_LISTEN", listen.as_str())];
        let args = ["--address", "https://bakery.example"];
        let site = folder.site_with(&args, &env, Output::Terminal).await;
        for _ in 0..3 {
            assert_eq!(site.message(host, "203.0.113.1").await, 201, "{host}");
        }
        assert_eq!(site.message(host, "203.0.113.1").await, 429, "{host}");
        // The proxy writes its visitor's address behind what they sent.
        let chosen = "203.0.113.9, 203.0.113.1";
        assert_eq!(site.message(host, chosen).await, 429, "{host}");
        assert_eq!(site.message(host, "203.0.113.2").await, 201, "{host}");
    }
}

/// Where visitors reach the site without a proxy, they write the header
/// themselves. A setting that names proxies, or nobody, counts as it is.
#[tokio::test]
async fn a_visitor_cannot_choose_an_address_when_listening_outside() {
    let outside = ("IMPRESSPRESS_LISTEN", "0.0.0.0:8090");
    let others = ("IMPRESSPRESS_TRUSTED_PROXIES", "192.0.2.1");
    let nobody = ("IMPRESSPRESS_TRUSTED_PROXIES", "");
    for env in [outside, others, nobody] {
        let folder = Folder::new();
        let site = folder.site_with(&[], &[env], Output::Terminal).await;
        for n in 1..=3 {
            let visitor = format!("203.0.113.{n}");
            assert_eq!(site.message("127.0.0.1", &visitor).await, 201, "{env:?}");
        }
        assert_eq!(site.message("127.0.0.1", "203.0.113.4").await, 429);
    }
}

/// Two programs on the site of one database would give one number to two
/// versions, so the one whose lock another program took stops.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn a_site_that_another_program_took_over_stops() {
    use impresspress_native::{
        make_database_service,
        migration_lock::{hold_postgres_site, postgres::SITE_APPLICATION_NAME},
    };

    let server = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let name = format!("site_command_{}", uuid::Uuid::new_v4().simple());
    let (before, _) = server.rsplit_once('/').expect("a database");
    let url = format!("{before}/{name}");
    let database = make_database_service(Backend::Postgres, "", Some(&server))
        .await
        .expect("connect to PostgreSQL");
    // Test-fixture setup: a database of its own.
    let create = format!("CREATE DATABASE {name}");
    let created = database.exec_raw(&create, &[]).await;
    created.expect("create the database");

    let folder = Folder::new();
    let env = [
        ("IMPRESSPRESS_DB_TYPE", "postgres"),
        ("IMPRESSPRESS_DB_URL", url.as_str()),
    ];
    let mut site = folder.site_with(&[], &env, Output::Terminal).await;
    // Test-fixture setup: end the session from outside, and be faster.
    let end = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
               WHERE datname = $1 AND starts_with(application_name, $2)";
    let whose = [json!(name), json!(SITE_APPLICATION_NAME)];
    let sessions = database.query_raw(end, &whose).await;
    assert_eq!(sessions.expect("end the session").len(), 1);
    let start = Instant::now();
    let other = loop {
        let other = hold_postgres_site(Some(&url)).await;
        if let Some(other) = other.expect("try the lock") {
            break other;
        }
        assert!(start.elapsed() < SERVER_PATIENCE, "the site has it again");
    };

    let status = ended(&mut site.process).expect("it stops");
    assert_eq!(status.code(), Some(1));
    let errors = site.errors.lock().expect("the text").clone();
    let sentence = "Another program keeps this site now, so this one stops.\n";
    assert!(errors.ends_with(sentence), "{errors}");
    other.abort();
    let _ = other.await;
    let drop = format!("DROP DATABASE {name} WITH (FORCE)");
    let dropped = database.exec_raw(&drop, &[]).await;
    dropped.expect("drop the database");
}

#[tokio::test]
async fn the_command_is_printed_as_it_was_typed() {
    let folder = with_a_key().await;
    let data = folder.path("Ana's shop");
    std::fs::create_dir(&data).expect("a folder");
    std::fs::rename(folder.path("data"), data.join("data")).expect("move the site");
    let site = folder
        .site(&["--folder=Ana's shop", "--address", "https://bakery.example"])
        .await;
    let command = format!(
        "start it with: ./impresspress site --port {} '--folder=Ana'\\''s shop' --address \
         https://bakery.example --new-key\n",
        site.port
    );
    let printed = site.stop();
    assert!(printed.contains(&command), "{printed}");
}

/// A folder that holds something else under the name of the database.
#[test]
fn a_database_that_cannot_be_read_is_named_and_left_alone() {
    let folder = Folder::new();
    let file: &Path = &folder.path("data/impresspress.db");
    std::fs::create_dir(folder.path("data")).expect("a folder");
    std::fs::write(file, "a shopping list, long enough to be no database").expect("a file");
    let said = folder.refused(&["site"], &[]);
    assert!(said.contains(&file.display().to_string()), "{said}");
    let left = std::fs::read_to_string(file).expect("the file");
    assert!(left.starts_with("a shopping list"));
}
