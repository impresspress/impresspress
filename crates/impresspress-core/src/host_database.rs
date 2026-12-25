//! What the host says about its database.
//!
//! On native and on Cloudflare a write is stored when the call returns, and
//! several instances may write at once. Nothing is set there.
//!
//! The browser keeps the whole database in memory and writes all of it to
//! disk at certain moments, while a stored file is on disk at once. It says so
//! with [`kept_in_memory`], and two things follow:
//!
//! - Work that changes a stored file because of what a row says waits for
//!   [`persist`] in between. Running it after the response instead
//!   ([`crate::deferred`]) would not do: that work also runs when the database
//!   could not be written.
//! - One worker at a time has the database, and it has ended before the next
//!   one answers a request. So whatever was under way before [`only_since`] is
//!   over.

use std::cell::Cell;

use chrono::{DateTime, Utc};

/// The answer to "write the database now".
#[cfg(not(target_arch = "wasm32"))]
pub type Persisting = futures::future::BoxFuture<'static, Result<(), String>>;
/// The answer to "write the database now".
#[cfg(target_arch = "wasm32")]
pub type Persisting = futures::future::LocalBoxFuture<'static, Result<(), String>>;

#[derive(Clone, Copy)]
struct InMemory {
    persist: fn() -> Persisting,
    since: DateTime<Utc>,
}

thread_local! {
    static IN_MEMORY: Cell<Option<InMemory>> = const { Cell::new(None) };
}

/// This host keeps its database in memory, and `persist` writes it to disk. It
/// answers `Ok` only when every write that has returned so far is stored.
///
/// The first call on a thread counts, with its time as [`only_since`]: a worker
/// that starts its runtime a second time is still the same worker.
pub fn kept_in_memory(persist: fn() -> Persisting) {
    IN_MEMORY.with(|host| {
        if host.get().is_none() {
            host.set(Some(InMemory {
                persist,
                since: Utc::now(),
            }));
        }
    });
}

/// Every write that has returned so far is stored once this answers `Ok`. On
/// an `Err` they may be in memory only.
pub async fn persist() -> Result<(), String> {
    let Some(host) = IN_MEMORY.with(Cell::get) else {
        return Ok(());
    };
    (host.persist)().await
}

/// Since when nobody but this worker has written to the database, or `None`
/// where others may at any time.
pub fn only_since() -> Option<DateTime<Utc>> {
    IN_MEMORY.with(Cell::get).map(|host| host.since)
}
