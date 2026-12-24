//! Row-level access over `wafer_run__auth__bootstrap_tokens`.
//!
//! A row is one installed bootstrap token: sha256 of the raw token
//! (`token_hash`, UNIQUE) and when it stops being redeemable (`expires_at`).
//! [`insert_if_absent`] installs one (`auth::bootstrap::run`, on `Init`), and
//! [`is_valid`] answers whether one is live. The redemption route
//! (`POST /b/auth/api/bootstrap`) uses the rest: [`take_all_live`] spends the
//! token it is given and every other live one, and [`put_back`] restores them
//! when that redemption created nobody.

use serde_json::{json, Value};
use wafer_block::{
    db::{Filter, FilterOp},
    wire::database::{BatchWrite, OnConflict, UpsertRequest},
};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, WaferError};

use super::now_iso;
use crate::{
    blocks::errors::db_failed,
    db_read::{self, Bound},
    util::{hex_encode, RecordExt},
};

pub const TABLE: &str = "wafer_run__auth__bootstrap_tokens";

/// A token [`take_all_live`] took: what [`put_back`] restores it from. Both
/// values as their columns hold them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveToken {
    /// sha256 of the raw token, in hex.
    pub token_hash: String,
    /// When the token stops being redeemable.
    pub expires_at: String,
}

/// The columns of a token's row as it is inserted now.
fn new_row(token_hash: &str, expires_at: &str) -> Vec<(String, Value)> {
    vec![
        ("id".to_string(), json!(uuid::Uuid::now_v7().to_string())),
        ("token_hash".to_string(), json!(token_hash)),
        ("created_at".to_string(), json!(now_iso())),
        ("expires_at".to_string(), json!(expires_at)),
    ]
}

/// The rows of the tokens that are still redeemable. Compared as ISO-8601
/// strings, to match the text format the migration schema stores.
fn unexpired() -> Filter {
    Filter {
        field: "expires_at".into(),
        operator: FilterOp::GreaterEqual,
        value: json!(now_iso()),
    }
}

/// Install a row for `token_hash` expiring at `expires_at`, unless a row for
/// that hash is already there. `true` when this call installed it, `false`
/// when it found one and left it exactly as it was.
///
/// One `INSERT … ON CONFLICT (token_hash) DO NOTHING RETURNING *`, so the
/// "is it there" and the "install it" cannot be split by another writer: two
/// runtimes installing the same token at once (two Cloudflare isolates, two
/// native processes over one PostgreSQL) leave one row, and neither fails.
///
/// The existing row is never rewritten, expired or not. `auth::bootstrap::run`
/// calls this on every `Init` while the site has no administrator, and every
/// runtime build runs `Init`; a rewrite would restart the token's 24 hours on
/// each of them.
pub async fn insert_if_absent(
    ctx: &dyn Context,
    token_hash: &[u8],
    expires_at: &str,
) -> Result<bool, WaferError> {
    let installed = db::upsert_returning(
        ctx,
        TABLE,
        new_row(&hex_encode(token_hash), expires_at),
        vec!["token_hash".to_string()],
        // No columns to set: `DO NOTHING` on a conflict.
        OnConflict::SetColumns(Vec::new()),
    )
    .await
    .map_err(|e| db_failed("bootstrap_tokens insert", e))?;
    Ok(installed.is_some())
}

/// Returns true iff an unexpired row exists with the given hash.
pub async fn is_valid(ctx: &dyn Context, token_hash: &[u8]) -> Result<bool, WaferError> {
    let filters = vec![
        Filter {
            field: "token_hash".into(),
            operator: FilterOp::Equal,
            value: json!(hex_encode(token_hash)),
        },
        unexpired(),
    ];
    let records = db_read::list_bounded(
        ctx,
        TABLE,
        filters,
        Bound::UniqueKey("bootstrap_tokens.token_hash is declared UNIQUE"),
    )
    .await
    .map_err(|e| db_failed("bootstrap_tokens lookup", e))?;
    Ok(!records.is_empty())
}

/// Take every unexpired token out of the table, in a single
/// `DELETE ... RETURNING` round trip (`db::take_by_filters` /
/// `ServiceOp::DATABASE_TAKE_WHERE`, built via
/// `wafer_sql_utils::query::build_delete_where_returning`), and return what
/// was taken.
///
/// All of them, because every token is there to create the first
/// administrator: the redemption that does so ends the others. And because
/// "which are still valid" and "remove them" are the same SQL statement, the
/// database serializes redemptions that arrive at once, whether they present
/// one token or several: a row is returned to one caller only. A caller MUST
/// take the tokens *before* it creates the privileged account and go on only
/// when its own is among them, so only the winner of the atomic take
/// proceeds; everyone else owes the rows they did get to [`put_back`].
pub async fn take_all_live(ctx: &dyn Context) -> Result<Vec<LiveToken>, WaferError> {
    let taken = db::take_by_filters(ctx, TABLE, vec![unexpired()])
        .await
        .map_err(|e| db_failed("bootstrap_tokens take_all_live", e))?;
    Ok(taken
        .iter()
        .map(|row| LiveToken {
            token_hash: row.str_field("token_hash").to_string(),
            expires_at: row.str_field("expires_at").to_string(),
        })
        .collect())
}

/// Put `tokens` back, each with the expiry it had: the redemption that took
/// them created nobody, and they stay redeemable for as long as before.
///
/// One transaction, all of them or none. A start in the meantime may have
/// installed a configured token again; its row gets the earlier expiry back
/// too, so that a redemption that failed never extends a token.
pub async fn put_back(ctx: &dyn Context, tokens: &[LiveToken]) -> Result<(), WaferError> {
    if tokens.is_empty() {
        return Ok(());
    }
    let rows = tokens
        .iter()
        .map(|token| {
            BatchWrite::Upsert(UpsertRequest {
                collection: TABLE.to_string(),
                data: new_row(&token.token_hash, &token.expires_at),
                conflict_columns: vec!["token_hash".to_string()],
                on_conflict: OnConflict::SetColumns(vec!["expires_at".to_string()]),
            })
        })
        .collect();
    db::batch(ctx, rows)
        .await
        .map_err(|e| db_failed("bootstrap_tokens put_back", e))?;
    Ok(())
}

#[cfg(test)]
mod typed_client_tests {
    use super::*;
    use crate::test_support::TestContext;

    fn future_iso(secs: i64) -> String {
        (chrono::Utc::now() + chrono::Duration::seconds(secs))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    fn past_iso(secs: i64) -> String {
        (chrono::Utc::now() - chrono::Duration::seconds(secs))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    #[tokio::test]
    async fn insert_then_validate_round_trips_under_wrap() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let hash = vec![0xab_u8; 32];
        assert!(insert_if_absent(&ctx, &hash, &future_iso(3600))
            .await
            .unwrap());
        assert!(is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn unknown_hash_is_invalid() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let hash = vec![0xcd_u8; 32];
        assert!(!is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn expired_hash_is_invalid() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let hash = vec![0xef_u8; 32];
        assert!(insert_if_absent(&ctx, &hash, &past_iso(3600))
            .await
            .unwrap());
        assert!(!is_valid(&ctx, &hash).await.unwrap());
    }

    const FIRST: [u8; 32] = [0x11; 32];
    const SECOND: [u8; 32] = [0x12; 32];

    /// [`FIRST`] and [`SECOND`] installed and taken. The first one expires
    /// earlier.
    async fn install_and_take_two(ctx: &TestContext) -> Vec<LiveToken> {
        let installed = [(FIRST, future_iso(60)), (SECOND, future_iso(3600))];
        for (hash, expires_at) in &installed {
            assert!(insert_if_absent(ctx, hash, expires_at).await.unwrap());
        }
        let taken = take_all_live_sorted(ctx).await;
        assert_eq!(
            taken,
            installed.map(|(hash, expires_at)| LiveToken {
                token_hash: hex_encode(&hash),
                expires_at,
            }),
            "a take returns every live token, as it was installed"
        );
        taken
    }

    async fn take_all_live_sorted(ctx: &TestContext) -> Vec<LiveToken> {
        let mut taken = take_all_live(ctx).await.unwrap();
        taken.sort_by(|a, b| a.token_hash.cmp(&b.token_hash));
        taken
    }

    #[tokio::test]
    async fn take_all_live_takes_every_live_token_exactly_once() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        install_and_take_two(&ctx).await;
        assert!(
            take_all_live(&ctx).await.unwrap().is_empty(),
            "a second take must find nothing left"
        );
    }

    /// The same single-use contract as
    /// [`take_all_live_takes_every_live_token_exactly_once`], but over a
    /// file-backed database — the read/write-split topology every native
    /// deployment runs, and the one the in-memory fixture above cannot
    /// produce (see [`TestContext::new_on_disk`]).
    ///
    /// `take_all_live` is a `DELETE … RETURNING`, a write. Dispatched down
    /// the read path it would reach a `SQLITE_OPEN_READ_ONLY` connection, and
    /// the redemption handler (`POST /b/auth/api/bootstrap`,
    /// [`crate::blocks::auth_ui::api::bootstrap`]) would answer 401 for a
    /// perfectly valid token on every native deployment — invisible to every
    /// in-memory test, which is why this one exists.
    #[tokio::test]
    async fn take_all_live_takes_the_rows_of_a_file_backed_database() {
        let ctx = TestContext::with_auth_on_disk()
            .await
            .running_as("wafer-run/auth");
        install_and_take_two(&ctx).await;
        for hash in [FIRST, SECOND] {
            assert!(
                !is_valid(&ctx, &hash).await.unwrap(),
                "a taken token must be gone from the table, not merely \
                 reported as taken"
            );
        }
        assert!(take_all_live(&ctx).await.unwrap().is_empty());
    }

    /// An expired token is not redeemable, so it is not taken either: the row
    /// stays, and stays what keeps a restart from installing it again.
    #[tokio::test]
    async fn take_all_live_leaves_an_expired_token() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let hash = [0x33_u8; 32];
        assert!(insert_if_absent(&ctx, &hash, &past_iso(3600))
            .await
            .unwrap());

        assert!(take_all_live(&ctx).await.unwrap().is_empty());
        assert!(
            !insert_if_absent(&ctx, &hash, &future_iso(3600))
                .await
                .unwrap(),
            "the expired row is still there"
        );
        assert!(!is_valid(&ctx, &hash).await.unwrap());
    }

    #[tokio::test]
    async fn put_back_restores_every_token_with_its_own_expiry() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let taken = install_and_take_two(&ctx).await;
        put_back(&ctx, &taken).await.unwrap();
        assert_eq!(take_all_live_sorted(&ctx).await, taken);

        put_back(&ctx, &[]).await.expect("nothing to put back");
        assert!(take_all_live(&ctx).await.unwrap().is_empty());
    }

    /// A start between the take and the put-back installs the configured
    /// token again, for 24 hours from then. The put-back gives it the expiry
    /// it had.
    #[tokio::test]
    async fn put_back_restores_the_expiry_of_a_token_installed_again() {
        let ctx = TestContext::with_auth().await.running_as("wafer-run/auth");
        let taken = install_and_take_two(&ctx).await;
        assert!(insert_if_absent(&ctx, &FIRST, &future_iso(86_400))
            .await
            .unwrap());

        put_back(&ctx, &taken).await.unwrap();
        assert_eq!(take_all_live_sorted(&ctx).await, taken);
    }
}
