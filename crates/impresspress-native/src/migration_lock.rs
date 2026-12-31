//! The database-level lock a native boot holds while it applies migrations.
//!
//! A native boot applies every pending block migration before it serves.
//! Two processes booting against one database at once — two replicas started
//! together, or a restart that overlaps the process it replaces — would each
//! read the same pending files and both try to apply them, racing each
//! other. The ledger's claim — each file's ledger row, first in its
//! transaction — decides which records a file: the other's transaction
//! rolls back and it goes on (`migration_helper`, "A failed file is decided
//! by the ledger"). But both still run the file's statements against one
//! schema at once, and a process that may already be serving sees that. The
//! lock keeps boots from racing at all; the claim is defence in depth behind
//! it.
//! [`MigrationLock::acquire`] makes them take turns: the second process waits
//! until the first has finished its boot, and only then reads which lists are
//! applied.
//!
//! Both locks are held by something the operating system or the database
//! server releases when the holder dies, so there is no lease to time out,
//! no take-over, and no window in which two processes both believe they hold
//! it:
//!
//! - **SQLite**: an exclusive `flock` on [`sqlite_lock_path`], a file next to
//!   the database. The kernel releases it when the file is closed — at the
//!   latest when the process exits, however it exits. Nothing can take it
//!   from a live holder. On Unix the file has the mode of the database,
//!   because whoever can open it can hold the lock.
//! - **PostgreSQL**: a session-level `pg_advisory_lock` on a connection of
//!   the lock's own. The server releases it when that session ends. The
//!   session can end under a live holder (a dropped connection, an operator
//!   terminating it), so the holder pings it every [`HEARTBEAT`] and reports
//!   a failed ping through [`MigrationLock::lost`]; the boot that holds the
//!   lock then stops, because another process may already hold it.

use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, Context, Result};
use tokio::{sync::watch, task::JoinHandle};

#[cfg(unix)]
use crate::database::{give_mode, mode_of, set_mode};
use crate::{database::open_or_create, InfraConfig};

/// How often the PostgreSQL holder pings its session.
pub const HEARTBEAT: Duration = Duration::from_secs(5);

/// How long the program that keeps a site waits for an answer about its lock.
/// After that it takes the session for broken.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// The SQLite lock file for the database at `db_path`: `<db_path>.migrate.lock`.
pub fn sqlite_lock_path(db_path: &str) -> PathBuf {
    PathBuf::from(format!("{db_path}.migrate.lock"))
}

/// A held migration lock. Release it with [`MigrationLock::release`] once the
/// boot's migrations have run, and stop the boot if [`MigrationLock::lost`]
/// resolves first.
pub struct MigrationLock {
    held: Held,
    lost: watch::Receiver<bool>,
}

enum Held {
    /// The locked file; closing it releases the lock.
    File(File),
    #[cfg(feature = "postgres")]
    Postgres {
        session: std::sync::Arc<tokio::sync::Mutex<postgres::Session>>,
        heartbeat: JoinHandle<()>,
    },
}

impl MigrationLock {
    /// Wait until this process holds the lock on the migrations of the
    /// database `infra` names.
    pub async fn acquire(infra: &InfraConfig) -> Result<Self> {
        match infra.db_type {
            wafer_sql_utils::Backend::Postgres => acquire_postgres(infra.db_url.as_deref()).await,
            wafer_sql_utils::Backend::Sqlite => {
                let lock = sqlite_lock_path(&infra.db_path);
                #[cfg(unix)]
                prepare_lock_file(&lock, Path::new(&infra.db_path), set_mode)?;
                Self::acquire_file(lock).await
            }
        }
    }

    /// Wait until this process holds an exclusive lock on the file at `path`,
    /// creating it if it does not exist.
    pub async fn acquire_file(path: PathBuf) -> Result<Self> {
        let file = open_lock_file(&path)?;
        let file = match file.try_lock() {
            Ok(()) => file,
            Err(std::fs::TryLockError::WouldBlock) => {
                tracing::info!(
                    lock = %path.display(),
                    "another process is applying migrations to this database; waiting for it"
                );
                // `File::lock` blocks the thread until the holder lets go, so
                // it waits on the blocking pool, not on a runtime worker.
                tokio::task::spawn_blocking(move || file.lock().map(|()| file))
                    .await
                    .context("wait for the migration lock")?
                    .with_context(|| format!("lock {}", path.display()))?
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("lock {}", path.display()));
            }
        };
        tracing::debug!(lock = %path.display(), "migration lock acquired");
        // No sender: a file lock is never lost, so `lost` stays pending.
        let (_, lost) = watch::channel(false);
        Ok(Self {
            held: Held::File(file),
            lost,
        })
    }

    /// Resolves once this process can no longer show it holds the lock — its
    /// PostgreSQL session stopped answering. Never resolves for a file lock,
    /// or while the lock is held.
    pub async fn lost(&self) {
        let mut lost = self.lost.clone();
        if lost.wait_for(|lost| *lost).await.is_err() {
            // No sender left without a loss reported: a file lock (which has
            // none), or a heartbeat task `release` ended.
            std::future::pending::<()>().await;
        }
    }

    /// Give the lock up.
    pub async fn release(self) -> Result<()> {
        match self.held {
            Held::File(file) => {
                file.unlock().context("release the migration lock")?;
            }
            #[cfg(feature = "postgres")]
            Held::Postgres { session, heartbeat } => {
                heartbeat.abort();
                session.lock().await.release().await?;
            }
        }
        Ok(())
    }
}

/// Open the lock file at `path`, creating it if it does not exist.
fn open_lock_file(path: &Path) -> Result<File> {
    open_or_create(path).with_context(|| format!("open the migration lock file {}", path.display()))
}

/// Make sure that the lock file `lock` of the database in the file `database`
/// is there, with the mode of the database, or with `0600` while there is
/// none. `set_mode` gives a file a mode; when it cannot, the log says so
/// ([`give_mode`]).
#[cfg(unix)]
fn prepare_lock_file(
    lock: &Path,
    database: &Path,
    set_mode: impl Fn(&Path, u32) -> std::io::Result<()>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    // Not `mode_of`: the database can be behind a link.
    let mode = match std::fs::metadata(database) {
        Ok(database) => database.permissions().mode() & 0o777,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0o600,
        Err(e) => {
            return Err(e).with_context(|| format!("find the database file {}", database.display()))
        }
    };
    if mode_of(lock)?.is_none() {
        open_lock_file(lock)?;
    }
    give_mode(lock, mode, set_mode)?;
    Ok(())
}

#[cfg(feature = "postgres")]
async fn acquire_postgres(url: Option<&str>) -> Result<MigrationLock> {
    let url = url.ok_or_else(|| {
        anyhow!("IMPRESSPRESS_DB_TYPE=postgres requires IMPRESSPRESS_DB_URL to be set")
    })?;
    let session = std::sync::Arc::new(tokio::sync::Mutex::new(postgres::Session::lock(url).await?));
    let (lost_tx, lost) = watch::channel(false);
    let heartbeat = tokio::spawn(postgres::beat(session.clone(), lost_tx));
    Ok(MigrationLock {
        held: Held::Postgres { session, heartbeat },
        lost,
    })
}

#[cfg(not(feature = "postgres"))]
async fn acquire_postgres(_url: Option<&str>) -> Result<MigrationLock> {
    Err(anyhow!(
        "IMPRESSPRESS_DB_TYPE=postgres but this binary was built without the `postgres` feature"
    ))
}

/// Be the one program that keeps the site in the PostgreSQL database at `url`,
/// until this process ends: `None` when another one does.
///
/// It is held like the migration lock, by a session of its own under another
/// key. When that session breaks or is silent, a new one takes the lock again,
/// however long the database is away. The task that is returned ends when
/// another program was faster: then this one has to stop.
#[cfg(feature = "postgres")]
pub async fn hold_postgres_site(url: Option<&str>) -> Result<Option<JoinHandle<()>>> {
    let url = url.context("IMPRESSPRESS_DB_URL is not set")?.to_string();
    let name = postgres::site_application_name();
    let mut session = postgres::Session::of_the_site(&url, &name).await?;
    if session.is_none() {
        return Ok(None);
    }
    Ok(Some(tokio::spawn(async move {
        loop {
            tokio::time::sleep(HEARTBEAT).await;
            if let Some(session) = &mut session {
                if let Ok(Ok(())) = tokio::time::timeout(PATIENCE, session.ping()).await {
                    continue;
                }
            }
            // Its connection is closed before there is a new one.
            session = None;
            let again = postgres::Session::of_the_site(&url, &name);
            match tokio::time::timeout(PATIENCE, again).await {
                Ok(Ok(Some(again))) => session = Some(again),
                Ok(Ok(None)) => return,
                Ok(Err(e)) => tracing::debug!(error = %e, "the site's lock is not back yet"),
                Err(_) => tracing::debug!("the database does not answer about the site's lock"),
            }
        }
    })))
}

/// Without the `postgres` feature there is no such database.
#[cfg(not(feature = "postgres"))]
pub async fn hold_postgres_site(_url: Option<&str>) -> Result<Option<JoinHandle<()>>> {
    acquire_postgres(None).await.map(|_| None)
}

/// The PostgreSQL lock: a session-level advisory lock on a connection of its
/// own.
#[cfg(feature = "postgres")]
pub mod postgres {
    use std::{str::FromStr, sync::Arc, time::Duration};

    use anyhow::{Context, Result};
    use sqlx::{
        postgres::{PgConnectOptions, PgConnection},
        ConnectOptions, Connection,
    };
    use tokio::sync::{watch, Mutex};

    use super::HEARTBEAT;

    /// The advisory-lock key every impresspress boot locks: the bytes of
    /// `"impressm"` (impresspress migrations) as a big-endian `i64`. Any key
    /// works as long as nothing else on the database locks the same one.
    pub const ADVISORY_KEY: i64 = i64::from_be_bytes(*b"impressm");

    /// The `application_name` of the lock's session, so an operator can find
    /// it in `pg_stat_activity` (and a test can end it).
    pub const APPLICATION_NAME: &str = "impresspress-migration-lock";

    /// The key of the program that keeps a site in the database, and what the
    /// `application_name` of its sessions starts with.
    pub const SITE_KEY: i64 = i64::from_be_bytes(*b"impresss");
    pub const SITE_APPLICATION_NAME: &str = "impresspress-site-lock";

    /// A name for the sessions of one program that no other program has, by
    /// which it knows them again. PostgreSQL cuts a name after 63 bytes; this
    /// one has 55.
    pub(super) fn site_application_name() -> String {
        format!("{SITE_APPLICATION_NAME}-{}", uuid::Uuid::new_v4().simple())
    }

    /// A lock's own session, holding [`ADVISORY_KEY`] or [`SITE_KEY`].
    pub struct Session {
        conn: PgConnection,
    }

    impl Session {
        /// Connect and wait until the session holds the lock.
        pub(super) async fn lock(url: &str) -> Result<Self> {
            let mut session = Self::open(url, APPLICATION_NAME).await?;
            let held = session.try_lock(ADVISORY_KEY).await;
            if !held.context("try the migration lock")? {
                tracing::info!(
                    "another process is applying migrations to this database; waiting for it"
                );
                sqlx::query("SELECT pg_advisory_lock($1)")
                    .bind(ADVISORY_KEY)
                    .execute(&mut session.conn)
                    .await
                    .context("wait for the migration lock")?;
            }
            tracing::debug!("migration lock acquired");
            Ok(session)
        }

        /// Connect as `name` and take [`SITE_KEY`], `None` when another program
        /// has it.
        ///
        /// The server can keep a session of this program, and the lock with it,
        /// after the program lost it, or never heard that it got the lock. The
        /// name tells it from another program's, and it is ended here.
        pub(super) async fn of_the_site(url: &str, name: &str) -> Result<Option<Self>> {
            let mut session = Self::open(url, name).await?;
            loop {
                let held = session.try_lock(SITE_KEY).await;
                if held.context("try the site's lock")? {
                    return Ok(Some(session));
                }
                let is_own = session.end_own_holder(SITE_KEY, name).await;
                if is_own.context("ask who has the site's lock")? == Some(false) {
                    return Ok(None);
                }
                // It is free now, or in a moment.
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        /// Whether the session that holds the lock `key` is called `name`; it is
        /// then told to end. `None` when nobody holds the lock any more.
        async fn end_own_holder(&mut self, key: i64, name: &str) -> Result<Option<bool>> {
            // PostgreSQL shows a key as its two halves, and `objsubid` 1 says so.
            Ok(sqlx::query_scalar(
                "SELECT CASE WHEN a.application_name = $2 \
                 THEN pg_terminate_backend(a.pid) IS NOT NULL ELSE false END \
                 FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
                 WHERE l.locktype = 'advisory' AND l.granted AND l.objsubid = 1 \
                 AND (l.classid::bigint << 32 | l.objid::bigint) = $1 \
                 AND l.database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .bind(key)
            .bind(name)
            .fetch_optional(&mut self.conn)
            .await?)
        }

        /// A new session called `name`.
        async fn open(url: &str, name: &str) -> Result<Self> {
            let conn = PgConnectOptions::from_str(url)
                .context("parse IMPRESSPRESS_DB_URL")?
                .application_name(name)
                .connect()
                .await
                .context("open the lock's PostgreSQL session")?;
            Ok(Self { conn })
        }

        /// Whether the session holds the lock `key` now.
        async fn try_lock(&mut self, key: i64) -> Result<bool> {
            Ok(sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
                .bind(key)
                .fetch_one(&mut self.conn)
                .await?)
        }

        pub(super) async fn ping(&mut self) -> Result<()> {
            Ok(self.conn.ping().await?)
        }

        /// Unlock and close the session.
        pub(super) async fn release(&mut self) -> Result<()> {
            sqlx::query("SELECT pg_advisory_unlock($1)")
                .bind(ADVISORY_KEY)
                .execute(&mut self.conn)
                .await
                .context("release the migration lock")?;
            Ok(())
        }
    }

    /// Ping the session until the task is aborted; report the lock lost on
    /// the first failed ping — the session, and the lock it holds, may be
    /// gone, and another process may already hold it.
    pub(super) async fn beat(session: Arc<Mutex<Session>>, lost: watch::Sender<bool>) {
        loop {
            tokio::time::sleep(HEARTBEAT).await;
            if let Err(e) = session.lock().await.ping().await {
                tracing::error!(error = %e, "the migration lock's PostgreSQL session failed");
                lost.send_replace(true);
                return;
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use impresspress_core::test_support::CapturedEvents;

    use super::*;

    /// A lock file that others can open and whose mode stays as it is stops no
    /// start: the log names it. One that they can open no further than the
    /// database is not worth a second warning.
    #[test]
    fn a_lock_file_whose_mode_cannot_be_changed_is_a_warning() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("site.db");
        let lock = dir.path().join("site.db.migrate.lock");
        for file in [&database, &lock] {
            std::fs::write(file, "").expect("create a file");
        }
        set_mode(&lock, 0o644).expect("open it to others");

        for (database_mode, warned) in [(0o600, vec![lock.display().to_string()]), (0o644, vec![])]
        {
            set_mode(&database, database_mode).expect("set the database's mode");
            let log = CapturedEvents::install();
            prepare_lock_file(&lock, &database, |_, _| {
                Err(std::io::ErrorKind::PermissionDenied.into())
            })
            .expect("the start goes on");
            let files: Vec<String> = log
                .events()
                .into_iter()
                .filter(|event| event.level == tracing::Level::WARN)
                .map(|event| event.fields["file"].clone())
                .collect();
            assert_eq!(files, warned, "beside a database of mode {database_mode:o}");
            assert_eq!(mode_of(&lock).expect("find the lock file"), Some(0o644));
        }
    }
}
