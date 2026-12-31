//! `impresspress site`: a site on somebody's own computer. It needs no
//! setting, keeps everything in one folder, and gives its owner a link that
//! makes the key.
//!
//! Whoever starts it reads what it says and may be no developer, so each case
//! is one or two sentences with the next thing to do, and the log is quiet.
//!
//! The one-time code in the link is a secret until it is used. It is shown on a
//! terminal and nowhere else: not through the log, and when the output goes to
//! a file or to the journal of a service, the link goes to a file that only its
//! owner can read ([`LINK_FILE`]). A code ends with the program's next start.

use std::{
    ffi::OsString,
    fs::{File, TryLockError},
    io::{self, ErrorKind, IsTerminal, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{anyhow, bail, Context};
use impresspress_core::{
    blocks::{
        auth::repo::users,
        site::{
            config::CODE_FINGERPRINT_KEY,
            keys::{self, NewCode},
            versions,
        },
    },
    platform_state::variables::usable_env_exports,
    site_address::SiteOrigin,
};
use impresspress_native::{
    collect_app_env_vars, env_text, env_value, make_database_service,
    migration_lock::hold_postgres_site, open_or_create, serve_until_shutdown, InfraConfig,
    LISTEN_VAR, TRUSTED_PROXIES_VAR,
};
use impresspress_password::pepper::PasswordPeppers;
use tokio::net::TcpSocket;
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::{introspect::build_list_tables, Backend};

use crate::{
    log_infrastructure, start_logging, start_native, AppHooks, IMPRESSPRESS_LISTENER_FLOW,
};

/// Where a site listens unless [`LISTEN_VAR`] says otherwise: on this computer
/// alone. Others reach it through an https server in front of it.
const LISTEN: &str = "127.0.0.1:8090";

/// The proxies that a site trusts to say who their visitor is, unless
/// [`TRUSTED_PROXIES_VAR`] is there, while only this computer reaches it: the
/// https server in front of it. Without that, all visitors would come from one
/// address and share each limit that is per visitor. An empty setting names
/// nobody, so nobody is trusted.
const PROXIES_HERE: &str = "127.0.0.0/8,::1";

/// What is logged unless `RUST_LOG` says otherwise. The site gives its answers
/// to no page of another origin, and that is how it should be: the CORS block
/// warns about it at the start and at each such request.
const LOG: &str = "warn,wafer_block_cors=error";

/// What is behind the name of the database in that of the file beside it that
/// is locked while the site runs.
const LOCK_FILE: &str = "site.lock";

/// The same of the file for the link, when there is no terminal to show it on.
const LINK_FILE: &str = "link-to-the-key.txt";

/// What the command was given.
pub struct Options {
    /// The site's folder. What it keeps goes to `data/` there.
    pub folder: PathBuf,
    /// Takes the place of the port alone, wherever the site listens.
    pub port: Option<u16>,
    /// The address people open the site at, for what is printed.
    pub address: Option<String>,
    /// Make a one-time code although the site has a key.
    pub new_key: bool,
    /// The whole command as it was typed, for the sentences that repeat it.
    pub typed: Vec<OsString>,
}

/// What a start has to say about the key.
enum Key {
    /// The site has one.
    IsThere,
    /// This start made a code for a key.
    CanBeMade { code: NewCode, first: bool },
    /// The environment says which code makes one, and it is not known here.
    CodeOfTheEnvironment { first: bool },
}

/// Serve the site in a folder until shutdown.
///
/// The process's own environment counts as it does for [`run`](crate::run),
/// but no `.env` is read. Pages that lie in the folder are not served, because
/// a site has the ones its owner publishes.
///
/// # Errors
///
/// The error's text is for whoever typed the command.
pub async fn run(options: Options) -> anyhow::Result<()> {
    let address = options.address.as_deref().map(given_address).transpose()?;
    start_logging(LOG)?;
    let folder = std::path::absolute(&options.folder).context("find the site's folder")?;
    let mut infra =
        InfraConfig::from_env(&folder).context("read the IMPRESSPRESS_* infrastructure config")?;
    if env_value(LISTEN_VAR)?.is_none() {
        infra.listen = LISTEN.to_string();
    }
    if let Some(port) = options.port {
        let replaced = infra.override_port(port);
        replaced.map_err(|_| no_address(&infra.listen))?;
    }
    if env_text(TRUSTED_PROXIES_VAR)?.is_none() && is_only_here(&infra.listen) {
        infra.listener.trusted_proxies = Some(PROXIES_HERE.to_string());
    }
    log_infrastructure(&infra);
    let is_given = address.is_some();
    let address = match address {
        Some(address) => address,
        None => address_on_this_computer(&infra, &options.typed)?,
    };

    // Before anything is written: the folder may be somebody else's.
    if infra.db_type == Backend::Sqlite {
        if let Some(user) = user_to_be(Path::new(&infra.db_path))? {
            bail!(
                "This site belongs to the user {user}, who could not open what root writes \
                 there. Start it as that user: sudo -u {} {}",
                quoted(false, &user),
                as_typed(&options.typed)
            );
        }
    }
    let tables = tables_of(&infra).await?;
    let has = |table: &str| tables.iter().any(|name| name == table);
    let is_in_folder =
        infra.db_type == Backend::Sqlite && Path::new(&infra.db_path).starts_with(&folder);
    if has(users::TABLE) && !has(versions::TABLE) {
        if is_in_folder {
            bail!(
                "This folder holds another ImpressPress, not a site. Start your site in a folder \
                 of its own: {}",
                command(&options.typed, "--folder", Some("my-site"))
            );
        }
        bail!(
            "The database of your settings holds another ImpressPress, not a site. Give your \
             site a database of its own."
        );
    }
    let _lock = lock(&beside(&infra.db_path, LOCK_FILE)).map_err(|e| match e {
        NoLock::IsRunning => anyhow!(IS_RUNNING),
        NoLock::Io(e) if is_in_folder => anyhow!(
            "The site cannot write to the folder {}: {e}. Choose another folder: {}",
            folder.display(),
            command(&options.typed, "--folder", Some(&a_folder_to_try()))
        ),
        NoLock::Io(e) => anyhow!("The site cannot write beside {}: {e}", infra.db_path),
    })?;
    let is_taken = match infra.db_type {
        Backend::Sqlite => None,
        Backend::Postgres => match hold_postgres_site(infra.db_url.as_deref()).await? {
            None => bail!(IS_RUNNING),
            held => held,
        },
    };
    let is_localhost = !is_given && address.as_str().starts_with("http://localhost");
    let _held = take_port(&infra.listen, is_localhost)
        .map_err(|e| port_refused(&e, &infra.listen, is_localhost, &options.typed))?;

    let database = make_database_service(infra.db_type, &infra.db_path, infra.db_url.as_deref())
        .await
        .context("open the site's database")?;
    let has_key = has(keys::TABLE) && database.count(keys::TABLE, &[]).await? > 0;
    let env = collect_app_env_vars()?;
    let env_decides = usable_env_exports(&env).contains_key(CODE_FINGERPRINT_KEY);
    let key = if has_key && !options.new_key {
        Key::IsThere
    } else if env_decides {
        Key::CodeOfTheEnvironment { first: !has_key }
    } else {
        let code = keys::new_code().map_err(|e| anyhow!("no random bytes for a code: {e}"))?;
        Key::CanBeMade {
            code,
            first: !has_key,
        }
    };

    let link_file = LinkFile::new(beside(&infra.db_path, LINK_FILE))?;
    let shown = std::io::stdout().is_terminal();
    if let (Key::CanBeMade { code, .. }, false) = (&key, shown) {
        open_or_create(&link_file.0)
            .and_then(|mut file| writeln!(file, "{}", link(&address, code)))
            .with_context(|| format!("write the file {}", link_file.0.display()))?;
    }
    let says = Sentences {
        address: &address,
        is_given,
        typed: &options.typed,
        link_file: (!shown).then_some(&link_file.0),
        data: data_folder(&folder, &infra),
    }
    .about(&key);

    // The fingerprint of this start's code, or nothing, which ends the code of
    // an earlier start.
    let fingerprint = match key {
        Key::CanBeMade { code, .. } => code.fingerprint,
        Key::IsThere | Key::CodeOfTheEnvironment { .. } => String::new(),
    };
    let decided_settings = match env_decides {
        true => Vec::new(),
        false => vec![(CODE_FINGERPRINT_KEY, fingerprint)],
    };
    let hooks = AppHooks {
        decided_settings,
        ..super::hooks()
    };
    let wafer = start_native(
        &infra,
        database,
        &env,
        PasswordPeppers::default(),
        IMPRESSPRESS_LISTENER_FLOW,
        hooks,
    )
    .await?;
    let served = serve_until_shutdown(&wafer, || {
        // The site is there for its visitors also when nobody reads this.
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(says.as_bytes()).and_then(|()| out.flush());
    });
    let taken = async {
        match is_taken {
            Some(is_taken) => is_taken.await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        served = served => served.context("await shutdown signal"),
        _ = taken => {
            wafer.shutdown().await;
            bail!("Another program keeps this site now, so this one stops.")
        }
    }
}

/// Whether nobody but this computer reaches a site that listens on `listen`.
fn is_only_here(listen: &str) -> bool {
    let is_here = |address: SocketAddr| address.ip().is_loopback();
    let addresses = listen.to_socket_addrs();
    addresses.is_ok_and(|mut addresses| addresses.all(is_here))
}

fn no_address(listen: &str) -> anyhow::Error {
    anyhow!("{LISTEN_VAR}={listen} has to be an address with a port, for example {LISTEN}")
}

/// The address that `--address` gave.
fn given_address(address: &str) -> anyhow::Result<SiteOrigin> {
    SiteOrigin::parse(address)
        .ok()
        .filter(|address| address.is_https() || address.is_loopback())
        .context("The address has to look like https://bakery.example, with nothing after it.")
}

/// Where somebody on this computer opens the site, when that is an address the
/// owner's page takes a key at.
fn address_on_this_computer(infra: &InfraConfig, typed: &[OsString]) -> anyhow::Result<SiteOrigin> {
    let Some(address) = infra.address_to_open() else {
        return Err(no_address(&infra.listen));
    };
    SiteOrigin::parse(&address)
        .ok()
        .filter(SiteOrigin::is_loopback)
        .with_context(|| {
            format!(
                "The site listens on {}, but its key works only over https or on the same \
                 computer. Start it with its https address, for example: {}",
                infra.listen,
                command(typed, "--address", Some("https://bakery.example"))
            )
        })
}

/// Who has to start the site with this database when root does: the user it
/// belongs to, as `sudo` takes one.
#[cfg(unix)]
fn user_to_be(database: &Path) -> anyhow::Result<Option<String>> {
    use std::os::unix::fs::MetadataExt;

    let owner = match std::fs::metadata(database) {
        Ok(file) => file.uid(),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("look at {}", database.display())),
    };
    let users = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    Ok(other_user(
        rustix::process::geteuid().as_raw(),
        owner,
        &users,
    ))
}

/// Elsewhere there is no root.
#[cfg(not(unix))]
fn user_to_be(_database: &Path) -> anyhow::Result<Option<String>> {
    Ok(None)
}

/// The name of `owner` among `users`, the lines of `/etc/passwd`, or its number,
/// when root is somebody else.
#[cfg(unix)]
fn other_user(me: u32, owner: u32, users: &str) -> Option<String> {
    const ROOT: u32 = 0;
    if me != ROOT || owner == ROOT {
        return None;
    }
    let name = users.lines().find_map(|line| {
        let mut parts = line.split(':');
        let name = parts.next()?;
        (parts.nth(1)?.parse() == Ok(owner)).then_some(name)
    });
    Some(name.map_or_else(|| format!("#{owner}"), str::to_string))
}

/// The names of the tables that are there, read without changing anything.
async fn tables_of(infra: &InfraConfig) -> anyhow::Result<Vec<String>> {
    match infra.db_type {
        Backend::Sqlite => tables_in_file(Path::new(&infra.db_path))
            .with_context(|| format!("The database {} cannot be read", infra.db_path)),
        Backend::Postgres => {
            let database: Arc<dyn DatabaseService> =
                make_database_service(infra.db_type, &infra.db_path, infra.db_url.as_deref())
                    .await?;
            let rows = database
                .query_raw(&build_list_tables(Backend::Postgres), &[])
                .await
                .context("read the names of the tables")?;
            let names = rows.iter().filter_map(|row| row.data["name"].as_str());
            Ok(names.map(str::to_string).collect())
        }
    }
}

/// The database service would create the file, change its mode and write to it.
fn tables_in_file(file: &Path) -> anyhow::Result<Vec<String>> {
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    let read_only = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let database = rusqlite::Connection::open_with_flags(file, read_only)?;
    let mut names = database.prepare(&build_list_tables(Backend::Sqlite))?;
    let names = names.query_map([], |row| row.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// The file beside the database in the file `db_path` whose name is the
/// database's own and `what`.
fn beside(db_path: &str, what: &str) -> PathBuf {
    PathBuf::from(format!("{db_path}.{what}"))
}

const IS_RUNNING: &str = "This site is running already. Stop that program first.";

/// Why there is no [`lock`].
enum NoLock {
    IsRunning,
    Io(io::Error),
}

/// Make this process the only site on the database until it ends, however it
/// ends. Two of them could give one number to two versions, and the second
/// would end the code of the first.
fn lock(path: &Path) -> Result<File, NoLock> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(NoLock::Io)?;
    }
    let file = open_or_create(path).map_err(NoLock::Io)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(NoLock::IsRunning),
        Err(TryLockError::Error(e)) => Err(NoLock::Io(e)),
    }
}

/// A folder that whoever starts the program can write to: the folder that a
/// service starts in often is not one.
fn a_folder_to_try() -> String {
    let home = std::env::home_dir().unwrap_or_default();
    home.join("my-site").display().to_string()
}

/// Whether the site can listen on `listen`; the listener opens it for good once
/// everything else is ready.
///
/// `localhost` is two addresses, `127.0.0.1` and `::1`, and a browser tries
/// both. When the link says `localhost` and the site listens on one of them,
/// this takes the other: nobody can listen there while the socket is kept, and
/// a browser that tries it is refused at once and goes on to the site.
fn take_port(listen: &str, is_localhost: bool) -> io::Result<Option<TcpSocket>> {
    let here = TcpListener::bind(listen)?.local_addr()?;
    if !is_localhost {
        return Ok(None);
    }
    let (other, socket) = match here.is_ipv4() {
        true => (Ipv6Addr::LOCALHOST.into(), TcpSocket::new_v6()),
        false => (Ipv4Addr::LOCALHOST.into(), TcpSocket::new_v4()),
    };
    let other = SocketAddr::new(other, here.port());
    let taken = socket.and_then(|socket| {
        // As the listener does it: connections that ended a moment ago are in
        // nobody's way. Elsewhere than on Unix it would share the address.
        socket.set_reuseaddr(cfg!(unix))?;
        socket.bind(other)?;
        // And from here on nobody shares it.
        socket.set_reuseaddr(false)?;
        Ok(socket)
    });
    match taken {
        // `[::]` can be the IPv4 addresses too, and then needs no help.
        Ok(socket) => Ok(TcpListener::bind(listen).is_ok().then_some(socket)),
        Err(e) if e.kind() == ErrorKind::AddrInUse => Err(e),
        // This computer does not have that address.
        Err(_) => Ok(None),
    }
}

/// The sentence for an error of [`take_port`].
fn port_refused(
    e: &io::Error,
    listen: &str,
    is_localhost: bool,
    typed: &[OsString],
) -> anyhow::Error {
    let (host, port) = listen.rsplit_once(':').unwrap_or_default();
    let (why, from) = match e.kind() {
        ErrorKind::AddrInUse => (
            format!("Another program uses port {port}."),
            port.parse().unwrap_or(u16::MAX),
        ),
        ErrorKind::PermissionDenied => (
            format!("This computer does not let you use port {port}."),
            8090,
        ),
        _ => return anyhow!("The site cannot listen on {listen}: {e}"),
    };
    let is_free = |other: &u16| {
        other.to_string() != port && take_port(&format!("{host}:{other}"), is_localhost).is_ok()
    };
    match (from..=u16::MAX).find(is_free) {
        Some(free) => anyhow!(
            "{why} Choose another one: {}",
            command(typed, "--port", Some(&free.to_string()))
        ),
        None => anyhow!("{why} Choose another one."),
    }
}

/// The file for the link. It goes with the start that made it, however that
/// ends, so whoever copies the folder then takes no link along.
struct LinkFile(PathBuf);

impl LinkFile {
    /// Without what a program that was killed left there.
    fn new(file: PathBuf) -> anyhow::Result<Self> {
        remove(&file).with_context(|| {
            format!(
                "The site needs the name {} for a file of its own. Move away what is there",
                file.display()
            )
        })?;
        Ok(Self(file))
    }
}

impl Drop for LinkFile {
    fn drop(&mut self) {
        if let Err(e) = remove(&self.0) {
            tracing::warn!(error = %e, file = %self.0.display(), "cannot delete the link");
        }
    }
}

fn remove(file: &Path) -> io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The folder that a copy of the site is made of, unless a setting keeps a part
/// of the site elsewhere.
fn data_folder(folder: &Path, infra: &InfraConfig) -> Option<PathBuf> {
    let data = folder.join("data");
    let is_there = |path: &str| Path::new(path).starts_with(&data);
    let is_whole = infra.db_type == Backend::Sqlite
        && is_there(&infra.db_path)
        && infra.storage_type == "local"
        && is_there(&infra.storage_root);
    is_whole.then_some(data)
}

fn link(address: &SiteOrigin, code: &NewCode) -> String {
    format!("{}/b/site#{}", address.as_str(), code.code)
}

/// What a start says once the site is open.
struct Sentences<'a> {
    address: &'a SiteOrigin,
    /// Whether `--address` gave it.
    is_given: bool,
    typed: &'a [OsString],
    /// Where the link is, when it is not to be printed.
    link_file: Option<&'a PathBuf>,
    data: Option<PathBuf>,
}

impl Sentences<'_> {
    fn about(&self, key: &Key) -> String {
        let address = self.address.as_str();
        let runs = format!("Your site runs at {address}\n");
        let (first, how) = match key {
            Key::IsThere => {
                let new_key = command(self.typed, "--new-key", None);
                return format!(
                    "{runs}To change it, open {address}/b/site\nLost the key? Stop the program and \
                     start it with: {new_key}\n"
                );
            }
            Key::CanBeMade { code, first } => (*first, self.link(code, *first)),
            Key::CodeOfTheEnvironment { first } => (
                *first,
                format!(
                    "The setting {CODE_FINGERPRINT_KEY} is there, so no link is made here. Open \
                     the link that belongs to it. Or take the setting away and start again.\n"
                ),
            ),
        };
        let mut says = runs;
        if first {
            says.push_str("It has no key yet. ");
        }
        says.push_str(&how);
        if first {
            says.push_str(
                "Then publish your pages there. Until then visitors read \"This site has no pages \
                 yet.\"\n",
            );
        }
        if first && !self.is_given {
            says.push_str(
                "Does this computer have no screen, or do you want others to see the site? Stop \
                 the program and start it with --address and your https address first.\n",
            );
        }
        if let (true, Some(data)) = (first, &self.data) {
            says.push_str(&format!(
                "Everything is kept in the folder {}. To make a copy, stop the program and copy \
                 that folder.\n",
                data.display()
            ));
        }
        says.push_str("To stop, press Ctrl+C.\n");
        says
    }

    /// How to come to the key with `code`.
    fn link(&self, code: &NewCode, first: bool) -> String {
        let (which, link) = match self.link_file {
            None => ("this link", link(self.address, code)),
            Some(file) => ("the link in the file below", file.display().to_string()),
        };
        let place = match self.address.is_loopback() {
            true => " on this computer",
            false => "",
        };
        let gives = match first {
            true => "the key",
            false => "a new key. Until then the old key works",
        };
        format!(
            "Open {which} in a browser{place}. It works once, and gives you {gives}:\n  {link}\n"
        )
    }
}

/// The command as it was `typed`, with `option` in the place of what it said
/// about that before.
fn command(typed: &[OsString], option: &str, value: Option<&str>) -> String {
    command_on(cfg!(windows), typed, option, value)
}

fn command_on(windows: bool, typed: &[OsString], option: &str, value: Option<&str>) -> String {
    let quoted = |word: &str| quoted(windows, word);
    let mut words = typed.iter().map(|word| word.to_string_lossy().into_owned());
    let name = program(&words.next().unwrap_or_default());
    let mut command = vec![quoted(&name)];
    if windows && command[0] != name {
        // To PowerShell a quoted name alone is a text and not a program.
        command.insert(0, "&".to_string());
    }
    while let Some(word) = words.next() {
        if word == option {
            // Its value is the next word.
            value.and_then(|_| words.next());
        } else if !word.starts_with(&format!("{option}=")) {
            command.push(quoted(&word));
        }
    }
    command.push(option.to_string());
    command.extend(value.map(quoted));
    command.join(" ")
}

/// The command as it was `typed`.
fn as_typed(typed: &[OsString]) -> String {
    let words = typed
        .iter()
        .map(|word| quoted(false, &word.to_string_lossy()));
    words.collect::<Vec<_>>().join(" ")
}

/// PowerShell starts `.\impresspress.exe` by its whole path, which nobody
/// typed.
fn program(name: &str) -> String {
    let path = Path::new(name);
    let here = std::env::current_dir().ok();
    match path.file_name() {
        Some(file) if path.is_absolute() && path.parent() == here.as_deref() => {
            format!(".{}{}", std::path::MAIN_SEPARATOR, file.to_string_lossy())
        }
        _ => name.to_string(),
    }
}

/// `word` as it has to be typed.
fn quoted(windows: bool, word: &str) -> String {
    let is_plain =
        |c: char| c.is_alphanumeric() || "-_./:=@%+,".contains(c) || (windows && c == '\\');
    if !word.is_empty() && word.chars().all(is_plain) {
        word.to_string()
    } else if windows {
        format!("\"{word}\"")
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn an_option_takes_the_place_of_the_one_before() {
        for (words, option, value, command_now) in [
            (&["x", "site"][..], "--port", Some("2"), "x site --port 2"),
            (
                &["x", "site", "--port", "1", "--new-key"],
                "--port",
                Some("2"),
                "x site --new-key --port 2",
            ),
            (
                &["x", "site", "--port=1"],
                "--port",
                Some("2"),
                "x site --port 2",
            ),
            (
                &["x", "site", "--new-key", "--port", "1"],
                "--new-key",
                None,
                "x site --port 1 --new-key",
            ),
        ] {
            assert_eq!(command(&typed(words), option, value), command_now);
        }
    }

    #[test]
    fn powershell_starts_a_program_whose_path_is_quoted() {
        let typed = typed(&["C:\\My site\\impresspress.exe", "site"]);
        for (windows, now) in [
            (true, "& \"C:\\My site\\impresspress.exe\" site --new-key"),
            (false, "'C:\\My site\\impresspress.exe' site --new-key"),
        ] {
            assert_eq!(command_on(windows, &typed, "--new-key", None), now);
        }
        let plain = [OsString::from("C:\\bin\\impresspress.exe")];
        let now = command_on(true, &plain, "--new-key", None);
        assert_eq!(now, "C:\\bin\\impresspress.exe --new-key");
    }

    #[cfg(unix)]
    #[test]
    fn root_is_sent_to_the_user_whose_site_it_is() {
        const USERS: &str = "root:x:0:0:root:/root:/bin/bash\n\
                             site:x:998:997::/srv/site:/usr/sbin/nologin\n";
        for (me, owner, user) in [
            (0, 998, Some("site")),
            (0, 1234, Some("#1234")),
            (0, 0, None),
            (998, 998, None),
            (1000, 998, None),
        ] {
            assert_eq!(other_user(me, owner, USERS).as_deref(), user);
        }
        assert_eq!(quoted(false, "#1234"), "'#1234'");
    }

    #[test]
    fn a_port_that_was_refused_is_not_suggested() {
        for refused in [80, 8090] {
            let listen = format!("127.0.0.1:{refused}");
            let e = ErrorKind::PermissionDenied.into();
            let said = port_refused(&e, &listen, true, &typed(&["x", "site"])).to_string();
            let why = format!("This computer does not let you use port {refused}. Choose another");
            let suggested = said.rsplit(' ').next().and_then(|port| port.parse().ok());
            assert!(said.starts_with(&why), "{said}");
            assert!(suggested.is_some_and(|port: u16| port >= 8090), "{said}");
            assert_ne!(suggested, Some(refused), "{said}");
        }
    }

    #[test]
    fn a_program_in_the_current_folder_is_named_as_there() {
        let here = std::env::current_dir().expect("a folder");
        let shown = program(here.join("impresspress").to_str().expect("utf-8"));
        assert_eq!(shown, format!(".{}impresspress", std::path::MAIN_SEPARATOR));
        assert_eq!(program("impresspress"), "impresspress");
        let elsewhere = here.join("bin").join("impresspress");
        let elsewhere = elsewhere.to_str().expect("utf-8");
        assert_eq!(program(elsewhere), elsewhere);
    }
}
