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
    io::{ErrorKind, IsTerminal, Write},
    net::TcpListener,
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
    collect_app_env_vars, env_value, make_database_service, open_or_create, serve_until_shutdown,
    InfraConfig, LISTEN_VAR,
};
use impresspress_password::pepper::PasswordPeppers;
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::{introspect::build_list_tables, Backend};

use crate::{
    log_infrastructure, start_logging, start_native, AppHooks, IMPRESSPRESS_LISTENER_FLOW,
};

/// Where a site listens unless [`LISTEN_VAR`] says otherwise: on this computer
/// alone. Others reach it through an https server in front of it.
const LISTEN: &str = "127.0.0.1:8090";

/// What is logged unless `RUST_LOG` says otherwise. The site gives its answers
/// to no page of another origin, and that is how it should be: the CORS block
/// warns about it at the start and at each such request.
const LOG: &str = "warn,wafer_block_cors=error";

/// Beside the database, and locked while a site runs on it.
const LOCK_FILE: &str = "site.lock";

/// Beside the database: the link, when there is no terminal to show it on.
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
        infra.override_port(port).context("apply --port")?;
    }
    log_infrastructure(&infra);
    let is_given = address.is_some();
    let address = match address {
        Some(address) => address,
        None => address_on_this_computer(&infra, &options.typed)?,
    };

    // Before anything is written: the folder may be somebody else's.
    let tables = tables_of(&infra).await?;
    let has = |table: &str| tables.iter().any(|name| name == table);
    if has(users::TABLE) && !has(versions::TABLE) {
        bail!(
            "This folder holds another ImpressPress, not a site. Start your site in a folder of \
             its own: {}",
            command(&options.typed, "--folder", Some("my-site"))
        );
    }
    let database_file = Path::new(&infra.db_path);
    let _lock = lock(&database_file.with_file_name(LOCK_FILE))?;
    check_port(&infra.listen, &options.typed)?;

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

    let link_file = database_file.with_file_name(LINK_FILE);
    remove(&link_file)?;
    let shown = std::io::stdout().is_terminal();
    if let (Key::CanBeMade { code, .. }, false) = (&key, shown) {
        open_or_create(&link_file)
            .and_then(|mut file| writeln!(file, "{}", link(&address, code)))
            .with_context(|| format!("write the file {}", link_file.display()))?;
    }
    let says = Sentences {
        address: &address,
        is_given,
        typed: &options.typed,
        link_file: (!shown).then_some(&link_file),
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
        if let Err(e) = out.write_all(says.as_bytes()).and_then(|()| out.flush()) {
            tracing::warn!(error = %e, "nobody reads what this program prints");
        }
    })
    .await;
    // Whoever copies the folder now takes no link along.
    remove(&link_file)?;
    served.context("await shutdown signal")
}

/// The address that `--address` gave.
fn given_address(address: &str) -> anyhow::Result<SiteOrigin> {
    SiteOrigin::parse(address)
        .ok()
        .filter(|address| address.is_https() || address.is_loopback())
        .context("The address has to start with https://, for example https://bakery.example")
}

/// Where somebody on this computer opens the site, when that is an address the
/// owner's page takes a key at.
fn address_on_this_computer(infra: &InfraConfig, typed: &[OsString]) -> anyhow::Result<SiteOrigin> {
    let Some(address) = infra.address_to_open() else {
        bail!(
            "{LISTEN_VAR}={} has to be an address with a port, for example {LISTEN}",
            infra.listen
        );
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

/// Make this process the only site on the folder until it ends, however it
/// ends. Two of them could give one number to two versions.
fn lock(path: &Path) -> anyhow::Result<File> {
    let cannot = || format!("The site cannot write to the file {}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).with_context(cannot)?;
    }
    let file = open_or_create(path).with_context(cannot)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => {
            bail!("This site is running already. Stop that program first.")
        }
        Err(TryLockError::Error(e)) => Err(e).with_context(cannot),
    }
}

/// Say it in a sentence when the port cannot be opened. The listener opens it
/// for good once everything else is ready.
fn check_port(listen: &str, typed: &[OsString]) -> anyhow::Result<()> {
    let Err(e) = TcpListener::bind(listen) else {
        return Ok(());
    };
    let port = listen.rsplit(':').next().unwrap_or_default();
    let with_port = |port: u16| command(typed, "--port", Some(&port.to_string()));
    match e.kind() {
        ErrorKind::AddrInUse => {
            let next = port.parse().ok().and_then(|port: u16| port.checked_add(1));
            bail!(
                "Another program uses port {port}. Choose another one: {}",
                with_port(next.unwrap_or(8090))
            )
        }
        ErrorKind::PermissionDenied => bail!(
            "This computer does not let you use port {port}. Choose another one: {}",
            with_port(8090)
        ),
        _ => Err(e).with_context(|| format!("The site cannot listen on {listen}")),
    }
}

fn remove(file: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("delete the file {}", file.display()))
        }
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
        if first && !self.is_given {
            says.push_str(
                "Does this computer have no screen, or shall others see the site? Stop the \
                 program and start it with --address and your https address first.\n",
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
    let mut words = typed.iter().map(|word| word.to_string_lossy().into_owned());
    let mut command = vec![quoted(&program(&words.next().unwrap_or_default()))];
    while let Some(word) = words.next() {
        if word == option {
            // Its value is the next word.
            value.and_then(|_| words.next());
        } else if !word.starts_with(&format!("{option}=")) {
            command.push(quoted(&word));
        }
    }
    command.push(option.to_string());
    command.extend(value.map(str::to_string));
    command.join(" ")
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
fn quoted(word: &str) -> String {
    let is_plain =
        |c: char| c.is_alphanumeric() || "-_./:=@%+,".contains(c) || (cfg!(windows) && c == '\\');
    if !word.is_empty() && word.chars().all(is_plain) {
        word.to_string()
    } else if cfg!(windows) {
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
