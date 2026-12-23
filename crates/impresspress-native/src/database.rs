//! Database platform-service factories for native targets.
//!
//! - `make_database_service(db_type, db_path, db_url)` — dispatches on the
//!   dialect `IMPRESSPRESS_DB_TYPE` names (`InfraConfig::db_type`).
//! - `make_sqlite_database_service(path)` — wraps `wafer-block-sqlite`
//!   `SQLiteDatabaseService`.
//! - `make_postgres_database_service(url)` — feature-gated on `postgres`.
//!
//! Both services come from wafer-run and classify a write that duplicates a
//! primary or unique key as `DatabaseError::AlreadyExists` from the driver's
//! own code (`SQLITE_CONSTRAINT_UNIQUE`/`_PRIMARYKEY`, SQLSTATE `23505`). That
//! is part of the `DatabaseService` contract: `impresspress_core::blocks::crud`
//! answers `AlreadyExists` as a 409 and never re-reads a key to find out what
//! a refused write meant. wafer-run's `run_conformance` pins it for both;
//! `a_duplicate_insert_is_already_exists` below pins it for the SQLite service
//! as this crate opens it.

use std::{io::ErrorKind, path::Path, sync::Arc};

use anyhow::{anyhow, bail, Context, Result};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::Backend;

/// Construct the database service for the dialect `IMPRESSPRESS_DB_TYPE`
/// names (`InfraConfig::db_type`, parsed once where the env is read).
///
/// - [`Backend::Sqlite`] opens a SQLite database at `db_path`.
/// - [`Backend::Postgres`] connects to `db_url` (`IMPRESSPRESS_DB_URL`).
///   Requires the `postgres` cargo feature; without it (or with no `db_url`)
///   this is a hard boot error rather than a silent fallback to SQLite.
///
/// Centralises the dialect → factory dispatch so the boot path can't log
/// `db = postgres` while silently running SQLite.
///
/// # Errors
///
/// Returns an error when `postgres` is requested but the feature is off /
/// `db_url` is missing, or when the underlying factory fails.
pub async fn make_database_service(
    db_type: Backend,
    db_path: &str,
    db_url: Option<&str>,
) -> Result<Arc<dyn DatabaseService>> {
    match db_type {
        Backend::Sqlite => make_sqlite_database_service(db_path),
        Backend::Postgres => make_postgres_database_service_dispatch(db_url).await,
    }
}

/// Postgres branch of [`make_database_service`], split out so the
/// feature-gate + missing-url error live in one place.
#[cfg(feature = "postgres")]
async fn make_postgres_database_service_dispatch(
    db_url: Option<&str>,
) -> Result<Arc<dyn DatabaseService>> {
    let url = db_url.ok_or_else(|| {
        anyhow!("IMPRESSPRESS_DB_TYPE=postgres requires IMPRESSPRESS_DB_URL to be set")
    })?;
    make_postgres_database_service(url).await
}

/// Feature-off branch: postgres was requested but the binary wasn't built
/// with the `postgres` feature. Fail loudly instead of running SQLite.
#[cfg(not(feature = "postgres"))]
async fn make_postgres_database_service_dispatch(
    _db_url: Option<&str>,
) -> Result<Arc<dyn DatabaseService>> {
    Err(anyhow!(
        "IMPRESSPRESS_DB_TYPE=postgres but this binary was built without the \
         `postgres` feature; rebuild with `--features impresspress-native/postgres` \
         (or set IMPRESSPRESS_DB_TYPE=sqlite)"
    ))
}

/// Open the SQLite database in the file `path` and wrap it in
/// `Arc<dyn DatabaseService>`. A file that is not there is created, with the
/// folders it is in.
///
/// On Unix only the user this process runs as, and root, can open the database
/// and the `-wal` and `-shm` files SQLite keeps beside it, which hold its
/// newest rows: a new file is created with mode `0600`, and an open takes away
/// the access that an existing one gives to other users. On Windows the files
/// have the access rights of the folder they are in.
///
/// # Errors
///
/// Returns an error if `path` is not a file, if the file cannot be created or
/// opened, if its mode cannot be changed (it belongs to another user), or if
/// the SQLite handle fails to initialise.
pub fn make_sqlite_database_service(path: &str) -> Result<Arc<dyn DatabaseService>> {
    prepare_database_file(Path::new(path))?;
    let svc = wafer_block_sqlite::service::SQLiteDatabaseService::open(path)
        .with_context(|| format!("open SQLite database at {path}"))?;
    Ok(Arc::new(svc))
}

/// Make sure that the database file `path` is there and that no other user can
/// open it, before SQLite does: SQLite would create it with the mode that any
/// new file gets, and it gives the side files the mode of the database.
fn prepare_database_file(path: &Path) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("create the database's folder {}", folder.display()))?;
    }
    match std::fs::metadata(path) {
        // Not opened here: a process that closes any handle of a file gives up
        // the locks its other handles hold on it, SQLite's included.
        Ok(found) if found.is_file() => {}
        Ok(_) => bail!("the database's path {} is not a file", path.display()),
        Err(e) if e.kind() == ErrorKind::NotFound => create_database_file(path)
            .with_context(|| format!("create the database file {}", path.display()))?,
        Err(e) => {
            return Err(e).with_context(|| format!("find the database file {}", path.display()))
        }
    }
    #[cfg(unix)]
    close_to_others(path)?;
    Ok(())
}

fn create_database_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    // Not `create_new`: the path can be a link to a file that is not there yet.
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?;
    Ok(())
}

/// Take away the access that other users have to the database file `path` and
/// to its side files.
#[cfg(unix)]
fn close_to_others(path: &Path) -> Result<()> {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    // SQLite keeps the side files next to the file a link stands for.
    let database = path
        .canonicalize()
        .with_context(|| format!("find the database file {}", path.display()))?;
    for end in ["", "-wal", "-shm"] {
        let mut file = database.clone().into_os_string();
        file.push(end);
        let closed = std::fs::symlink_metadata(&file).and_then(|found| {
            let mode = found.permissions().mode();
            if found.is_file() && mode & 0o077 != 0 {
                std::fs::set_permissions(&file, Permissions::from_mode(mode & 0o700))
            } else {
                Ok(())
            }
        });
        match closed {
            // The side files come and go with the servers that open the database.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            closed => closed.with_context(|| {
                format!(
                    "close {} to other users (it has to belong to the server's user)",
                    file.display()
                )
            })?,
        }
    }
    Ok(())
}

/// Open a PostgreSQL connection via `url` and wrap it in
/// `Arc<dyn DatabaseService>`. Feature-gated.
///
/// Async because `PostgresDatabaseService::connect` is async.
///
/// # Errors
///
/// Returns an error if the connection cannot be established. The error names
/// the target by [`postgres_target`] only — never the URL itself, which
/// carries the password (`IMPRESSPRESS_DB_URL` reaches the boot log verbatim
/// otherwise).
#[cfg(feature = "postgres")]
pub async fn make_postgres_database_service(url: &str) -> Result<Arc<dyn DatabaseService>> {
    let svc = wafer_block_postgres::service::PostgresDatabaseService::connect(url)
        .await
        .with_context(|| format!("connect to Postgres at {}", postgres_target(url)))?;
    Ok(Arc::new(svc))
}

/// Describe a Postgres connection URL as `host[:port]/database` for error
/// messages, dropping the user info and the query string (either can carry
/// the password: `postgres://user:pw@host/db`, `...?password=pw`).
///
/// Anything this cannot split with certainty is described as an unparseable
/// URL rather than echoed: a password holding an unescaped `/`, `?`, `#` or
/// `@` moves the delimiters, so an `@` anywhere past the authority means the
/// user info may not end where the parse thinks it does. An authority with a
/// `:` but no `@` is refused too: `user:secret` (the `@host` forgotten) and
/// `host:port` cannot be told apart when the secret is numeric.
pub(crate) fn postgres_target(url: &str) -> String {
    const UNPARSEABLE: &str = "<unparseable URL, not shown>";
    let Some((_scheme, rest)) = url.split_once("://") else {
        return UNPARSEABLE.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if tail.contains('@') {
        return UNPARSEABLE.to_string();
    }
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None if authority.contains(':') => return UNPARSEABLE.to_string(),
        None => authority,
    };
    let database = tail
        .strip_prefix('/')
        .map_or("", |p| p.split(['?', '#']).next().unwrap_or(""));
    if host.is_empty() {
        return UNPARSEABLE.to_string();
    }
    format!("{host}/{database}")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use wafer_core::interfaces::database::service::DatabaseError;

    use super::{make_sqlite_database_service, postgres_target};

    /// **The `DatabaseService` contract on the SQLite service this crate
    /// opens.** A create that repeats a primary key, or a `UNIQUE` column, is
    /// `AlreadyExists` — the 409 `crud` answers — and not `Internal`, the
    /// 500 a fault is.
    #[tokio::test]
    async fn a_duplicate_insert_is_already_exists() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("dup.db");
        let svc =
            make_sqlite_database_service(path.to_str().expect("utf-8 path")).expect("open sqlite");
        svc.exec_raw(
            "CREATE TABLE dup_t (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, \
             created_at TEXT, updated_at TEXT)",
            &[],
        )
        .await
        .expect("create table");
        let row = |id: &str, name: &str| {
            HashMap::from([
                ("id".to_string(), serde_json::json!(id)),
                ("name".to_string(), serde_json::json!(name)),
            ])
        };

        svc.create("dup_t", row("a", "first"))
            .await
            .expect("the first row lands");
        for (what, taken) in [
            ("primary key", row("a", "second")),
            ("unique column", row("b", "first")),
        ] {
            let err = svc.create("dup_t", taken).await.expect_err(what);
            assert!(
                matches!(err, DatabaseError::AlreadyExists(_)),
                "{what}: {err:?}"
            );
        }
    }

    #[cfg(unix)]
    fn mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;

        std::fs::metadata(path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
            .permissions()
            .mode()
            & 0o777
    }

    #[cfg(unix)]
    fn open_to_others(path: &std::path::Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }

    /// A database whose path is a link, to a file that is not there at first:
    /// the file and its side files, which are next to it and not next to the
    /// link, belong to this process's user.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_database_behind_a_link_belongs_to_the_server_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let files = ["", "-wal", "-shm"].map(|end| dir.path().join(format!("volume.db{end}")));
        let link = dir.path().join("site.db");
        std::os::unix::fs::symlink(&files[0], &link).expect("create the link");
        let open = || make_sqlite_database_service(link.to_str().expect("utf-8 path"));

        let first = open().expect("create the database");
        first
            .exec_raw("CREATE TABLE t (id TEXT PRIMARY KEY)", &[])
            .await
            .expect("write to it");
        assert_eq!(files.each_ref().map(|file| mode(file)), [0o600; 3]);

        for file in &files {
            open_to_others(file, 0o644);
        }
        let _second = open().expect("open it again");
        assert_eq!(files.each_ref().map(|file| mode(file)), [0o600; 3]);
    }

    /// A folder given as the database is refused as it is: its mode is not
    /// taken for that of a database.
    #[cfg(unix)]
    #[test]
    fn a_folder_is_refused_and_keeps_its_mode() {
        let dir = tempfile::tempdir().expect("temp dir");
        open_to_others(dir.path(), 0o755);
        let Err(error) = make_sqlite_database_service(dir.path().to_str().expect("utf-8 path"))
        else {
            panic!("a folder was opened as a database");
        };
        assert!(error.to_string().contains("is not a file"), "{error:#}");
        assert_eq!(mode(dir.path()), 0o755);
    }

    #[test]
    fn postgres_target_drops_user_info_and_query() {
        assert_eq!(
            postgres_target("postgres://app:hunter2@db.internal:5432/prod?sslmode=require"),
            "db.internal:5432/prod"
        );
        assert_eq!(
            postgres_target("postgresql://db.internal/prod?password=hunter2"),
            "db.internal/prod"
        );
        assert_eq!(postgres_target("postgres://app@[::1]:5432"), "[::1]:5432/");
        // No user info: a bare host is shown; a `host:port` is refused, the
        // price of never echoing `user:secret` with its `@host` forgotten.
        assert_eq!(
            postgres_target("postgres://db.internal/prod"),
            "db.internal/prod"
        );
        assert_eq!(
            postgres_target("postgres://db.internal:5432/prod"),
            "<unparseable URL, not shown>"
        );
    }

    #[test]
    fn postgres_target_never_echoes_a_url_it_cannot_split() {
        for url in [
            "postgres://app:hun/ter2@db/prod",
            "postgres://app:hun?ter2@db/prod",
            "postgres://app:hun#ter2@db/prod",
            "postgres://app:hun@ter2@db/prod",
            "host=db password=hunter2",
            "postgres://",
            "postgres://app:hunter2",
            "postgres://app:hunter2/prod",
        ] {
            let shown = postgres_target(url);
            assert!(
                !shown.contains("hunter2") && !shown.contains("hun"),
                "{url} -> {shown}"
            );
        }
    }

    /// The real factory, driven to a refused connection: the error chain the
    /// boot path prints (`{e:#}`) must not carry the password.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn connect_error_does_not_leak_the_password() {
        let Err(e) =
            super::make_postgres_database_service("postgres://u:hunter2@127.0.0.1:1/db").await
        else {
            panic!("nothing listens on port 1; the connect must fail");
        };
        let msg = format!("{e:#}");
        assert!(!msg.contains("hunter2"), "{msg}");
        assert!(msg.contains("127.0.0.1:1/db"), "{msg}");
    }
}
