//! Persistence for the dev sandbox control plane.
//!
//! One module per table; each owns its own `pub const TABLE` (the repo-wide
//! convention — see `auth/repo/users.rs`). Every query goes through the typed
//! `wafer_core::clients::database` client, so the schema stays swappable
//! between SQLite/D1 and Postgres.
//!
//! What is here rather than in one of them is what spans two: the beginning
//! and the end of an activation, which change the ledger and the journal
//! together ([`stage_activation`], [`commit_activation`],
//! [`abandon_activation`]).

use wafer_block::wire::database::{BatchWrite, BatchWriteResult};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, WaferError};

use self::{
    generations::{GenerationRow, GenerationStatus, NewGeneration},
    runtime_state::{ActivationPhase, RuntimeState},
};
use crate::config_generation;

pub mod builds;
pub mod generations;
#[cfg(feature = "block-dev")]
pub mod project;
pub mod runtime_state;
pub mod seed_info;

/// A fresh row id.
///
/// `new_v4` rather than `now_v7`: generation and build ids are quoted back to
/// the agent and embedded in export bundles, and a v7 id leaks the wall-clock
/// time of every workspace edit into those artifacts. Ordering comes from
/// `created_at`, which the rows carry explicitly.
///
/// Public because a generation's id is part of the manifest that is hashed
/// into `manifest_sha256` (design §11.3), so the caller has to hold it before
/// the row is written. One definition of "a row id" for the whole block.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The current time, RFC 3339, as every other block stamps it.
pub(crate) fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// [`now`], or the first moment after `earlier` where that is later.
fn now_after(earlier: Option<&str>) -> String {
    let now = chrono::Utc::now();
    let next = earlier
        .and_then(|earlier| chrono::DateTime::parse_from_rfc3339(earlier).ok())
        .and_then(|earlier| earlier.checked_add_signed(chrono::TimeDelta::microseconds(1)))
        .map_or(now, |next| now.max(next.to_utc()));
    next.to_rfc3339()
}

/// Stage a generation: append `new` to the ledger as `Staged`, name it in the
/// journal as the one being activated, and write `rows`, which belong to it.
/// Returns the generation's row as stored.
///
/// One batch, so no generation is in the ledger that the journal does not name,
/// which no start would finish, and none of `rows` is there without its
/// generation. A process that ends before this has written nothing of it; after
/// it, the next start finds all it needs to go on.
///
/// `state` is the journal as the activation found it, at rest, and `previous`
/// the row of the generation that is live. `rows` are what a seed brings with
/// its generation, and none for every other activation
/// (`super::activation::ActivationIntent`).
pub async fn stage_activation(
    ctx: &dyn Context,
    new: &NewGeneration,
    previous: Option<&GenerationRow>,
    state: &RuntimeState,
    rows: Vec<BatchWrite>,
) -> Result<GenerationRow, WaferError> {
    let row = generations::staged(new, previous);
    let mut writes = rows;
    writes.push(generations::insert_op(&row));
    writes.push(runtime_state::write_op(&RuntimeState {
        desired_generation_id: Some(row.id.clone()),
        activation_phase: ActivationPhase::Validating,
        ..state.clone()
    }));
    send(ctx, writes).await?;
    Ok(row)
}

/// Send `writes` as one batch, and say so when one of them is to a variable.
///
/// Whoever reads the variables keeps what it read until it is told that they
/// were written, and in the browser nobody but the writer says so
/// (`crate::config_generation`). It is said after an error as well: the batch
/// may be applied all the same ([`abandon_activation`]).
async fn send(
    ctx: &dyn Context,
    writes: Vec<BatchWrite>,
) -> Result<Vec<BatchWriteResult>, WaferError> {
    let configures = writes
        .iter()
        .any(|write| config_generation::writes_invalidate_config_snapshot(write.collection()));
    let sent = db::batch(ctx, writes).await;
    if configures {
        config_generation::note_config_write();
    }
    sent
}

/// Make generation `id` the live one: its row is `Active` as of `now`, the row
/// it replaces is `Superseded`, and the journal names it as active with
/// nothing in flight. `also` is what else changes when it goes live: for a
/// seed, what was recorded about it is deleted, and for one that brings another
/// site, the project begins anew.
///
/// One batch, so the ledger and the journal never disagree about what is
/// live: a reader, or the next start, finds all of it or none of it.
///
/// `state` is the journal as the activation found it. `superseded` is the
/// generation that was serving; naming `id` itself supersedes nothing. That is
/// boot finishing a generation the journal already calls active (a hand-edited
/// row, or a future writer), which would otherwise end with nothing live.
///
/// `Err` when the batch failed, and also when `id` has no row to make live. A
/// batch takes that for an update of nothing, so the rest of it is applied by
/// then; [`abandon_activation`] puts either right.
pub async fn commit_activation(
    ctx: &dyn Context,
    id: &str,
    superseded: Option<&str>,
    state: &RuntimeState,
    now: &str,
    also: Vec<BatchWrite>,
) -> Result<(), WaferError> {
    let mut writes = vec![generations::set_status_op(
        id,
        GenerationStatus::Active,
        None,
        Some(now),
    )];
    if let Some(replaced) = superseded.filter(|replaced| *replaced != id) {
        writes.push(generations::set_status_op(
            replaced,
            GenerationStatus::Superseded,
            None,
            None,
        ));
    }
    writes.push(runtime_state::write_op(&RuntimeState {
        active_generation_id: Some(id.to_string()),
        generation: state.generation.saturating_add(1),
        ..state.at_rest()
    }));
    writes.extend(also);
    match send(ctx, writes).await?.first() {
        Some(BatchWriteResult::Updated(Some(_))) => Ok(()),
        _ => Err(WaferError::new(
            ErrorCode::NotFound,
            format!("generation {id} is not in the ledger"),
        )),
    }
}

/// Record that generation `id` did not go live: its row is `Failed` with
/// `message`, and the generation that was serving is `Active`.
///
/// `owed` says whether something the activation changed is still to be put
/// back. If so the journal goes on naming `id`, in phase
/// [`ActivationPhase::Failed`]; if not, it is at rest. Why the generation
/// failed is on its row either way.
///
/// One batch, as [`commit_activation`] is: until all of it is written the
/// journal says what it said before, and the next activation or start settles
/// it.
///
/// The serving generation's row is written although nothing before the commit
/// changes it, because a commit can be applied and still answer with an error:
/// the case [`commit_activation`] names, and in the browser at boot, where each
/// write exports the database itself and one whose export failed is in memory
/// all the same.
pub async fn abandon_activation(
    ctx: &dyn Context,
    id: &str,
    message: &str,
    owed: bool,
    state: &RuntimeState,
) -> Result<(), WaferError> {
    let mut writes = vec![generations::set_status_op(
        id,
        GenerationStatus::Failed,
        Some(message),
        None,
    )];
    let serving = state.active_generation_id.as_deref();
    if let Some(serving) = serving.filter(|serving| *serving != id) {
        writes.push(generations::set_status_op(
            serving,
            GenerationStatus::Active,
            None,
            None,
        ));
    }
    let journal = if owed {
        RuntimeState {
            desired_generation_id: Some(id.to_string()),
            activation_phase: ActivationPhase::Failed,
            ..state.clone()
        }
    } else {
        state.at_rest()
    };
    writes.push(runtime_state::write_op(&journal));
    send(ctx, writes).await.map(drop)
}

/// A JSON-encoded `TEXT` column, returned as **canonical** JSON (sorted keys,
/// no whitespace) on every backend.
///
/// A column can arrive in two shapes, and both are flattened here; of the
/// two points below, the second is the one that matters:
///
/// * A column declared `TEXT` comes back as the literal string on every backend
///   (SQLite, Postgres, D1, the browser's sql.js). A column declared JSON — or
///   one an earlier build's lazy column-add created for an object/array value —
///   comes back already decoded. `RecordExt::str_field` collapses the decoded
///   case to `""`, which would silently lose a whole manifest, so both are
///   accepted.
/// * Re-encoding a decoded value yields canonical JSON, whereas the literal
///   string is whatever was stored. Left alone, the *same manifest* would read
///   back differently depending on how its column is declared — and since
///   `manifest_sha256` is a hash over the canonical manifest (design §11.3),
///   that difference would make hash verification depend on the schema.
///
/// So both arms are normalized to canonical JSON. A generation whose manifest
/// was written non-canonically therefore fails its own hash check regardless
/// of how its column is declared — which is the correct outcome, and a loud
/// one.
///
/// The normalization is [`super::generation::canonicalize`] — the *same*
/// function [`super::generation::canonical_text`] writes with, not a second
/// implementation that happens to agree. Re-encoding through `serde_json`
/// alone would agree only while `Map` is `BTreeMap`-backed, and
/// `serde_json/preserve_order` is a feature any dependency in the graph can
/// turn on for everyone: the writer is already defended against that, and the
/// reader has to be defended by the same code rather than by a test noticing.
///
/// Text that does not parse as JSON is returned unchanged; the caller that
/// asked for it is the one that knows whether that is a problem.
pub(crate) fn json_text(record: &wafer_core::clients::database::Record, key: &str) -> String {
    let canonical = |value: serde_json::Value| super::generation::canonicalize(value).to_string();
    match record.data.get(key) {
        // A `TEXT` column, on every backend: the literal column text.
        Some(serde_json::Value::String(text)) => {
            serde_json::from_str::<serde_json::Value>(text).map_or_else(|_| text.clone(), canonical)
        }
        // A column declared JSON (or created by an earlier build's lazy
        // column-add for an object/array value): already decoded.
        Some(value) => canonical(value.clone()),
        None => String::new(),
    }
}

/// Every spelling a closed status enum's derived JSON schema lists.
///
/// The schema is generated from the enum's own variants (serde's spelling,
/// one entry per variant), so it is a list of every status that nobody had to
/// remember to update. The `ALL` completeness tests compare the hand-written
/// `ALL` arrays against it: a variant added to the enum and left out of `ALL`
/// fails them.
#[cfg(test)]
pub(crate) fn schema_spellings<T: schemars::JsonSchema>() -> std::collections::BTreeSet<String> {
    fn collect(value: &serde_json::Value, into: &mut std::collections::BTreeSet<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    match (key.as_str(), value) {
                        ("enum", serde_json::Value::Array(items)) => into.extend(
                            items
                                .iter()
                                .filter_map(|item| item.as_str().map(str::to_string)),
                        ),
                        ("const", serde_json::Value::String(item)) => {
                            into.insert(item.clone());
                        }
                        _ => collect(value, into),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| collect(item, into)),
            _ => {}
        }
    }
    let schema = serde_json::to_value(schemars::schema_for!(T)).expect("a schema encodes");
    let mut spellings = std::collections::BTreeSet::new();
    collect(&schema, &mut spellings);
    spellings
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use wafer_core::clients::database::Record;

    use super::{generations::GenerationCause, *};
    use crate::{
        blocks::dev::{activation::ActivationError, seed, test_support::FakeControl},
        test_support::TestContext,
    };

    fn record(value: serde_json::Value) -> Record {
        let mut data = HashMap::new();
        data.insert("manifest".to_string(), value);
        Record {
            id: String::new(),
            data: data.into_iter().collect(),
        }
    }

    const CANONICAL: &str = r#"{"a":1,"b":[{"x":true,"y":null}]}"#;

    /// The two shapes of the same stored manifest must decode to the same
    /// bytes — otherwise a `manifest_sha256` check would depend on how the
    /// column is declared.
    #[test]
    fn both_column_shapes_yield_the_same_canonical_text() {
        // A `TEXT` column hands back the literal string...
        let literal = record(serde_json::json!(CANONICAL));
        // ...a column declared JSON hands back the decoded value.
        let decoded = record(serde_json::from_str::<serde_json::Value>(CANONICAL).expect("parse"));

        assert_eq!(json_text(&literal, "manifest"), CANONICAL);
        assert_eq!(json_text(&decoded, "manifest"), CANONICAL);
    }

    /// Non-canonical input is canonicalized rather than passed through, so
    /// the result does not depend on how the column is declared. This also pins
    /// that `serde_json` has no `preserve_order`: were it ever enabled by
    /// feature unification, object key order would survive and this fails.
    #[test]
    fn non_canonical_json_is_canonicalized_on_both_paths() {
        let messy = r#"{ "b": [ { "y": null, "x": true } ], "a": 1 }"#;
        let literal = record(serde_json::json!(messy));
        let decoded = record(serde_json::from_str::<serde_json::Value>(messy).expect("parse"));

        assert_eq!(json_text(&literal, "manifest"), CANONICAL);
        assert_eq!(json_text(&decoded, "manifest"), CANONICAL);
    }

    const NOW: &str = "2026-12-23T00:00:00+00:00";

    fn generation(id: &str) -> NewGeneration {
        NewGeneration {
            id: id.to_string(),
            parent_id: None,
            cause: GenerationCause::SiteWrite,
            site_manifest_json: r#"{"files":[]}"#.to_string(),
            block_manifest_json: "[]".to_string(),
            manifest_sha256: "aa".to_string(),
        }
    }

    fn build() -> builds::NewBuild {
        builds::NewBuild {
            block_name: "site/hello".to_string(),
            source_manifest_sha256: String::new(),
            artifact_sha256: "bb".to_string(),
            block_info_json: "{}".to_string(),
            diagnostics_json: "[]".to_string(),
            compiler_version: "seed-bundle".to_string(),
            artifact_bytes: 1,
        }
    }

    async fn insert(ctx: &TestContext, id: &str) {
        generations::insert(ctx, &generation(id))
            .await
            .expect("insert a generation");
    }

    async fn row(ctx: &TestContext, id: &str) -> GenerationRow {
        generations::get(ctx, id).await.expect("read a generation")
    }

    /// `serving` is live and `next` is being published: the ledger, and the
    /// journal as the activation of `next` found it, which is what both ends
    /// of an activation are given.
    async fn publishing(ctx: &TestContext) -> RuntimeState {
        insert(ctx, "serving").await;
        insert(ctx, "next").await;
        let found = RuntimeState {
            active_generation_id: None,
            desired_generation_id: None,
            activation_phase: ActivationPhase::Idle,
            generation: 0,
        };
        let since = "2026-12-22T00:00:00+00:00";
        commit_activation(ctx, "serving", None, &found, since, Vec::new())
            .await
            .expect("commit the serving generation");
        let found = runtime_state::read(ctx).await.expect("read the journal");
        runtime_state::write(
            ctx,
            &RuntimeState {
                desired_generation_id: Some("next".to_string()),
                activation_phase: ActivationPhase::Publishing,
                ..found.clone()
            },
        )
        .await
        .expect("journal the publish");
        found
    }

    /// The generation, the journal that names it and the rows that came with
    /// it, in one batch. What the journal says of the generation that is
    /// serving stays, and so does what a reader of the variables keeps: none
    /// was written.
    #[tokio::test]
    async fn staging_is_one_write() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        insert(&ctx, "serving").await;
        let at_rest = RuntimeState::default();
        commit_activation(&ctx, "serving", None, &at_rest, NOW, Vec::new())
            .await
            .expect("commit the serving generation");
        let found = runtime_state::read(&ctx).await.expect("read the journal");
        let (ctx, log) = ctx.record_writes();
        let noted = config_generation::writes_noted_on_this_thread();

        let staged = stage_activation(
            &ctx,
            &generation("next"),
            None,
            &found,
            vec![builds::insert_valid_op(&build())],
        )
        .await
        .expect("stage");

        assert_eq!(log.lock().expect("write log").batch_ops, [3]);
        assert_eq!(config_generation::writes_noted_on_this_thread(), noted);
        assert_eq!(staged.status, GenerationStatus::Staged);
        assert_eq!(row(&ctx, "next").await, staged);
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            RuntimeState {
                desired_generation_id: Some("next".to_string()),
                activation_phase: ActivationPhase::Validating,
                ..found
            }
        );
        let stored = builds::list_recent(&ctx, 5).await.expect("read the builds");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].status, builds::BuildStatus::Valid);
    }

    /// A row the database refuses takes the generation with it.
    #[tokio::test]
    async fn a_refused_row_stages_nothing() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = runtime_state::read(&ctx).await.expect("read the journal");
        let twice = builds::insert_valid_op(&build());

        stage_activation(
            &ctx,
            &generation("next"),
            None,
            &found,
            vec![twice.clone(), twice],
        )
        .await
        .expect_err("one id cannot be there twice");

        assert!(generations::list_recent(&ctx, 1)
            .await
            .expect("read the ledger")
            .is_empty());
        assert!(builds::list_recent(&ctx, 1)
            .await
            .expect("read the builds")
            .is_empty());
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            found
        );
    }

    /// The new row, the one it replaces and the journal change in one batch.
    #[tokio::test]
    async fn a_commit_is_one_write() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;
        let (ctx, log) = ctx.record_writes();

        commit_activation(&ctx, "next", Some("serving"), &found, NOW, Vec::new())
            .await
            .expect("commit");

        assert_eq!(log.lock().expect("write log").batch_ops, [3]);
        let next = row(&ctx, "next").await;
        assert_eq!(next.status, GenerationStatus::Active);
        assert_eq!(next.activated_at.as_deref(), Some(NOW));
        assert_eq!(
            row(&ctx, "serving").await.status,
            GenerationStatus::Superseded
        );
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            RuntimeState {
                active_generation_id: Some("next".to_string()),
                desired_generation_id: None,
                activation_phase: ActivationPhase::Idle,
                generation: found.generation + 1,
            }
        );
    }

    /// What else changes when it goes live is in that batch too, and whoever
    /// keeps the variables is told when one of them was written.
    #[tokio::test]
    async fn a_commit_takes_what_ends_with_it_into_its_write() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;
        let reason = ActivationError::Runtime("the block does not start".to_string());
        seed::record_not_started(&ctx, &reason).await;
        assert!(seed::last_failure(&ctx).await.expect("read").is_some());
        let (ctx, log) = ctx.record_writes();
        let noted = config_generation::writes_noted_on_this_thread();

        let over = vec![seed::clear_failure_op()];
        commit_activation(&ctx, "next", Some("serving"), &found, NOW, over)
            .await
            .expect("commit");

        assert_eq!(log.lock().expect("write log").batch_ops, [4]);
        assert_eq!(config_generation::writes_noted_on_this_thread(), noted + 1);
        assert_eq!(row(&ctx, "next").await.status, GenerationStatus::Active);
        assert_eq!(seed::last_failure(&ctx).await.expect("read"), None);
    }

    /// A generation does not replace itself.
    #[tokio::test]
    async fn committing_the_serving_generation_again_leaves_it_active() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;
        commit_activation(&ctx, "serving", Some("serving"), &found, NOW, Vec::new())
            .await
            .expect("commit");
        assert_eq!(row(&ctx, "serving").await.status, GenerationStatus::Active);
    }

    /// A generation that has left the ledger cannot go live, and the caller
    /// is told; abandoning it then leaves the serving one as it was.
    #[tokio::test]
    async fn a_generation_without_a_row_does_not_go_live() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;
        generations::delete_many(&ctx, &["next".to_string()])
            .await
            .expect("delete the row");

        let refused = commit_activation(&ctx, "next", Some("serving"), &found, NOW, Vec::new())
            .await
            .expect_err("there is no row to make live");
        assert!(refused.message.contains("next"), "{}", refused.message);

        abandon_activation(&ctx, "next", "it is gone", false, &found)
            .await
            .expect("abandon");
        assert_eq!(row(&ctx, "serving").await.status, GenerationStatus::Active);
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            found
        );
    }

    /// The same three rows, in one batch, for an activation that did not
    /// happen.
    #[tokio::test]
    async fn abandoning_an_activation_is_one_write() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;
        let (ctx, log) = ctx.record_writes();

        abandon_activation(&ctx, "next", "disk is full", false, &found)
            .await
            .expect("abandon");

        assert_eq!(log.lock().expect("write log").batch_ops, [3]);
        let next = row(&ctx, "next").await;
        assert_eq!(next.status, GenerationStatus::Failed);
        assert_eq!(next.failure_message.as_deref(), Some("disk is full"));
        assert_eq!(next.activated_at, None);
        assert_eq!(row(&ctx, "serving").await.status, GenerationStatus::Active);
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            found
        );
    }

    /// While something is still to be put back, the journal goes on naming
    /// the generation. The row says what the caller has to say each time.
    #[tokio::test]
    async fn the_journal_names_a_failed_generation_until_nothing_is_owed() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let found = publishing(&ctx).await;

        abandon_activation(&ctx, "next", "disk is full", true, &found)
            .await
            .expect("abandon");
        let owed = runtime_state::read(&ctx).await.expect("read the journal");
        assert_eq!(
            owed,
            RuntimeState {
                desired_generation_id: Some("next".to_string()),
                activation_phase: ActivationPhase::Failed,
                ..found.clone()
            }
        );

        abandon_activation(&ctx, "next", "disk is full; undone", false, &owed)
            .await
            .expect("settle");
        assert_eq!(
            runtime_state::read(&ctx).await.expect("read the journal"),
            found
        );
        let next = row(&ctx, "next").await;
        assert_eq!(next.status, GenerationStatus::Failed);
        assert_eq!(
            next.failure_message.as_deref(),
            Some("disk is full; undone")
        );
        assert_eq!(row(&ctx, "serving").await.status, GenerationStatus::Active);
    }

    #[test]
    fn unparseable_text_and_absent_columns_degrade_predictably() {
        assert_eq!(
            json_text(&record(serde_json::json!("not json at all")), "manifest"),
            "not json at all",
        );
        assert_eq!(json_text(&record(serde_json::json!("x")), "missing"), "");
    }
}
