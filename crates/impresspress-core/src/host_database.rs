//! What the host says about its database.
//!
//! On native and on Cloudflare a write is stored when the call returns, and
//! several instances may write at once. Nothing is set there.
//!
//! The browser keeps the whole database in memory and writes all of it to
//! disk at certain moments, while a stored file is on disk at once. It says so
//! with [`kept_in_memory`], and two things follow:
//!
//! - An upload that replaces a file waits for [`persist`] before it deletes
//!   the replaced bytes, as the row on disk may still name them. Deleting a
//!   file, and sweeping what an upload left of a new one, do not wait: on a
//!   full disk they have to free space first. Deleting the replaced
//!   bytes after the response instead ([`crate::deferred`]) would not do: that
//!   work also runs when the database could not be written.
//! - One worker at a time has the database, and it has ended before the next
//!   one answers a request. So whatever this worker did not start itself is
//!   over ([`only_writer`]).

use std::cell::Cell;

/// The answer to "write the database now".
#[cfg(not(target_arch = "wasm32"))]
pub type Persisting = futures::future::BoxFuture<'static, Result<(), String>>;
/// The answer to "write the database now".
#[cfg(target_arch = "wasm32")]
pub type Persisting = futures::future::LocalBoxFuture<'static, Result<(), String>>;

thread_local! {
    static PERSIST: Cell<Option<fn() -> Persisting>> = const { Cell::new(None) };
}

/// This host keeps its database in memory, and `persist` writes it to disk. It
/// answers `Ok` only when every write that has returned so far is stored.
pub fn kept_in_memory(persist: fn() -> Persisting) {
    PERSIST.set(Some(persist));
}

/// Every write that has returned so far is stored once this answers `Ok`. On
/// an `Err` they may be in memory only.
pub async fn persist() -> Result<(), String> {
    match PERSIST.get() {
        Some(persist) => persist().await,
        None => Ok(()),
    }
}

/// Whether nobody but this worker writes to the database while it runs.
pub fn only_writer() -> bool {
    PERSIST.get().is_some()
}
