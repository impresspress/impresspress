//! The single-row record of the site that this workspace holds and where it
//! last went online from here (`impresspress__dev__project`).
//!
//! A site begins with the version that brought it: `started_at` is when that
//! was made, and each version made before it is of another site. So going back
//! to one of those begins anew, and what is known of one site is never taken
//! for the other's. Versions have to be made one after the other for that,
//! whatever a clock says (`super::generations::staged`).
//!
//! Workspace only (`block-dev`): a site that runs elsewhere has the migration
//! and never reads the row.

use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::{BatchWrite, BatchWriteResult},
};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::generations::{GenerationCause, GenerationRow};
use crate::{
    blocks::dev::contracts::{Project, Publication},
    util::{json_map, to_wire_filters, RecordExt},
};

pub const TABLE: &str = "impresspress__dev__project";

/// Primary-key value of the one row this table holds.
const SINGLETON_COLUMN: &str = "singleton_id";
const SINGLETON_ID: i64 = 1;

/// How often a write is tried that others were ahead of.
const TRIES: usize = 5;

/// The row, which the migration inserts.
pub async fn read(ctx: &dyn Context) -> Result<Project, WaferError> {
    let id = serde_json::json!(SINGLETON_ID);
    let record = db::get_by_field(ctx, TABLE, SINGLETON_COLUMN, id).await?;
    let online = match (
        record.opt_str_field("address"),
        record.opt_i64_field("version"),
        record.opt_str_field("published_at"),
    ) {
        (Some(address), Some(version), Some(published_at)) => Some(Publication {
            address,
            version,
            published_at,
        }),
        _ => None,
    };
    Ok(Project {
        started_at: record.str_field("started_at").to_string(),
        online,
    })
}

/// Record that the site that began at `started_at` went online as `now`, and
/// return the row as it is then. When the row is about another site it is
/// returned as it was.
///
/// What a site says can come late or twice. So for one address only a later
/// publication takes the place of the one that is there.
pub async fn went_online(
    ctx: &dyn Context,
    started_at: &str,
    now: Publication,
) -> Result<Project, WaferError> {
    for _ in 0..TRIES {
        let row = read(ctx).await?;
        let is_news = row.online.as_ref().is_none_or(|last| {
            last.address != now.address || moment(&last.published_at) < moment(&now.published_at)
        });
        if row.started_at != started_at || !is_news {
            return Ok(row);
        }
        // Another tab can have written since, or another site begun.
        let last = row.online.map(|last| last.published_at);
        let unchanged = [
            is(SINGLETON_COLUMN, serde_json::json!(SINGLETON_ID)),
            is("started_at", serde_json::json!(started_at)),
            is("published_at", serde_json::json!(last)),
        ];
        let write = BatchWrite::UpdateWhere {
            collection: TABLE.to_string(),
            filters: to_wire_filters(&unchanged),
            data: json_map(serde_json::json!({
                "address": now.address,
                "version": now.version,
                "published_at": now.published_at,
            })),
        };
        let done = db::batch(ctx, vec![write]).await?;
        if !matches!(
            done[..],
            [BatchWriteResult::UpdatedWhere { rows_affected: 0 }]
        ) {
            return Ok(Project {
                started_at: row.started_at,
                online: Some(now),
            });
        }
    }
    Err(WaferError::new(
        ErrorCode::Aborted,
        "the project is written by others all the time",
    ))
}

/// Another site is here, since the version made at `started_at`. It did not go
/// online from here yet. One write of the batch that makes that version live.
pub fn begin_op(started_at: &str) -> BatchWrite {
    BatchWrite::UpdateWhere {
        collection: TABLE.to_string(),
        filters: to_wire_filters(&[is(SINGLETON_COLUMN, serde_json::json!(SINGLETON_ID))]),
        data: json_map(serde_json::json!({
            "started_at": started_at,
            "address": null,
            "version": null,
            "published_at": null,
        })),
    }
}

/// Whether `version` is of the site that is here. One whose time cannot be read
/// is not, and neither is one that was to bring a whole site and never went
/// live: nothing says which site that was.
pub async fn has_version(ctx: &dyn Context, version: &GenerationRow) -> Result<bool, WaferError> {
    if version.cause == GenerationCause::Rollback && version.activated_at.is_none() {
        return Ok(false);
    }
    let began = moment(&read(ctx).await?.started_at);
    Ok(began.is_some() && moment(&version.created_at) >= began)
}

/// When `published_at` was; `None`, before every other, where that is no time.
pub fn moment(published_at: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(published_at).ok()
}

fn is(field: &str, value: serde_json::Value) -> Filter {
    Filter {
        field: field.to_string(),
        operator: if value.is_null() {
            FilterOp::IsNull
        } else {
            FilterOp::Equal
        },
        value,
    }
}
