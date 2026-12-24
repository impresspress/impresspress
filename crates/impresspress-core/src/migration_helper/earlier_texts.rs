//! The shipped files whose statements changed after databases had recorded
//! them, and when that is allowed.
//!
//! A shipped file keeps its statements: a database refuses a build whose copy
//! of an applied file hashes to something else than it recorded
//! ([`Refusal::ContentChanged`](super::Refusal::ContentChanged)), so a change
//! goes in a new file. A new file does not help where a supported database
//! cannot run the shipped one, because the run stops there and reaches no
//! later file. So a shipped text changes
//!
//! - only when a supported database cannot run it,
//! - only to a text with the same effect on every row, which
//!   `tests/migration_earlier_texts.rs` shows for each entry,
//! - and only with an entry in [`EARLIER_TEXTS`], which stays there. In CI
//!   `examples/migration-history.rs --check` asks for one for every content
//!   hash that a file had on main and no longer has.
//!
//! A database that recorded the earlier text then goes on: its ledger row
//! stays as it is, and the file does not run again. Every other recorded hash
//! is refused as before. The earlier text itself is kept under the block's
//! `migrations/history/`, where `examples/migration-history.rs` writes it from
//! main's git history.

use wafer_sql_utils::Backend;

use crate::platform_state::applied_migrations::AppliedMigration;

/// The text a shipped file had before its statements changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierText {
    /// The block, as its ledger rows name it.
    pub block: &'static str,
    /// The file's basename.
    pub file: &'static str,
    pub dialect: Backend,
    /// [`content_hash`](super::content_hash) of the text: what the ledger of
    /// a database that applied it records.
    pub content_sha256: &'static str,
}

/// Every earlier text a database may have recorded for a file this build
/// ships with other statements.
pub const EARLIER_TEXTS: &[EarlierText] = &[
    // Why: D1 takes no `GLOB` pattern of more than 50 bytes, and this text
    // tests a key's expiry with one of 79.
    EarlierText {
        block: "wafer-run/auth",
        file: "015_api_key_expiry_canonical",
        dialect: Backend::Sqlite,
        content_sha256: "6a15175386166c465e4060541c6e8203dcfabed4dc53a0edcacae54f86905764",
    },
    // Why: the same limit, and a pattern of 75 bytes for a share's
    // `created_at` and for its file's.
    EarlierText {
        block: "impresspress/files",
        file: "006_share_object_id",
        dialect: Backend::Sqlite,
        content_sha256: "76be97fdcf032dd218e1b6d4faf665141b3a4bf86c1b2c16dae6d55fdb0bd0ee",
    },
];

/// Whether `row`, from the ledger of a database in `dialect`, records an
/// earlier text of its file.
pub(super) fn is_recorded_by(row: &AppliedMigration, dialect: Backend) -> bool {
    EARLIER_TEXTS.iter().any(|earlier| {
        earlier.block == row.block_name
            && earlier.file == row.file_name
            && earlier.dialect == dialect
            && earlier.content_sha256 == row.content_sha256
    })
}
