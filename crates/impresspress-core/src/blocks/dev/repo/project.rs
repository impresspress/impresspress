//! The single-row record of the site that this workspace holds and where it
//! last went online from here (`impresspress__dev__project`).
//!
//! `started_at` is when the version was made that the site came with, and it
//! begins anew whenever the version that goes live is of another site than the
//! one before it (`super::generations::GenerationRow::brought_by`), or nothing
//! can be read of that one. So what is known of one site is never taken for the
//! other's.
//!
//! Workspace only (`block-dev`): a site that runs elsewhere has the migration
//! and never reads the row.

use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::{BatchWrite, BatchWriteResult},
};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::generations::GenerationRow;
use crate::{
    blocks::dev::{
        blobs,
        contracts::{Project, Publication, WentOnline},
    },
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

/// Record where the site of this workspace went online, and return the row as it
/// is then. When the row is about another site, or `now` is no news, it is
/// returned as it was.
pub async fn went_online(ctx: &dyn Context, now: &WentOnline) -> Result<Project, WaferError> {
    for _ in 0..TRIES {
        let row = read(ctx).await?;
        if row.started_at != now.started_at || !is_news(now, row.online.as_ref()) {
            return Ok(row);
        }
        // Another tab can have written since, or another site begun.
        let last = row.online.map(|last| last.published_at);
        let unchanged = [
            is(SINGLETON_COLUMN, serde_json::json!(SINGLETON_ID)),
            is("started_at", serde_json::json!(row.started_at)),
            is("published_at", serde_json::json!(last)),
        ];
        let write = BatchWrite::UpdateWhere {
            collection: TABLE.to_string(),
            filters: to_wire_filters(&unchanged),
            data: json_map(serde_json::json!({
                "address": now.online.address,
                "version": now.online.version,
                "published_at": now.online.published_at,
                "site_sha256": now.site_sha256,
            })),
        };
        let done = db::batch(ctx, vec![write]).await?;
        if !matches!(
            done[..],
            [BatchWriteResult::UpdatedWhere { rows_affected: 0 }]
        ) {
            return Ok(Project {
                started_at: row.started_at,
                online: Some(now.online.clone()),
            });
        }
    }
    Err(WaferError::new(
        ErrorCode::Aborted,
        "the project is written by others all the time",
    ))
}

/// The fingerprint of the site that was online last ([`WentOnline::site_sha256`]),
/// and `None` while nothing of this one was.
pub async fn online_sha256(ctx: &dyn Context) -> Result<Option<String>, WaferError> {
    let id = serde_json::json!(SINGLETON_ID);
    let record = db::get_by_field(ctx, TABLE, SINGLETON_COLUMN, id).await?;
    Ok(record.opt_str_field("site_sha256"))
}

/// The fingerprint of a site: its paths and contents, and not when or how it
/// came here. `manifest` is the canonical text of it, as a version keeps it.
pub fn fingerprint(manifest: &str) -> String {
    blobs::sha256_hex(manifest.as_bytes())
}

/// Another site is here, which `first` brought. It is online as `from`, or
/// did not go online from here yet. One write of the batch that makes that
/// version live.
pub fn begin_op(first: &GenerationRow, from: Option<&Publication>) -> BatchWrite {
    BatchWrite::UpdateWhere {
        collection: TABLE.to_string(),
        filters: to_wire_filters(&[is(SINGLETON_COLUMN, serde_json::json!(SINGLETON_ID))]),
        data: json_map(serde_json::json!({
            "started_at": first.created_at,
            "address": from.map(|it| &it.address),
            "version": from.map(|it| it.version),
            "published_at": from.map(|it| &it.published_at),
            "site_sha256": from.map(|_| fingerprint(&first.site_manifest_json)),
        })),
    }
}

/// Whether `now` takes the place of `last`. What a site says can come late or twice.
fn is_news(now: &WentOnline, last: Option<&Publication>) -> bool {
    let Some(last) = last else { return true };
    if last.address != now.online.address {
        // Two sites count and tell the time each for itself. So pages that were
        // handed over before the last publication do not follow it.
        return now.after.as_ref() == Some(last);
    }
    // The clock of a site can have been ahead once. One that was put back from a
    // copy counts again from a lower number.
    now.online.version > last.version
        || moment(&now.online.published_at) > moment(&last.published_at)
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value};
    use wafer_run::{BlockInfo, InputStream, Message, OutputStream};

    use super::*;
    use crate::{
        blocks::dev::{test_support::FakeControl, Offer},
        test_support::TestContext,
    };

    /// A context on which another tab writes `row` right before the first write,
    /// and after what was read for that.
    #[derive(Clone)]
    struct Meanwhile {
        inner: TestContext,
        row: Arc<Mutex<Option<Value>>>,
    }

    #[async_trait::async_trait]
    impl Context for Meanwhile {
        fn check_resource_access(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> Result<(), WaferError> {
            self.inner
                .check_resource_access(resource, resource_type, access)
        }

        fn resource_access_admitted(
            &self,
            resource: &str,
            resource_type: wafer_run::ResourceType,
            access: wafer_block::ResourceAccess,
        ) -> bool {
            self.inner
                .resource_access_admitted(resource, resource_type, access)
        }

        async fn call_block(&self, name: &str, msg: Message, input: InputStream) -> OutputStream {
            if name == "wafer-run/database" && msg.action() == "database.batch" {
                let row = self.row.lock().expect("not poisoned").take();
                if let Some(row) = row {
                    let write = BatchWrite::UpdateWhere {
                        collection: TABLE.to_string(),
                        filters: to_wire_filters(&[is(SINGLETON_COLUMN, json!(SINGLETON_ID))]),
                        data: json_map(row),
                    };
                    db::batch(&self.inner, vec![write]).await.expect("written");
                }
            }
            self.inner.call_block(name, msg, input).await
        }

        fn is_cancelled(&self) -> bool {
            self.inner.is_cancelled()
        }

        fn registered_blocks(&self) -> &[Arc<BlockInfo>] {
            self.inner.registered_blocks()
        }

        fn config_get(&self, key: &str) -> Option<&str> {
            self.inner.config_get(key)
        }

        fn clone_arc(&self) -> Arc<dyn Context> {
            Arc::new(self.clone())
        }
    }

    #[tokio::test]
    async fn what_another_tab_writes_meanwhile_stays() {
        let bakery = |version, published_at: &str| Publication {
            address: "https://bakery.example".to_string(),
            version,
            published_at: published_at.to_string(),
        };
        let latest = bakery(2, "2026-12-29T10:00:00Z");
        for (row, expected) in [
            (json!({"started_at": "2027-01-01T00:00:00Z"}), None),
            (json!(latest), Some(latest.clone())),
        ] {
            let inner = TestContext::with_admin()
                .await
                .with_dev_added_offering(FakeControl::new(), Offer::Pages)
                .await;
            let now = WentOnline {
                started_at: read(&inner).await.expect("a row").started_at,
                online: bakery(1, "2026-12-28T10:00:00Z"),
                after: None,
                site_sha256: String::new(),
            };
            let ctx = Meanwhile {
                inner: inner.clone(),
                row: Arc::new(Mutex::new(Some(row.clone()))),
            };
            let said = went_online(&ctx, &now).await.expect("an answer");
            assert!(ctx.row.lock().expect("not poisoned").is_none(), "{row}");
            assert_eq!(said.online, expected, "{row}");
            assert_eq!(read(&inner).await.expect("a row").online, expected, "{row}");
        }
    }
}
