//! Row-level access over `wafer_run__auth__rate_limits`.
//!
//! Fixed-window counters keyed by user/IP, written on `wasm32` (Cloudflare and
//! the browser) only — the native `UserRateLimiter` keeps its counters in an
//! in-memory `Mutex<HashMap>` and never touches the database.
//!
//! The request limiter in `blocks/rate_limit.rs` is the one caller: it counts
//! with [`windowed_increment`], and has old counters removed with
//! [`clean_up_if_due`]. Both take `now`, in seconds since 1970, from it.
use std::time::Duration;

use serde_json::json;
use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::OnConflict,
};
use wafer_core::clients::database::{self as db, Record};
use wafer_run::{context::Context, WaferError};

use super::internal_error;
use crate::{blocks::errors::db_failed, util::sha256_hex};

pub const TABLE: &str = "wafer_run__auth__rate_limits";

/// How long a counter is kept after its window began, and so the longest a
/// window can be. A key can hold a visitor's address, so that is no longer than
/// it is needed: the longest window we declare is an hour.
const KEPT: Duration = Duration::from_secs(86_400);

/// How often old counters are removed.
pub const CLEAN_UP_EVERY: Duration = Duration::from_secs(3_600);

/// The counter of the clean-ups themselves. The limiter's keys are all
/// `{identity}:{category}`, so none is spelled like this one.
const CLEAN_UP_KEY: &str = "clean-up";

/// A counter as one count left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counter {
    /// The requests counted in this window, the last one included.
    pub count: i64,
    /// The first second after this window, never more than a window from now.
    pub window_ends: i64,
}

impl Counter {
    /// The counter in `row`, whose window is `window_secs` long. The error
    /// names what is missing and nothing the row holds: its key can hold a
    /// visitor's address.
    fn of(row: Option<&Record>, now: i64, window_secs: i64) -> Result<Self, WaferError> {
        let missing = |what| {
            internal_error(format!(
                "rate_limits windowed upsert answered without {what}"
            ))
        };
        let row = row.ok_or_else(|| missing("a row"))?;
        let number = |field: &str| row.data.get(field).and_then(serde_json::Value::as_i64);
        let count = number("count").ok_or_else(|| missing("`count`"))?;
        let window_start = number("window_start").ok_or_else(|| missing("`window_start`"))?;
        Ok(Self {
            count,
            // A machine whose clock is ahead may have begun it.
            window_ends: window_start.min(now) + window_secs,
        })
    }
}

/// Count a request on `key` in the window that is open at `now`, or in a new
/// one, and return the counter as this call left it. A window is `window` long,
/// at most [`KEPT`].
///
/// One statement, so one D1 round trip: an atomic `INSERT … ON CONFLICT DO
/// UPDATE … RETURNING *` (the server renders the dialect-portable `CASE WHEN`
/// from `OnConflict::WindowedCounter`) that answers the row as it left it. The
/// count is the one this call's own statement produced, so concurrent calls on
/// one key each see a different value.
///
/// The statement always inserts or updates, so its row carries a count of at
/// least one. A failure, or an answer without that row, surfaces as `Err`,
/// and the caller decides whether to fail open.
pub async fn windowed_increment(
    ctx: &dyn Context,
    key: &str,
    now: i64,
    window: Duration,
) -> Result<Counter, WaferError> {
    let window_secs = window.min(KEPT).as_secs() as i64;
    // Taken for a new counter only: on conflict the row keeps the id it has.
    let id = sha256_hex(format!("rl:{key}:{now}").as_bytes());
    let row = db::upsert_returning(
        ctx,
        TABLE,
        vec![
            ("id".to_string(), json!(id)),
            ("key".to_string(), json!(key)),
        ],
        vec!["key".to_string()],
        OnConflict::WindowedCounter {
            count_field: "count".to_string(),
            window_field: "window_start".to_string(),
            now,
            // The earliest start of a window that is still open.
            window_cutoff: now - window_secs + 1,
            created_fields: vec!["created_at".to_string()],
            updated_fields: vec!["updated_at".to_string()],
        },
    )
    .await
    .map_err(|e| db_failed("rate_limits windowed upsert", e))?;

    Counter::of(row.as_ref(), now, window_secs)
}

/// Remove the counters whose window began more than [`KEPT`] before `now`.
/// Returns how many went, or `None` when it was not due: the first caller in
/// each [`CLEAN_UP_EVERY`] removes them, whichever block or isolate it is.
///
/// A counter of its own says who was first, so a block that can count needs no
/// further right to ask.
pub async fn clean_up_if_due(ctx: &dyn Context, now: i64) -> Result<Option<i64>, WaferError> {
    let asked = windowed_increment(ctx, CLEAN_UP_KEY, now, CLEAN_UP_EVERY).await?;
    if asked.count > 1 {
        return Ok(None);
    }
    db::delete_by_filters_count(
        ctx,
        TABLE,
        vec![Filter {
            field: "window_start".to_string(),
            operator: FilterOp::LessThan,
            value: json!(now - KEPT.as_secs() as i64),
        }],
    )
    .await
    .map(Some)
    .map_err(|e| db_failed("rate_limits clean-up", e))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use wafer_block::{BlockInfo, InputStream, Message, OutputStream};

    use super::*;
    use crate::{
        db_read,
        test_support::{AfterDbOpContext, TestContext},
    };

    const MINUTE: Duration = Duration::from_secs(60);

    /// Wraps a [`TestContext`] and records the op of every call it makes to
    /// the database block, so a test can count what one repository call
    /// sends. Each is at least one D1 round trip.
    #[derive(Clone)]
    struct DbOpLog {
        inner: TestContext,
        ops: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Context for DbOpLog {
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
            if name == "wafer-run/database" {
                self.ops
                    .lock()
                    .expect("op log")
                    .push(msg.action().to_string());
            }
            self.inner.call_block(name, msg, input).await
        }

        fn is_cancelled(&self) -> bool {
            self.inner.is_cancelled()
        }

        fn registered_blocks(&self) -> &[std::sync::Arc<BlockInfo>] {
            self.inner.registered_blocks()
        }

        fn config_get(&self, key: &str) -> Option<&str> {
            self.inner.config_get(key)
        }

        fn clone_arc(&self) -> Arc<dyn Context> {
            Arc::new(self.clone())
        }
    }

    async fn ctx() -> TestContext {
        TestContext::with_auth()
            .await
            .running_as(crate::blocks::auth::AUTH_BLOCK_ID)
    }

    /// Requests inside one window accumulate, and all of them see the same end
    /// of it. The window is over after exactly its length, and the next request
    /// starts another one from one.
    #[tokio::test]
    async fn increments_within_the_window_and_resets_after_it() {
        let ctx = ctx().await;
        let begin = 1_000_000i64;

        for (now, count, window_ends) in [
            (begin, 1, begin + 60),
            (begin + 1, 2, begin + 60),
            (begin + 59, 3, begin + 60),
            (begin + 60, 1, begin + 120),
            (begin + 61, 2, begin + 120),
        ] {
            assert_eq!(
                windowed_increment(&ctx, "k", now, MINUTE).await.unwrap(),
                Counter { count, window_ends },
                "{} seconds after the first request",
                now - begin
            );
        }
    }

    /// A counter is not kept for longer than [`KEPT`], so a window is not
    /// longer either, whatever the setting says.
    #[tokio::test]
    async fn a_window_is_at_most_as_long_as_a_counter_is_kept() {
        let ctx = ctx().await;
        let now = 1_000_000i64;
        for window in [KEPT, KEPT * 7, Duration::MAX] {
            let counter = windowed_increment(&ctx, &format!("{window:?}"), now, window)
                .await
                .unwrap();
            assert_eq!(counter.window_ends - now, 86_400, "{window:?}");
        }
    }

    /// An increment, and the read of the count it produced, is one call to
    /// the database: the `INSERT … ON CONFLICT … RETURNING *`. On D1 that is
    /// one round trip in front of every rate-limited route, sign-in included.
    #[tokio::test]
    async fn an_increment_is_one_database_call() {
        let ctx = ctx().await;
        let now = 3_000_000i64;
        // A warm counter: the increment under test finds the row and updates
        // it, the path every request after a key's first takes.
        windowed_increment(&ctx, "warm", now, MINUTE).await.unwrap();

        let log = DbOpLog {
            inner: ctx,
            ops: Arc::new(Mutex::new(Vec::new())),
        };
        let counter = windowed_increment(&log, "warm", now + 1, MINUTE)
            .await
            .unwrap();
        assert_eq!(counter.count, 2);
        assert_eq!(
            *log.ops.lock().unwrap(),
            vec!["database.upsert".to_string()],
            "one statement, no read-back"
        );
    }

    /// Two requests on one key whose statements land back to back: each is
    /// charged its own hit, and each sees the count its own hit produced.
    /// The second lands after the first's statement has answered and before
    /// the first has returned, the gap a separate read-back of the counter
    /// would leave open: that read would see the second hit too, and both
    /// requests would report 2.
    #[tokio::test]
    async fn back_to_back_increments_each_see_their_own_count() {
        let ctx = ctx().await;
        let now = 4_000_000i64;

        let second = Arc::new(Mutex::new(None));
        let (racer, seen) = (ctx.clone(), second.clone());
        let first = AfterDbOpContext::new(ctx.clone(), "database.upsert", TABLE, async move {
            let counter = windowed_increment(&racer, "raced", now, MINUTE)
                .await
                .expect("the second increment");
            *seen.lock().unwrap() = Some(counter.count);
        });

        let first_count = windowed_increment(&first, "raced", now, MINUTE)
            .await
            .unwrap()
            .count;
        assert!(
            first.fired(),
            "the second increment must land inside the first"
        );
        assert_eq!(
            (first_count, *second.lock().unwrap()),
            (1, Some(2)),
            "each request reports the count its own hit produced"
        );
        assert_eq!(
            windowed_increment(&ctx, "raced", now, MINUTE)
                .await
                .unwrap()
                .count,
            3,
            "both hits were charged"
        );
    }

    /// Many requests on one key at once: the statement is atomic, so no hit
    /// is lost and no two requests see the same count.
    #[tokio::test]
    async fn concurrent_increments_count_every_hit_once() {
        let ctx = ctx().await;
        let now = 5_000_000i64;
        let hits = 16usize;

        let mut counts = futures::future::join_all((0..hits).map(|_| {
            let ctx = ctx.clone();
            async move {
                windowed_increment(&ctx, "crowd", now, MINUTE)
                    .await
                    .unwrap()
                    .count
            }
        }))
        .await;
        counts.sort_unstable();
        assert_eq!(counts, (1..=hits as i64).collect::<Vec<_>>());
    }

    /// A counter past its window restarts at one in the same single statement,
    /// and the requests after it count up from there, not from the old total.
    #[tokio::test]
    async fn a_rolled_window_restarts_the_count_in_one_call() {
        let ctx = ctx().await;
        let now = 6_000_000i64;
        for _ in 0..3 {
            windowed_increment(&ctx, "rolled", now, MINUTE)
                .await
                .unwrap();
        }

        let later = now + 600;
        let log = DbOpLog {
            inner: ctx.clone(),
            ops: Arc::new(Mutex::new(Vec::new())),
        };
        assert_eq!(
            windowed_increment(&log, "rolled", later, MINUTE)
                .await
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            *log.ops.lock().unwrap(),
            vec!["database.upsert".to_string()]
        );
        assert_eq!(
            windowed_increment(&ctx, "rolled", later + 1, MINUTE)
                .await
                .unwrap()
                .count,
            2
        );
    }

    /// A machine whose clock is ahead began the window. Nobody waits longer
    /// than a window for it.
    #[tokio::test]
    async fn a_window_that_began_ahead_of_this_clock_ends_within_a_window() {
        let ctx = ctx().await;
        let now = 8_000_000i64;
        for (now, count, window_ends) in [(now + 30, 1, now + 90), (now, 2, now + 60)] {
            assert_eq!(
                windowed_increment(&ctx, "ahead", now, MINUTE)
                    .await
                    .unwrap(),
                Counter { count, window_ends }
            );
        }
    }

    /// A key can hold a visitor's address, so an answer without a counter is
    /// described by what is missing in it, and by nothing it holds.
    #[test]
    fn an_answer_without_a_counter_names_the_missing_field() {
        let row = |fields: serde_json::Value| Record {
            id: "an id".to_string(),
            data: serde_json::from_value(fields).unwrap(),
        };
        for (answer, missing) in [
            (None, "a row"),
            (
                Some(row(json!({ "key": "192.0.2.7:test", "count": 1 }))),
                "`window_start`",
            ),
            (
                Some(row(
                    json!({ "key": "192.0.2.7:test", "count": "one", "window_start": 1 }),
                )),
                "`count`",
            ),
        ] {
            let error = Counter::of(answer.as_ref(), 1, 60).unwrap_err().to_string();
            assert!(error.contains(missing), "{error}");
            assert!(!error.contains("192.0.2.7"), "{error}");
        }
    }

    #[tokio::test]
    async fn keys_are_counted_independently() {
        let ctx = ctx().await;
        let now = 2_000_000i64;
        windowed_increment(&ctx, "a", now, MINUTE).await.unwrap();
        windowed_increment(&ctx, "a", now, MINUTE).await.unwrap();
        assert_eq!(
            windowed_increment(&ctx, "b", now, MINUTE)
                .await
                .unwrap()
                .count,
            1
        );
    }

    /// The first caller in an hour removes the counters whose window began more
    /// than a day ago. Until the hour is over nobody else does.
    #[tokio::test]
    async fn counters_go_a_day_after_their_window_began() {
        let ctx = ctx().await;
        let begin = 7_000_000i64;
        for (key, now) in [("older", begin), ("younger", begin + 1)] {
            windowed_increment(&ctx, key, now, MINUTE).await.unwrap();
        }

        let (hour, day) = (3_600i64, 86_400i64);
        let first = begin + day + 1;
        for (now, removed, left) in [
            (first, Some(1), vec!["clean-up", "younger"]),
            (first + 1, None, vec!["clean-up", "younger"]),
            (first + hour - 1, None, vec!["clean-up", "younger"]),
            (first + hour, Some(1), vec!["clean-up"]),
            // Its own counter is in use, however long nobody has asked.
            (first + 9 * day, Some(0), vec!["clean-up"]),
        ] {
            assert_eq!(
                clean_up_if_due(&ctx, now).await.unwrap(),
                removed,
                "{} seconds after the first time",
                now - first
            );
            let mut keys: Vec<String> = db_read::list_every(&ctx, TABLE, vec![])
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.data["key"].as_str().unwrap().to_string())
                .collect();
            keys.sort();
            assert_eq!(keys, left);
        }
    }
}
