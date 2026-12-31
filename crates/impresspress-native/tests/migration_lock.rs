//! The migration lock a native boot holds while it applies migrations: a
//! second process waits for it, and a holder that dies frees it — the kernel
//! closes a SQLite holder's lock file, the server ends a PostgreSQL holder's
//! session — with no take-over and no time-out.
//!
//! The SQLite tests run everywhere. The one for a killed holder kills a real
//! process: it runs this test binary again as the holder
//! ([`hold_the_lock_until_killed`], which does nothing unless the parent
//! names a lock file for it). The PostgreSQL test needs a server, so it is
//! `#[ignore]`d; CI's `test-postgres` job runs it with
//! `IMPRESSPRESS_TEST_POSTGRES_URL` naming a database.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use impresspress_native::migration_lock::{sqlite_lock_path, MigrationLock};

/// The env var naming the lock file the child holder takes.
const HOLD_VAR: &str = "IMPRESSPRESS_TEST_HOLD_MIGRATION_LOCK";

fn lock_path(dir: &tempfile::TempDir) -> PathBuf {
    sqlite_lock_path(
        dir.path()
            .join("lock.sqlite3")
            .to_str()
            .expect("utf-8 path"),
    )
}

/// Whether some process holds the lock on `path` right now.
fn is_held(path: &Path) -> bool {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .expect("open the lock file");
    match file.try_lock() {
        Ok(()) => false,
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(e)) => panic!("probe the lock: {e}"),
    }
}

/// The holder process, killed when dropped — so a failing assertion never
/// leaves it running and holding the lock.
struct Holder(std::process::Child);

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A second process waits while the first holds the lock, and gets it once
/// the first releases it.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_process_waits_until_the_first_releases() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = lock_path(&dir);
    let first = MigrationLock::acquire_file(path.clone())
        .await
        .expect("the first process takes the lock");
    let second_path = path.clone();
    let second = tokio::spawn(async move { MigrationLock::acquire_file(second_path).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!second.is_finished(), "the second process waits");
    first.release().await.expect("release");
    let second = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("the second process gets the lock once it is released")
        .expect("join")
        .expect("acquire");
    second.release().await.expect("release");
}

/// A holder that is killed mid-boot frees the lock: the kernel closes its
/// file, and the waiter gets it at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_holder_frees_the_lock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = lock_path(&dir);
    let mut holder = Holder(
        std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "hold_the_lock_until_killed",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(HOLD_VAR, &path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start the holder process"),
    );
    let mut waited = Duration::ZERO;
    while !is_held(&path) {
        assert!(
            waited < Duration::from_secs(10),
            "the holder never took the lock"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += Duration::from_millis(50);
    }

    let waiter_path = path.clone();
    let waiter = tokio::spawn(async move { MigrationLock::acquire_file(waiter_path).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !waiter.is_finished(),
        "the waiter waits while the holder lives"
    );

    holder.0.kill().expect("kill the holder");
    holder.0.wait().expect("reap the holder");
    tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("a killed holder frees the lock")
        .expect("join")
        .expect("acquire")
        .release()
        .await
        .expect("release");
}

/// The holder [`a_killed_holder_frees_the_lock`] runs as a process of its
/// own: takes the lock on the file it is given and holds it until killed.
/// Does nothing when run any other way.
#[tokio::test]
#[ignore = "a helper process, run by a_killed_holder_frees_the_lock"]
async fn hold_the_lock_until_killed() {
    let Some(path) = std::env::var_os(HOLD_VAR) else {
        return;
    };
    let _held = MigrationLock::acquire_file(PathBuf::from(path))
        .await
        .expect("take the lock");
    std::future::pending::<()>().await;
}

/// The lock file, a new one and one that is there, has the mode of the
/// database: beside one that is shared through its group it is open to the
/// group and to nobody else. While there is no database, only this process's
/// user can open it.
#[cfg(unix)]
#[tokio::test]
async fn the_lock_file_has_the_mode_of_the_database() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    let create = |file: &Path, mode| {
        std::fs::write(file, "").expect("create the file");
        std::fs::set_permissions(file, Permissions::from_mode(mode)).expect("set its mode");
    };
    for (database, lock, expected) in [
        (None, None, 0o600),
        (None, Some(0o644), 0o600),
        (Some(0o600), None, 0o600),
        (Some(0o600), Some(0o644), 0o600),
        (Some(0o660), None, 0o660),
        (Some(0o660), Some(0o664), 0o660),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        // The database can be behind a link; the lock file is beside the link.
        let path = dir.path().join("site.db");
        std::os::unix::fs::symlink(dir.path().join("volume.db"), &path).expect("create the link");
        let lock_path = sqlite_lock_path(path.to_str().expect("utf-8 path"));
        if let Some(mode) = database {
            create(&dir.path().join("volume.db"), mode);
        }
        if let Some(mode) = lock {
            create(&lock_path, mode);
        }

        let _held = MigrationLock::acquire(&sqlite(&path))
            .await
            .expect("take the lock");
        let mode = std::fs::metadata(&lock_path)
            .expect("the lock file is there")
            .permissions()
            .mode();
        let octal = |mode: Option<u32>| mode.map(|mode| format!("{:o}", mode & 0o777));
        assert_eq!(
            octal(Some(mode)),
            octal(Some(expected)),
            "the database had {:?} and the lock file {:?}",
            octal(database),
            octal(lock)
        );
    }
}

/// The settings of a server on the SQLite database at `db_path`.
#[cfg(unix)]
fn sqlite(db_path: &Path) -> impresspress_native::InfraConfig {
    impresspress_native::InfraConfig {
        listen: String::new(),
        db_type: wafer_sql_utils::Backend::Sqlite,
        db_path: db_path.to_str().expect("utf-8 path").to_string(),
        db_url: None,
        storage_type: "local".to_string(),
        storage_root: String::new(),
        model_cache_dir: String::new(),
        listener: Default::default(),
    }
}

/// On PostgreSQL the lock is a session-level advisory lock: a second process
/// waits for it, a holder whose session ends learns the lock is lost, and the
/// server hands the lock to the waiter without any take-over.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn the_postgres_lock_is_held_by_its_session() {
    use impresspress_native::{
        migration_lock::{postgres::APPLICATION_NAME, HEARTBEAT},
        InfraConfig,
    };

    let url = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let infra = || InfraConfig {
        listen: String::new(),
        db_type: wafer_sql_utils::Backend::Postgres,
        db_path: String::new(),
        db_url: Some(url.clone()),
        storage_type: "local".to_string(),
        storage_root: String::new(),
        model_cache_dir: String::new(),
        listener: Default::default(),
    };
    let db = impresspress_native::make_database_service(
        wafer_sql_utils::Backend::Postgres,
        "",
        Some(&url),
    )
    .await
    .expect("connect to PostgreSQL");

    let first = MigrationLock::acquire(&infra())
        .await
        .expect("the first process takes the lock");
    let second_infra = infra();
    let second = tokio::spawn(async move { MigrationLock::acquire(&second_infra).await });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!second.is_finished(), "the second process waits");

    // The first process's session ends — a crash, a dropped connection.
    // Test-fixture setup: end the held session from outside. The waiting
    // session carries the same application name, but has not got the lock:
    // only the holder is ended.
    db.query_raw(
        "SELECT pg_terminate_backend(a.pid) FROM pg_stat_activity a \
         JOIN pg_locks l ON l.pid = a.pid \
         WHERE a.application_name = $1 AND l.locktype = 'advisory' AND l.granted",
        &[serde_json::json!(APPLICATION_NAME)],
    )
    .await
    .expect("end the holder's session");

    tokio::time::timeout(HEARTBEAT * 2, first.lost())
        .await
        .expect("the holder learns its session, and the lock, are gone");
    let second = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("the server hands the lock to the waiter")
        .expect("join")
        .expect("acquire");
    second.release().await.expect("release");
}

/// The tests that take the site's lock, of which a database has one.
#[cfg(feature = "postgres")]
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Take the site's lock once the server lets go of it, which it does a moment
/// after a session ends.
#[cfg(feature = "postgres")]
async fn take_the_site(url: &str) -> tokio::task::JoinHandle<()> {
    use impresspress_native::migration_lock::{hold_postgres_site, HEARTBEAT};

    let start = std::time::Instant::now();
    loop {
        if let Some(held) = hold_postgres_site(Some(url)).await.expect("try the lock") {
            return held;
        }
        assert!(start.elapsed() < HEARTBEAT, "another one keeps it");
    }
}

/// One program keeps the site of a database, and takes the lock again when its
/// session breaks.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn one_program_keeps_the_site_of_a_postgres_database() {
    use impresspress_native::migration_lock::{
        hold_postgres_site, postgres::SITE_APPLICATION_NAME, HEARTBEAT,
    };

    let url = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let _alone = ONE_AT_A_TIME.lock().await;
    let hold = async |who: &str| hold_postgres_site(Some(&url)).await.expect(who);
    let first = take_the_site(&url).await;
    assert!(hold("the second").await.is_none());

    let postgres = wafer_sql_utils::Backend::Postgres;
    let db = impresspress_native::make_database_service(postgres, "", Some(&url))
        .await
        .expect("connect to PostgreSQL");
    // Test-fixture setup: end the session from outside.
    let end_the_session = async || {
        db.query_raw(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = $1",
            &[serde_json::json!(SITE_APPLICATION_NAME)],
        )
        .await
        .expect("end the session");
    };
    end_the_session().await;
    tokio::time::sleep(HEARTBEAT * 2).await;
    assert!(hold("the second, later").await.is_none());
    assert!(!first.is_finished(), "the first has it again");

    // The second is faster than the first, which hears of it.
    end_the_session().await;
    let second = take_the_site(&url).await;
    let heard = tokio::time::timeout(HEARTBEAT * 2, first).await;
    heard.expect("the first stops").expect("join");
    assert!(!second.is_finished());
    second.abort();
}

/// A connection can break without the server noticing. The lock is then still
/// this program's own, and no reason to stop.
#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server named by IMPRESSPRESS_TEST_POSTGRES_URL"]
async fn a_program_does_not_take_its_own_broken_session_for_another() {
    use impresspress_native::migration_lock::{hold_postgres_site, HEARTBEAT};
    use tokio::net::{TcpListener, TcpStream};

    let url = std::env::var("IMPRESSPRESS_TEST_POSTGRES_URL")
        .expect("IMPRESSPRESS_TEST_POSTGRES_URL must name a PostgreSQL database");
    let _alone = ONE_AT_A_TIME.lock().await;
    let (before, rest) = url.rsplit_once('@').expect("a user");
    let (server, database) = rest.split_once('/').expect("a database");

    // Between the two: the first connection ends for the program alone.
    let between = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let here = between.local_addr().expect("its address");
    let (cut, is_cut) = tokio::sync::oneshot::channel::<()>();
    let (server, mut is_cut) = (server.to_string(), Some(is_cut));
    let (parked, broken) = tokio::sync::oneshot::channel();
    let mut parked = Some(parked);
    let connections = tokio::spawn(async move {
        while let Ok((mut program, _)) = between.accept().await {
            let mut server = TcpStream::connect(&server).await.expect("the server");
            let (is_cut, parked) = (is_cut.take(), parked.take());
            tokio::spawn(async move {
                let copies = tokio::io::copy_bidirectional(&mut program, &mut server);
                match (is_cut, parked) {
                    (Some(is_cut), Some(parked)) => {
                        tokio::select! { _ = copies => {}, _ = is_cut => {} }
                        drop(program);
                        let _ = parked.send(server);
                    }
                    _ => drop(copies.await),
                }
            });
        }
    });

    let url = format!("{before}@{here}/{database}");
    let site = take_the_site(&url).await;
    cut.send(()).expect("cut the connection");
    let still_there = broken.await.expect("the server's end of it");
    tokio::time::sleep(HEARTBEAT * 3).await;
    assert!(!site.is_finished(), "the lock is its own");

    // Now the server notices, and the program has the lock again.
    drop(still_there);
    tokio::time::sleep(HEARTBEAT * 2).await;
    assert!(!site.is_finished());
    assert!(hold_postgres_site(Some(&url)).await.expect("try").is_none());
    site.abort();
    connections.abort();
}
