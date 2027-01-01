//! The single-row activation journal (`impresspress__dev__runtime_state`).
//!
//! Written at the start of every phase of an activation, and with the
//! generation's own row at its end ([`super::commit_activation`],
//! [`super::abandon_activation`]), so a service worker that dies mid-swap can
//! converge on restart: a non-empty `desired_generation_id` is a recovery
//! journal, not a leftover. It is empty only when nothing is owed: the last
//! activation went live, or everything it changed is put back.
//!
//! The same row says when a start first looked for a seed
//! ([`first_seed_check`]). That is not part of the journal: no activation
//! reads or writes it.

use std::collections::HashMap;

use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::BatchWrite,
};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, WaferError};

use crate::util::RecordExt;

pub const TABLE: &str = "impresspress__dev__runtime_state";

/// Primary-key value of the one row this table holds. The column is
/// `singleton_id` (not `id`), so reads and writes go through the
/// field-scoped client helpers rather than `db::get`/`db::update`.
const SINGLETON_COLUMN: &str = "singleton_id";
const SINGLETON_ID: i64 = 1;

/// The column [`first_seed_check`] reads and [`mark_first_seed_check`] writes.
const FIRST_SEED_CHECK_COLUMN: &str = "first_seed_check_at";

/// Where an activation has got to.
///
/// `Active` appears only in progress lists — once the swap is journalled the
/// activation is over and the row rests at `Idle`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ActivationPhase {
    /// Nothing in flight.
    Idle,
    /// Hashes, manifests and guests are being checked.
    Validating,
    /// A candidate runtime is being constructed from the block set.
    BuildingRuntime,
    /// The site files are being written into `wafer-run/web/site`.
    Publishing,
    /// The generation is live.
    Active,
    /// The activation failed, and what it changed is not all put back yet:
    /// the next publish or start tries again. The previous generation is
    /// still the active one.
    Failed,
}

impl ActivationPhase {
    /// Canonical string form (matches the serde representation and the
    /// column's `CHECK` constraint).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Validating => "validating",
            Self::BuildingRuntime => "building_runtime",
            Self::Publishing => "publishing",
            Self::Active => "active",
            Self::Failed => "failed",
        }
    }

    /// Inverse of [`Self::as_str`]; `None` for an unrecognized value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "idle" => Some(Self::Idle),
            "validating" => Some(Self::Validating),
            "building_runtime" => Some(Self::BuildingRuntime),
            "publishing" => Some(Self::Publishing),
            "active" => Some(Self::Active),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The journal's decoded contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeState {
    /// The generation currently serving, or `None` on a fresh instance.
    pub active_generation_id: Option<String>,
    /// The generation an in-flight (or interrupted) activation is converging
    /// on, or, in phase `Failed`, the one still to be undone. Non-empty on
    /// startup means recovery is owed.
    pub desired_generation_id: Option<String>,
    /// Where that activation had got to.
    pub activation_phase: ActivationPhase,
    /// Monotonic counter, incremented once per completed activation.
    pub generation: u64,
}

impl RuntimeState {
    /// This journal with nothing in flight and nothing owed.
    pub fn at_rest(&self) -> Self {
        Self {
            desired_generation_id: None,
            activation_phase: ActivationPhase::Idle,
            ..self.clone()
        }
    }

    /// Whether a generation went live here at any time, also where the one
    /// that is live cannot be read any more.
    #[cfg(feature = "block-dev")]
    pub fn was_ever_live(&self) -> bool {
        self.generation > 0
    }
}

impl Default for RuntimeState {
    /// The state the migration seeds: nothing active, nothing desired, idle.
    fn default() -> Self {
        Self {
            active_generation_id: None,
            desired_generation_id: None,
            activation_phase: ActivationPhase::Idle,
            generation: 0,
        }
    }
}

/// Read the journal.
///
/// An unrecognized `activation_phase` is an error, never silently `Idle`: a
/// phase this build cannot name means the row was written by a different
/// version, and converging on it blind is how a half-swapped runtime becomes
/// permanent.
pub async fn read(ctx: &dyn Context) -> Result<RuntimeState, WaferError> {
    decode(
        &db::get_by_field(
            ctx,
            TABLE,
            SINGLETON_COLUMN,
            serde_json::json!(SINGLETON_ID),
        )
        .await?,
    )
}

/// Decode the journal row.
///
/// Split out of [`read`] so the unknown-phase arm is reachable from a test:
/// the column carries a `CHECK` constraint listing exactly the six phases, so
/// a row holding anything else cannot be written through this schema at all —
/// the arm exists for a row written by a *different build* of the block, which
/// only a synthesized `Record` can stand in for.
fn decode(record: &db::Record) -> Result<RuntimeState, WaferError> {
    let phase_text = record.str_field("activation_phase");
    let activation_phase = ActivationPhase::parse(phase_text).ok_or_else(|| {
        WaferError::new(
            ErrorCode::Internal,
            format!("{TABLE}: unknown activation_phase `{phase_text}`"),
        )
    })?;

    Ok(RuntimeState {
        active_generation_id: record.opt_str_field("active_generation_id"),
        desired_generation_id: record.opt_str_field("desired_generation_id"),
        activation_phase,
        generation: record.u64_field("generation"),
    })
}

/// Overwrite the journal with `state`, stamping `updated_at`.
pub async fn write(ctx: &dyn Context, state: &RuntimeState) -> Result<(), WaferError> {
    db::update_by_filters(ctx, TABLE, vec![the_row()], columns(state)).await
}

/// [`write`] as one write of a batch, for the two moments the journal changes
/// together with the generation it names (`super::commit_activation`,
/// `super::abandon_activation`).
pub fn write_op(state: &RuntimeState) -> BatchWrite {
    BatchWrite::UpdateWhere {
        collection: TABLE.to_string(),
        filters: crate::util::to_wire_filters(&[the_row()]),
        data: columns(state),
    }
}

/// When a start of this instance first looked for a seed to import
/// (`super::super::seed::on_boot`), in the format of an account's
/// `created_at`. `None` before the first start that has looked, which is also
/// what an instance older than the column answers.
pub async fn first_seed_check(ctx: &dyn Context) -> Result<Option<String>, WaferError> {
    let record = db::get_by_field(
        ctx,
        TABLE,
        SINGLETON_COLUMN,
        serde_json::json!(SINGLETON_ID),
    )
    .await?;
    Ok(record.opt_str_field(FIRST_SEED_CHECK_COLUMN))
}

/// Record `now` as that moment, unless one is recorded: it is the *first*
/// look, and a later start does not move it.
///
/// Asked for first, and not left to the filter alone, because in the browser
/// every write exports the whole database, one that changes no row included.
pub async fn mark_first_seed_check(ctx: &dyn Context, now: &str) -> Result<(), WaferError> {
    if first_seed_check(ctx).await?.is_some() {
        return Ok(());
    }
    let not_marked = Filter {
        field: FIRST_SEED_CHECK_COLUMN.to_string(),
        operator: FilterOp::IsNull,
        value: serde_json::Value::Null,
    };
    let mut data = HashMap::new();
    data.insert(FIRST_SEED_CHECK_COLUMN.to_string(), serde_json::json!(now));
    db::update_by_filters(ctx, TABLE, vec![the_row(), not_marked], data).await
}

/// The filter that addresses the one row (see [`SINGLETON_COLUMN`]).
fn the_row() -> Filter {
    Filter {
        field: SINGLETON_COLUMN.to_string(),
        operator: FilterOp::Equal,
        value: serde_json::json!(SINGLETON_ID),
    }
}

/// The journal's columns as `state` has them: every column but the key and
/// [`FIRST_SEED_CHECK_COLUMN`], which so keeps its value.
fn columns(state: &RuntimeState) -> HashMap<String, serde_json::Value> {
    crate::util::json_map(serde_json::json!({
        "active_generation_id": state.active_generation_id,
        "desired_generation_id": state.desired_generation_id,
        "activation_phase": state.activation_phase.as_str(),
        "generation": state.generation,
        "updated_at": super::now(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blocks::dev::test_support::FakeControl, test_support::TestContext};

    fn record(phase: &str) -> db::Record {
        let mut data = HashMap::new();
        data.insert("singleton_id".to_string(), serde_json::json!(1));
        data.insert("active_generation_id".to_string(), serde_json::Value::Null);
        data.insert("desired_generation_id".to_string(), serde_json::Value::Null);
        data.insert("activation_phase".to_string(), serde_json::json!(phase));
        data.insert("generation".to_string(), serde_json::json!(0));
        db::Record {
            id: String::new(),
            data: data.into_iter().collect(),
        }
    }

    #[tokio::test]
    async fn migration_seeds_the_journal_at_rest() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        assert_eq!(read(&ctx).await.expect("read"), RuntimeState::default());
    }

    #[tokio::test]
    async fn write_then_read_round_trips_every_field() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        let state = RuntimeState {
            active_generation_id: Some("gen-active".to_string()),
            desired_generation_id: Some("gen-desired".to_string()),
            activation_phase: ActivationPhase::BuildingRuntime,
            generation: 42,
        };
        write(&ctx, &state).await.expect("write");
        assert_eq!(read(&ctx).await.expect("read"), state);
    }

    /// Clearing the journal must actually null the columns, not leave the
    /// previous ids behind — a stale `desired_generation_id` reads as a
    /// recovery owed on the next boot (design §7.3).
    #[tokio::test]
    async fn write_clears_the_ids_it_is_given_as_none() {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        write(
            &ctx,
            &RuntimeState {
                active_generation_id: Some("gen-1".to_string()),
                desired_generation_id: Some("gen-2".to_string()),
                activation_phase: ActivationPhase::Publishing,
                generation: 1,
            },
        )
        .await
        .expect("write");

        let cleared = RuntimeState {
            active_generation_id: Some("gen-2".to_string()),
            desired_generation_id: None,
            activation_phase: ActivationPhase::Idle,
            generation: 2,
        };
        write(&ctx, &cleared).await.expect("write");
        assert_eq!(read(&ctx).await.expect("read"), cleared);
    }

    /// The first look is recorded once, and the journal's own writes, alone
    /// and in a batch, leave it as it is.
    #[tokio::test]
    async fn the_first_seed_check_is_marked_once_and_survives_the_journal() {
        const FIRST: &str = "2026-01-01T00:00:00Z";
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        assert_eq!(first_seed_check(&ctx).await.expect("read"), None);

        mark_first_seed_check(&ctx, FIRST).await.expect("mark");
        mark_first_seed_check(&ctx, "2026-01-02T00:00:00Z")
            .await
            .expect("mark again");
        assert_eq!(
            first_seed_check(&ctx).await.expect("read").as_deref(),
            Some(FIRST)
        );
        assert_eq!(
            read(&ctx).await.expect("read"),
            RuntimeState::default(),
            "the mark is not part of the journal"
        );

        let state = RuntimeState {
            desired_generation_id: Some("gen-1".to_string()),
            activation_phase: ActivationPhase::Validating,
            ..RuntimeState::default()
        };
        write(&ctx, &state).await.expect("write");
        db::batch(&ctx, vec![write_op(&state.at_rest())])
            .await
            .expect("write in a batch");
        assert_eq!(
            first_seed_check(&ctx).await.expect("read").as_deref(),
            Some(FIRST)
        );
    }

    #[test]
    fn decode_accepts_every_phase_the_column_allows() {
        for phase in [
            ActivationPhase::Idle,
            ActivationPhase::Validating,
            ActivationPhase::BuildingRuntime,
            ActivationPhase::Publishing,
            ActivationPhase::Active,
            ActivationPhase::Failed,
        ] {
            let state = decode(&record(phase.as_str())).expect("decode");
            assert_eq!(state.activation_phase, phase);
        }
    }

    /// A phase this build cannot name is an error, never silently `Idle`:
    /// converging on a half-swapped runtime is how it becomes permanent.
    #[test]
    fn decode_refuses_an_unknown_phase_rather_than_defaulting() {
        let err = decode(&record("teleporting")).expect_err("unknown phase must fail");
        assert_eq!(err.code, ErrorCode::Internal);
        assert!(
            err.message.contains("teleporting"),
            "the message must name the value it could not read: {}",
            err.message,
        );
    }
}
