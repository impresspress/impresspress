//! The shipped files whose statements changed after databases had recorded them
//! (`migration_helper::earlier_texts`), on SQLite, through the real runner.
//!
//! - **The same effect:** the earlier text and the shipped one leave the same
//!   tables, over every row of the file's case table.
//! - **D1's limits:** an update that stopped at the earlier text goes on with
//!   the shipped one.
//! - **The record:** a database that ran the earlier text goes on, runs nothing
//!   and keeps its ledger row. Its list is stamped once, and the next build
//!   returns at once.
//! - **Nothing else:** the earlier text of any other file, and any other text
//!   of these two, is refused.

use std::{collections::BTreeMap, sync::Arc};

use impresspress_core::{
    blocks::{admin::ADMIN_BLOCK_ID, all_block_migrations},
    features::BLOCK_SETTINGS_CONFIG_KEY,
    migration_helper::{
        apply_pending, apply_pending_via_service, content_hash, earlier_texts::EARLIER_TEXTS,
        executable_statements, migration_set_hash, BlockMigrations, MigrationError, MigrationFile,
        MigrationOutcome, Refusal, RUN_MIGRATIONS_KEY,
    },
    platform_state::{
        applied_migrations::{self, AppliedMigration, Origin},
        block_settings,
    },
    test_support::TestContext,
};
use serde_json::{json, Value};
use wafer_block_sqlite::service::{SQLiteDatabaseService, StatementLimits};
use wafer_core::interfaces::database::service::{DatabaseService, RawStatement};
use wafer_sql_utils::Backend;

const KEYS: &str = "wafer_run__auth__api_keys";
const OBJECTS: &str = "impresspress__files__objects";
const SHARES: &str = "impresspress__files__cloud_shares";

/// A shipped file and a text it had before.
struct Changed {
    block: &'static str,
    file: &'static str,
    earlier: &'static str,
}

const AUTH_015: Changed = Changed {
    block: "wafer-run/auth",
    file: "015_api_key_expiry_canonical",
    earlier: include_str!(
        "../src/blocks/auth/migrations/history/015_api_key_expiry_canonical.537b64cc.sqlite.sql"
    ),
};

const FILES_006: Changed = Changed {
    block: "impresspress/files",
    file: "006_share_object_id",
    earlier: include_str!(
        "../src/blocks/files/migrations/history/006_share_object_id.57ec0ccd.sqlite.sql"
    ),
};

impl Changed {
    fn migrations(&self) -> &'static BlockMigrations {
        migrations_of(self.block)
    }

    /// The file's place in its block's list.
    fn at(&self) -> usize {
        self.migrations()
            .sqlite
            .iter()
            .position(|(name, _)| *name == self.file)
            .unwrap_or_else(|| panic!("{} ships {}", self.block, self.file))
    }

    /// The text this build ships.
    fn shipped(&self) -> &'static str {
        self.migrations().sqlite[self.at()].1
    }

    /// The block's list with this file as it was before.
    fn list_before(&self) -> Vec<MigrationFile<'static>> {
        let mut files = self.migrations().sqlite.to_vec();
        files[self.at()].1 = self.earlier;
        files
    }
}

fn migrations_of(block: &str) -> &'static BlockMigrations {
    all_block_migrations()
        .into_iter()
        .find(|migrations| migrations.block == block)
        .unwrap_or_else(|| panic!("{block} migrates"))
}

/// An empty database without limits on a statement: what native and the
/// browser run, and where the earlier texts ran.
fn unlimited() -> Arc<dyn DatabaseService> {
    Arc::new(SQLiteDatabaseService::open_in_memory().expect("open sqlite"))
}

/// An empty database that takes no more in one statement than D1.
fn limited_as_d1() -> Arc<dyn DatabaseService> {
    Arc::new(
        SQLiteDatabaseService::open_in_memory_with_limits(StatementLimits::D1)
            .expect("open sqlite"),
    )
}

async fn apply(
    db: &Arc<dyn DatabaseService>,
    block: &str,
    files: &[MigrationFile<'_>],
) -> Result<(), MigrationError> {
    apply_pending_via_service(db, Backend::Sqlite, block, files, &[]).await
}

/// `db` as it is when the update reaches `changed`: admin's list, whose tables
/// hold every block's record, and the block's own list before the file.
async fn before_the_file(
    db: Arc<dyn DatabaseService>,
    changed: &Changed,
) -> Arc<dyn DatabaseService> {
    apply(&db, ADMIN_BLOCK_ID, migrations_of(ADMIN_BLOCK_ID).sqlite)
        .await
        .expect("admin's list");
    apply(
        &db,
        changed.block,
        &changed.migrations().sqlite[..changed.at()],
    )
    .await
    .expect("the block's list before the file");
    db
}

async fn insert(db: &Arc<dyn DatabaseService>, table: &str, row: &[(&str, Value)]) {
    let columns: Vec<&str> = row.iter().map(|(column, _)| *column).collect();
    let values: Vec<Value> = row.iter().map(|(_, value)| value.clone()).collect();
    db.exec_raw(
        &format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            columns.join(", "),
            vec!["?"; columns.len()].join(", ")
        ),
        &values,
    )
    .await
    .unwrap_or_else(|e| panic!("seed {table} with {row:?}: {e}"));
}

const SEEDED_AT: &str = "2026-01-01T00:00:00Z";

async fn insert_user(db: &Arc<dyn DatabaseService>) {
    insert(
        db,
        "wafer_run__auth__users",
        &[
            ("id", json!("owner")),
            ("email", json!("owner@example.com")),
            ("display_name", json!("Owner")),
            ("created_at", json!(SEEDED_AT)),
            ("updated_at", json!(SEEDED_AT)),
        ],
    )
    .await;
}

async fn insert_key(db: &Arc<dyn DatabaseService>, id: &str, expires_at: Value, revoked_at: Value) {
    insert(
        db,
        KEYS,
        &[
            ("id", json!(id)),
            ("user_id", json!("owner")),
            ("name", json!(id)),
            ("key_hash", json!(id)),
            ("key_prefix", json!("sb_test")),
            ("created_at", json!(SEEDED_AT)),
            ("updated_at", json!(SEEDED_AT)),
            ("expires_at", expires_at),
            ("revoked_at", revoked_at),
        ],
    )
    .await;
}

type Rows = BTreeMap<String, BTreeMap<String, Value>>;

/// Every row of `table` by its id, every column as stored.
async fn rows(db: &Arc<dyn DatabaseService>, table: &str) -> Rows {
    db.query_raw(&format!("SELECT * FROM {table}"), &[])
        .await
        .unwrap_or_else(|e| panic!("read {table}: {e}"))
        .into_iter()
        .map(|record| (record.id, record.data.into_iter().collect()))
        .collect()
}

/// The schema as SQLite stores it: every table and index with its SQL.
async fn schema(db: &Arc<dyn DatabaseService>) -> Vec<String> {
    let mut schema: Vec<String> = db
        .query_raw("SELECT type, name, sql FROM sqlite_master", &[])
        .await
        .expect("read the schema")
        .into_iter()
        .map(|record| {
            format!(
                "{} {}: {}",
                record.data["type"], record.data["name"], record.data["sql"]
            )
        })
        .collect();
    schema.sort();
    schema
}

/// The time now as both files' `strftime` writes it.
fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The lines of a case table, each split at its tabs.
fn cases(table: &'static str) -> Vec<Vec<&'static str>> {
    table
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
        .collect()
}

/// The two entries, and that each is another text than the one shipped now.
#[test]
fn the_list_names_the_earlier_text_of_these_two_files() {
    let named: Vec<(&str, &str, Backend, &str)> = EARLIER_TEXTS
        .iter()
        .map(|earlier| {
            (
                earlier.block,
                earlier.file,
                earlier.dialect,
                earlier.content_sha256,
            )
        })
        .collect();
    let (auth_015, files_006) = (
        content_hash(AUTH_015.earlier),
        content_hash(FILES_006.earlier),
    );
    assert_eq!(
        named,
        [
            (AUTH_015.block, AUTH_015.file, Backend::Sqlite, &*auth_015),
            (
                FILES_006.block,
                FILES_006.file,
                Backend::Sqlite,
                &*files_006
            ),
        ]
    );
    assert_ne!(content_hash(AUTH_015.shipped()), auth_015);
    assert_ne!(content_hash(FILES_006.shipped()), files_006);
}

/// Both texts of auth's 015 over one key per line of its case table, and over
/// the keys that table cannot hold: no expiry, an empty one, one with a NUL
/// and keys revoked before.
#[tokio::test]
async fn both_texts_of_auth_015_leave_the_same_keys() {
    let mut keys: Vec<(String, Value, Value)> = cases(include_str!(
        "../src/blocks/auth/migrations/015_api_key_expiry_canonical.cases.tsv"
    ))
    .iter()
    .map(|case| (format!("case {}", case[0]), json!(case[0]), Value::Null))
    .collect();
    assert!(keys.len() > 50, "the cases are read");
    for (id, expires_at, revoked_at) in [
        ("no expiry", Value::Null, Value::Null),
        ("empty expiry", json!(""), Value::Null),
        (
            "a NUL after a readable one",
            json!("2026-06-01T12:00:00+00:00\u{0}junk"),
            Value::Null,
        ),
        (
            "readable, revoked before",
            json!("2026-06-01T12:00:00+00:00"),
            json!(SEEDED_AT),
        ),
        (
            "unreadable, revoked before",
            json!("never"),
            json!(SEEDED_AT),
        ),
        ("unreadable, revoked_at empty", json!("never"), json!("")),
    ] {
        keys.push((id.to_string(), expires_at, revoked_at));
    }

    let started = now();
    let mut left = Vec::new();
    for text in [AUTH_015.earlier, AUTH_015.shipped()] {
        let db = before_the_file(unlimited(), &AUTH_015).await;
        insert_user(&db).await;
        for (id, expires_at, revoked_at) in &keys {
            insert_key(&db, id, expires_at.clone(), revoked_at.clone()).await;
        }
        let mut files = AUTH_015.migrations().sqlite[..AUTH_015.at()].to_vec();
        files.push((AUTH_015.file, text));
        apply(&db, AUTH_015.block, &files).await.expect("015 runs");

        // The two runs may fall into different seconds.
        let ended = now();
        let mut table = rows(&db, KEYS).await;
        for row in table.values_mut() {
            for column in ["revoked_at", "updated_at"] {
                let stamped = row[column]
                    .as_str()
                    .is_some_and(|at| (started.as_str()..=ended.as_str()).contains(&at));
                if stamped {
                    row.insert(column.to_string(), json!("while 015 ran"));
                }
            }
        }
        left.push((table, schema(&db).await));
    }

    let (earlier, shipped) = (&left[0], &left[1]);
    let count = |column: &str| {
        earlier
            .0
            .values()
            .filter(|row| row[column] == json!("while 015 ran"))
            .count()
    };
    assert_eq!(earlier.0.len(), keys.len());
    assert!(
        count("revoked_at") > 0 && count("updated_at") > count("revoked_at"),
        "015 revokes some keys and respells others"
    );
    assert_eq!(earlier, shipped);
}

/// Both texts of files' 006 over one object and one share per line of its case
/// table, and a share whose file is gone. The tables have a nullable
/// `created_at`, as one made before the migrations declared it has, so that the
/// NULL cases can be stored.
#[tokio::test]
async fn both_texts_of_files_006_leave_the_same_shares() {
    let cases = cases(include_str!(
        "../src/blocks/files/migrations/006_share_object_id.cases.tsv"
    ));
    assert!(cases.len() > 30, "the cases are read");
    let value = |field: &str| match field {
        "\\N" => Value::Null,
        text => json!(text),
    };

    let mut left = Vec::new();
    for text in [FILES_006.earlier, FILES_006.shipped()] {
        let db = unlimited();
        for table in [OBJECTS, SHARES] {
            db.exec_raw(
                &format!(
                    "CREATE TABLE {table} \
                     (id TEXT PRIMARY KEY, bucket TEXT, key TEXT, created_at TEXT, updated_at TEXT)"
                ),
                &[],
            )
            .await
            .expect("a bare table");
        }
        for case in &cases {
            for (table, created_at) in [(OBJECTS, case[1]), (SHARES, case[2])] {
                insert(
                    &db,
                    table,
                    &[
                        ("id", json!(format!("{table} {}", case[0]))),
                        ("bucket", json!("cases")),
                        ("key", json!(case[0])),
                        ("created_at", value(created_at)),
                        ("updated_at", json!(SEEDED_AT)),
                    ],
                )
                .await;
            }
        }
        insert(
            &db,
            SHARES,
            &[
                ("id", json!("no file")),
                ("bucket", json!("cases")),
                ("key", json!("no file")),
                ("created_at", json!(SEEDED_AT)),
                ("updated_at", json!(SEEDED_AT)),
            ],
        )
        .await;
        let statements: Vec<RawStatement> = executable_statements(text)
            .into_iter()
            .map(|query| RawStatement {
                query,
                args: Vec::new(),
            })
            .collect();
        db.exec_raw_transaction(&statements)
            .await
            .expect("006 runs");
        left.push((
            rows(&db, OBJECTS).await,
            rows(&db, SHARES).await,
            schema(&db).await,
        ));
    }

    let bound = cases.iter().filter(|case| case[3] == "bound").count();
    assert!(bound > 0 && bound < cases.len());
    assert_eq!(left[0].1.len(), bound, "006 keeps the bound shares only");
    assert_eq!(left[0], left[1]);
}

/// An update of a database with D1's limits stops at the earlier text of
/// `changed`, with nothing of the file left, and this version goes on from
/// there to the end of the list.
async fn goes_on_where_the_earlier_text_stopped(db: &Arc<dyn DatabaseService>, changed: &Changed) {
    let recorded = ledger(db, changed.block).await;
    assert_eq!(recorded.len(), changed.at());

    let error = apply(db, changed.block, &changed.list_before())
        .await
        .expect_err("the earlier text does not run")
        .to_string();
    assert!(
        error.contains(changed.file) && error.contains("pattern too complex"),
        "{error}"
    );
    assert_eq!(ledger(db, changed.block).await, recorded);

    apply(db, changed.block, changed.migrations().sqlite)
        .await
        .expect("this version goes on");
    let row = ledger(db, changed.block)
        .await
        .into_iter()
        .find(|row| row.file_name == changed.file)
        .expect("the file is recorded");
    assert_eq!(
        (row.origin, row.content_sha256),
        (Origin::Ran, content_hash(changed.shipped()))
    );
    assert_eq!(
        ledger(db, changed.block).await.len(),
        changed.migrations().sqlite.len()
    );
}

/// The block's ledger rows, by file.
async fn ledger(db: &Arc<dyn DatabaseService>, block: &str) -> Vec<AppliedMigration> {
    let mut rows = applied_migrations::list_for_block_via_service(db, block)
        .await
        .expect("read the ledger");
    rows.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    rows
}

/// A key that has an expiry.
#[tokio::test]
async fn auth_015_runs_under_d1s_limits_over_a_key_that_expires() {
    let db = before_the_file(limited_as_d1(), &AUTH_015).await;
    insert_user(&db).await;
    insert_key(
        &db,
        "expires",
        json!("2099-06-01 12:00:00+00:00"),
        Value::Null,
    )
    .await;

    goes_on_where_the_earlier_text_stopped(&db, &AUTH_015).await;

    let keys = rows(&db, KEYS).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys["expires"]["expires_at"], json!("2099-06-01T12:00:00Z"));
    assert_eq!(keys["expires"]["revoked_at"], Value::Null);
}

/// A share of a file that is there, and one of a file that is gone.
#[tokio::test]
async fn files_006_runs_under_d1s_limits_over_a_share() {
    let db = before_the_file(limited_as_d1(), &FILES_006).await;
    insert(
        &db,
        OBJECTS,
        &[
            ("id", json!("the object")),
            ("bucket", json!("photos")),
            ("key", json!("a.png")),
            ("created_at", json!("2026-05-01T10:00:00.123456789+00:00")),
            ("updated_at", json!(SEEDED_AT)),
        ],
    )
    .await;
    for (id, key) in [("shared", "a.png"), ("orphan", "gone.png")] {
        insert(
            &db,
            SHARES,
            &[
                ("id", json!(id)),
                ("token", json!(id)),
                ("bucket", json!("photos")),
                ("key", json!(key)),
                ("created_at", json!("2026-05-02T10:00:00+00:00")),
                ("updated_at", json!(SEEDED_AT)),
            ],
        )
        .await;
    }

    goes_on_where_the_earlier_text_stopped(&db, &FILES_006).await;

    let shares = rows(&db, SHARES).await;
    assert_eq!(shares.len(), 1);
    assert_eq!(shares["shared"]["object_id"], json!("the object"));
}

/// The list hash the next build finds in its config snapshot.
fn found_by_the_next_build(ctx: &mut TestContext, block: &str, list_hash: &str) {
    ctx.set_config(RUN_MIGRATIONS_KEY, "1");
    ctx.set_config(
        BLOCK_SETTINGS_CONFIG_KEY,
        &json!({ block: { "migration": { "current_hash": list_hash } } }).to_string(),
    );
}

/// The first build of this version finds the list of the one before: it reads
/// the ledger, runs nothing, leaves every row as it is and stamps its own list.
/// The next one finds that and returns at once.
#[tokio::test]
async fn a_database_that_recorded_the_earlier_text_goes_on_and_keeps_its_record() {
    for changed in [AUTH_015, FILES_006] {
        let Changed { block, file, .. } = changed;
        let shipped = changed.migrations().sqlite;
        let before = changed.list_before();
        let mut ctx = TestContext::with_admin().await.running_as(block);
        assert_eq!(
            apply_pending(&ctx, block, &before, &[])
                .await
                .expect("the list before"),
            MigrationOutcome::Applied {
                files_run: before.len()
            }
        );
        let recorded = applied_migrations::list_for_block(&ctx.fixture(), block)
            .await
            .expect("read the ledger");
        let row = recorded
            .iter()
            .find(|row| row.file_name == file)
            .expect("the file is recorded");
        assert_eq!(row.content_sha256, content_hash(changed.earlier));

        found_by_the_next_build(&mut ctx, block, &migration_set_hash(&before));
        assert_eq!(
            apply_pending(&ctx, block, shipped, &[])
                .await
                .unwrap_or_else(|e| panic!("this version starts: {e}")),
            MigrationOutcome::Applied { files_run: 0 },
            "{file}"
        );
        assert_eq!(
            applied_migrations::list_for_block(&ctx.fixture(), block)
                .await
                .expect("read the ledger"),
            recorded,
            "{file}: the record is as it was"
        );
        let stamped = block_settings::list_all(&ctx.fixture())
            .await
            .expect("read the block settings")
            .into_iter()
            .find(|row| row.block_name == block)
            .expect("the block's row")
            .current_hash;
        assert_eq!(stamped, migration_set_hash(shipped), "{file}");

        found_by_the_next_build(&mut ctx, block, &stamped);
        assert_eq!(
            apply_pending(&ctx, block, shipped, &[])
                .await
                .expect("the next build"),
            MigrationOutcome::UpToDate,
            "{file}"
        );
    }
}

/// Texts main shipped before the ledger, which `EARLIER_TEXTS` does not name:
/// one of a third file, and an older one of auth's 015. A ledger that records
/// either is refused, and stays as it is.
#[tokio::test]
async fn any_other_earlier_text_is_refused() {
    for other in [
        Changed {
            block: "impresspress/files",
            file: "003_legacy_share_token_expiry",
            earlier: include_str!(
                "../src/blocks/files/migrations/history/003_legacy_share_token_expiry.c770241e.sqlite.sql"
            ),
        },
        Changed {
            block: "wafer-run/auth",
            file: "015_api_key_expiry_canonical",
            earlier: include_str!(
                "../src/blocks/auth/migrations/history/015_api_key_expiry_canonical.6573aecc.sqlite.sql"
            ),
        },
    ] {
        let db = unlimited();
        apply(&db, ADMIN_BLOCK_ID, migrations_of(ADMIN_BLOCK_ID).sqlite)
            .await
            .expect("admin's list");
        apply(&db, other.block, &other.list_before()[..=other.at()])
            .await
            .expect("the list up to the file");
        let recorded = ledger(&db, other.block).await;

        let error = apply(&db, other.block, other.migrations().sqlite)
            .await
            .expect_err("refused");
        assert_eq!(
            error.refusal(),
            Some(&Refusal::ContentChanged {
                file: other.file.to_string(),
                recorded: content_hash(other.earlier),
                shipped: content_hash(other.shipped()),
            }),
            "{error}"
        );
        assert_eq!(ledger(&db, other.block).await, recorded);
    }
}
