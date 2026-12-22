//! The proof behind legalpages' `003_default_documents` and
//! `004_remove_placeholder_documents`, on both dialects.
//!
//! Driven by `tests/migration_legalpages_default_documents.rs` (SQLite) and
//! by `impresspress-native`'s `tests/postgres_migration_history.rs` (the
//! `postgres` lane), over databases the caller provides, empty. Every
//! database goes through the real runner (`apply_pending_via_service`, the
//! entry point the native server and the browser use pre-build), admin's
//! list first.
//!
//! - **a fresh install** holds no document: 004 deletes the two 003 seeds in
//!   the same run. Both are recorded `ran` with their content hashes.
//! - **003 alone**, which is a database of the release before 004, publishes
//!   the two default documents: version 1, by `system`, with
//!   `DocumentType::title()`; their three timestamps are one stamp in the
//!   executor's `+00:00` form, which sorts against the executor's own stamps
//!   as the instants do. The upgrade deletes them, keeps a draft an admin
//!   wrote beside them, and once 003 is recorded nothing seeds them again:
//!   not a re-run, and not a re-plan against the ledger after the block's
//!   `current_hash` is lost.
//! - **published placeholders** go whoever published them and whatever their
//!   id; every other row stays exactly as it was: a draft, an archived
//!   placeholder, and published text that differs from the placeholder by a
//!   single character, quotes it, or is the other type's.
//! - **a table holding any document**, in any status, is not seeded: only an
//!   archived version, only a draft, or only one type because an admin
//!   deleted the other. A guard on published rows alone would insert the
//!   defaults, and over an archived `terms` v1 fail on 002's unique version
//!   index.

use std::sync::Arc;

use serde_json::{json, Value};
use wafer_block::db::{ListOptions, SortField};
use wafer_core::interfaces::database::service::DatabaseService;
use wafer_sql_utils::Backend;

use super::migration_history::{self as history, NewDatabase};
use crate::{
    blocks::legalpages::migrations::{DEFAULT_DOCUMENTS, MIGRATIONS},
    migration_helper::{self, content_hash},
    platform_state::applied_migrations::Origin,
};

const TABLE: &str = "impresspress__legalpages__documents";

/// The rows 003 writes and 004 deletes, as `(id, doc_type, title, content)`;
/// every one is `published`, version 1, by `system`. The titles are
/// `DocumentType::title()`'s and the texts are the ones `Init` published.
const DEFAULTS: [(&str, &str, &str, &str); 2] = [
    (
        "seed-privacy",
        "privacy",
        "Privacy policy",
        "This is the default privacy policy. Please update it in the admin panel.\n",
    ),
    (
        "seed-terms",
        "terms",
        "Terms of service",
        "These are the default terms of service. Please update them in the admin panel.\n",
    ),
];

/// The columns a document row has, in the order rows are compared.
const COLUMNS: [&str; 10] = [
    "id",
    "doc_type",
    "title",
    "content",
    "status",
    "version",
    "created_by",
    "published_at",
    "created_at",
    "updated_at",
];

/// Every document row, ordered by id, each as its column values.
async fn rows(db: &Arc<dyn DatabaseService>) -> Result<Vec<Vec<Value>>, String> {
    let list = db
        .list(
            TABLE,
            &ListOptions {
                sort: vec![SortField {
                    field: "id".to_string(),
                    desc: false,
                }],
                ..Default::default()
            },
        )
        .await
        .map_err(|e| format!("list documents: {e}"))?;
    Ok(list
        .records
        .iter()
        .map(|record| {
            COLUMNS
                .iter()
                .map(|column| record.data.get(*column).cloned().unwrap_or(Value::Null))
                .collect()
        })
        .collect())
}

/// Admin's list, then legalpages' first files, through the real runner: up to
/// 003, which is applied too when `with_003`. Without it, the database a
/// release whose `Init` seeded the documents left; with it, the one of the
/// release before 004.
async fn earlier_release(
    db: &Arc<dyn DatabaseService>,
    backend: Backend,
    with_003: bool,
) -> Result<(), String> {
    history::fresh_admin(db, backend).await?;
    let (files, history_rows) = MIGRATIONS.for_backend(backend);
    let at = files
        .iter()
        .position(|(name, _)| *name == DEFAULT_DOCUMENTS)
        .ok_or_else(|| format!("legalpages does not ship {DEFAULT_DOCUMENTS}"))?;
    migration_helper::apply_pending_via_service(
        db,
        backend,
        MIGRATIONS.block,
        &files[..at + usize::from(with_003)],
        history_rows,
    )
    .await
    .map_err(|e| format!("legalpages of an earlier release: {e}"))
}

async fn upgrade(db: &Arc<dyn DatabaseService>, backend: Backend) -> Result<(), String> {
    history::upgrade(db, backend, &MIGRATIONS)
        .await
        .map_err(|e| format!("the upgrade failed: {e}"))
}

/// A document written through the executor, as the block writes one: the
/// executor mints the id and stamps `created_at` and `updated_at`.
async fn write_document(
    db: &Arc<dyn DatabaseService>,
    doc_type: &str,
    title: &str,
    content: &str,
    status: &str,
    version: i64,
) -> Result<Vec<Value>, String> {
    let mut data = crate::util::json_map(json!({
        "doc_type": doc_type,
        "title": title,
        "content": content,
        "status": status,
        "version": version,
        "created_by": "system",
    }));
    if status == "published" {
        data.insert(
            "published_at".to_string(),
            json!(crate::util::now_rfc3339()),
        );
    }
    let record = db
        .create(TABLE, data)
        .await
        .map_err(|e| format!("write a {status} {doc_type} document: {e}"))?;
    Ok(COLUMNS
        .iter()
        .map(|column| record.data.get(*column).cloned().unwrap_or(Value::Null))
        .collect())
}

/// What is wrong with the documents 003 wrote, if anything: exactly the two
/// defaults, each with one `+00:00` stamp in all three timestamp columns.
fn check_defaults(rows: &[Vec<Value>], what: &str, problems: &mut Vec<String>) {
    let expected: Vec<Vec<Value>> = DEFAULTS
        .iter()
        .map(|(id, doc_type, title, content)| {
            vec![
                json!(id),
                json!(doc_type),
                json!(title),
                json!(content),
                json!("published"),
                json!(1),
                json!("system"),
            ]
        })
        .collect();
    let written: Vec<Vec<Value>> = rows.iter().map(|row| row[..7].to_vec()).collect();
    if written != expected {
        problems.push(format!(
            "{what}: the documents are {written:?}, not the two defaults {expected:?}"
        ));
        return;
    }
    for row in rows {
        let stamps = &row[7..];
        let first = stamps[0].as_str().unwrap_or_default();
        if stamps.iter().any(|stamp| stamp.as_str() != Some(first)) {
            problems.push(format!(
                "{what}: {} has three different timestamps {stamps:?}",
                row[0]
            ));
        }
        if !is_whole_second_utc(first) {
            problems.push(format!(
                "{what}: {} is stamped {first:?}, not `YYYY-MM-DDTHH:MM:SS+00:00`",
                row[0]
            ));
        }
    }
}

/// `YYYY-MM-DDTHH:MM:SS+00:00`: the executor's offset, whole seconds.
fn is_whole_second_utc(stamp: &str) -> bool {
    let b = stamp.as_bytes();
    let digits = |range: std::ops::Range<usize>| range.into_iter().all(|i| b[i].is_ascii_digit());
    b.len() == 25
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && &stamp[19..] == "+00:00"
        && chrono::DateTime::parse_from_rfc3339(stamp).is_ok()
}

/// A document an admin or a release wrote before the upgrade.
struct Stored {
    doc_type: &'static str,
    content: String,
    status: &'static str,
    version: i64,
    /// Whether the upgrade leaves the row, exactly as it is.
    kept: bool,
}

fn stored(
    doc_type: &'static str,
    content: &str,
    status: &'static str,
    version: i64,
    kept: bool,
) -> Stored {
    Stored {
        doc_type,
        content: content.to_string(),
        status,
        version,
        kept,
    }
}

/// The databases the upgrade is proved on, by name.
fn existing_databases() -> Vec<(&'static str, Vec<Stored>)> {
    let [(.., privacy), (.., terms)] = DEFAULTS;
    let own = "Our own text.";
    vec![
        (
            "the placeholders the Init seed published",
            vec![
                stored("terms", terms, "published", 1, false),
                stored("privacy", privacy, "published", 1, false),
            ],
        ),
        (
            "a placeholder with an admin's draft beside it",
            vec![
                stored("terms", terms, "published", 1, false),
                stored("terms", own, "draft", 0, true),
            ],
        ),
        (
            "an admin's text live over an archived placeholder",
            vec![
                stored("terms", terms, "archived", 1, true),
                stored("terms", own, "published", 2, true),
            ],
        ),
        (
            // The editor's text field drops the seed's final newline.
            "a placeholder an admin published again",
            vec![
                stored("privacy", privacy, "archived", 1, true),
                stored("privacy", privacy.trim_end(), "published", 2, false),
            ],
        ),
        (
            "text one character away from the placeholder",
            vec![
                stored(
                    "terms",
                    &terms.replace("panel.", "panel!"),
                    "published",
                    1,
                    true,
                ),
                stored("privacy", &format!(" {privacy}"), "published", 1, true),
            ],
        ),
        (
            "text quoting the placeholder, and the other type's",
            vec![
                stored("terms", &format!("{terms}\n{own}"), "published", 1, true),
                stored("privacy", terms, "published", 1, true),
            ],
        ),
        (
            "only an archived version",
            vec![stored("terms", terms, "archived", 1, true)],
        ),
        (
            "only a draft",
            vec![stored("terms", terms, "draft", 0, true)],
        ),
        (
            "one type deleted",
            vec![stored("terms", own, "published", 1, true)],
        ),
    ]
}

/// The cases of the module docs, each on a database `new_db` hands back
/// empty: what is wrong, if anything.
pub async fn check(backend: Backend, new_db: NewDatabase<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    if let Err(e) = a_fresh_install_has_no_document(backend, new_db, &mut problems).await {
        problems.push(format!("fresh install: {e}"));
    }
    if let Err(e) = the_seeds_of_003_are_removed_once(backend, new_db, &mut problems).await {
        problems.push(format!("003 alone: {e}"));
    }
    for (name, documents) in existing_databases() {
        if let Err(e) =
            only_published_placeholders_go(backend, new_db, name, &documents, &mut problems).await
        {
            problems.push(format!("{name}: {e}"));
        }
    }
    problems
}

async fn a_fresh_install_has_no_document(
    backend: Backend,
    new_db: NewDatabase<'_>,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let db = new_db().await;
    history::fresh_install(&db, backend, &MIGRATIONS).await?;
    let held = rows(&db).await?;
    if !held.is_empty() {
        problems.push(format!("fresh install: it holds {held:?}"));
    }
    let ledger = history::ledger(&db, MIGRATIONS.block).await?;
    let (files, _) = MIGRATIONS.for_backend(backend);
    for (name, sql) in files
        .iter()
        .skip_while(|(name, _)| *name != DEFAULT_DOCUMENTS)
    {
        let want = content_hash(sql);
        if !ledger
            .iter()
            .any(|r| r.file_name == *name && r.origin == Origin::Ran && r.content_sha256 == want)
        {
            problems.push(format!(
                "fresh install: {name} is not recorded ran with {want}"
            ));
        }
    }
    Ok(())
}

async fn the_seeds_of_003_are_removed_once(
    backend: Backend,
    new_db: NewDatabase<'_>,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let db = new_db().await;
    earlier_release(&db, backend, true).await?;
    let seeded = rows(&db).await?;
    check_defaults(&seeded, "003 alone", problems);

    // The stamp sorts as text against the executor's stamps as the instants
    // do. Its own formatter, one millisecond either side of the seed …
    let stamp = seeded
        .first()
        .and_then(|row| row[9].as_str())
        .ok_or("003 seeded nothing")?;
    let instant = chrono::DateTime::parse_from_rfc3339(stamp)
        .map_err(|e| format!("parse {stamp:?}: {e}"))?
        .with_timezone(&chrono::Utc);
    let millisecond = chrono::Duration::milliseconds(1);
    let before = (instant - millisecond).to_rfc3339();
    let after = (instant + millisecond).to_rfc3339();
    if !(before.as_str() < stamp && stamp < after.as_str()) {
        problems.push(format!(
            "003 alone: {stamp:?} does not sort between the executor's {before:?} and {after:?}"
        ));
    }
    // … and a row the executor writes after the seed, most likely within the
    // same second, which is where a `…Z` stamp would sort after it.
    let draft = write_document(&db, "terms", "Next", "body", "draft", 0).await?;
    let written = draft[9].as_str().unwrap_or_default();
    if written <= stamp {
        problems.push(format!(
            "003 alone: a row the executor wrote after the seed, stamped {written:?}, sorts \
             before the seed's {stamp:?}"
        ));
    }

    upgrade(&db, backend).await?;
    let after_upgrade = rows(&db).await?;
    if after_upgrade != [draft.clone()] {
        problems.push(format!(
            "003 alone: the upgrade left {after_upgrade:?}, not the admin's draft {draft:?}"
        ));
    }

    // Every document deleted: nothing seeds them again.
    for row in &after_upgrade {
        let id = row[0].as_str().unwrap_or_default();
        db.delete(TABLE, id)
            .await
            .map_err(|e| format!("delete {id}: {e}"))?;
    }
    upgrade(&db, backend).await?;
    let after_rerun = rows(&db).await?;
    if !after_rerun.is_empty() {
        problems.push(format!(
            "empty table: re-running the upgrade seeded {after_rerun:?}"
        ));
    }
    // The block's record lost: the runner plans against the ledger, which
    // records every file, so nothing is pending and only the record is
    // restored.
    history::stamp(&db, MIGRATIONS.block, "").await?;
    upgrade(&db, backend).await?;
    let after_replan = rows(&db).await?;
    if !after_replan.is_empty() {
        problems.push(format!(
            "empty table: re-planning against the ledger seeded {after_replan:?}"
        ));
    }
    if history::current_hash(&db, MIGRATIONS.block).await?
        != history::todays_hash(&MIGRATIONS, backend)
    {
        problems.push("empty table: legalpages' record is not today's list".to_string());
    }
    Ok(())
}

/// `documents` written as the release before 003 stored them (executor ids
/// and stamps), then upgraded: the rows marked kept are all that is left, and
/// no column of theirs changed.
async fn only_published_placeholders_go(
    backend: Backend,
    new_db: NewDatabase<'_>,
    name: &str,
    documents: &[Stored],
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let db = new_db().await;
    earlier_release(&db, backend, false).await?;
    let mut gone = Vec::new();
    for d in documents {
        let row = write_document(&db, d.doc_type, "Title", &d.content, d.status, d.version).await?;
        if !d.kept {
            gone.push(row[0].clone());
        }
    }
    let mut expected = rows(&db).await?;
    expected.retain(|row| !gone.contains(&row[0]));

    upgrade(&db, backend).await?;

    let after = rows(&db).await?;
    if after != expected {
        problems.push(format!(
            "{name}: the upgrade left {after:?}, not {expected:?}"
        ));
    }
    if !history::ledger(&db, MIGRATIONS.block)
        .await?
        .iter()
        .any(|r| r.file_name == DEFAULT_DOCUMENTS && r.origin == Origin::Ran)
    {
        problems.push(format!("{name}: 003 is not recorded as ran"));
    }
    Ok(())
}
