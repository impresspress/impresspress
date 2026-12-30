//! The browsers in which the site's owner is signed in,
//! `impresspress__site__sessions`.
//!
//! A session is open while its key is the site's key and it has not expired.
//! Its token is in a cookie that only the addresses below `/b/site` get, and
//! the row holds the token's fingerprint. It is no session of an account:
//! neither opens the other's routes.

use chrono::{Duration, Utc};
use serde_json::json;
use wafer_block::db::{Filter, FilterOp};
use wafer_core::clients::database as db;
use wafer_run::{context::Context, ErrorCode, Message, WaferError};

use super::{config::is_sha256, keys, store::timestamp};
use crate::{
    blocks::errors::db_failed,
    db_read::{self, Bound},
    util::{hex_encode, json_map, sha256_hex, RecordExt},
};

pub const TABLE: &str = "impresspress__site__sessions";

const COOKIE: &str = "impresspress_site";

/// The cookie has no end of its own, so it goes with the browser. One that
/// opens its tabs again keeps it, and then this is the end.
const LONGEST: Duration = Duration::hours(12);

fn filter(field: &str, operator: FilterOp, value: String) -> Filter {
    Filter {
        field: field.into(),
        operator,
        value: json!(value),
    }
}

/// Open a session for whoever has the key `key_number`, and say its token.
/// Sessions that have expired are deleted.
pub async fn begin(ctx: &dyn Context, key_number: i64) -> Result<String, WaferError> {
    let now = Utc::now();
    let expired = filter("expires_at", FilterOp::LessEqual, timestamp(now));
    db::delete_by_filters(ctx, TABLE, vec![expired])
        .await
        .map_err(|e| db_failed("site: delete expired sessions", e))?;

    // From the system: a site has no crypto service.
    let mut token = [0u8; 32];
    getrandom::getrandom(&mut token).map_err(|e| {
        WaferError::new(
            ErrorCode::Internal,
            format!("no random bytes for a session: {e}"),
        )
    })?;
    let token = hex_encode(&token);
    let row = json_map(json!({
        "token_hash": sha256_hex(token.as_bytes()),
        "key_number": key_number,
        "expires_at": timestamp(now + LONGEST),
        "created_at": timestamp(now),
        "updated_at": timestamp(now),
    }));
    db::create(ctx, TABLE, row)
        .await
        .map_err(|e| db_failed("site: open a session", e))?;
    Ok(token)
}

/// The fingerprint of the token that `msg` carries, if it can be one.
fn token_of(msg: &Message) -> Option<String> {
    let token = msg.cookie(COOKIE);
    // Both are 64 hex digits.
    is_sha256(token).then(|| sha256_hex(token.as_bytes()))
}

/// Whether `msg` comes from a browser in which the owner is signed in.
pub async fn is_open(ctx: &dyn Context, msg: &Message) -> Result<bool, WaferError> {
    let Some(token) = token_of(msg) else {
        return Ok(false);
    };
    let filters = vec![
        filter("token_hash", FilterOp::Equal, token),
        filter("expires_at", FilterOp::GreaterThan, timestamp(Utc::now())),
    ];
    let rows = db_read::list_bounded(
        ctx,
        TABLE,
        filters,
        Bound::UniqueKey("sessions.token_hash is declared UNIQUE"),
    )
    .await
    .map_err(|e| db_failed("site: read a session", e))?;
    let Some(session) = rows.first() else {
        return Ok(false);
    };
    Ok(keys::current(ctx).await? == Some(session.i64_field("key_number")))
}

/// End the session of `msg`, if it has one.
pub async fn end(ctx: &dyn Context, msg: &Message) -> Result<(), WaferError> {
    let Some(token) = token_of(msg) else {
        return Ok(());
    };
    let this = filter("token_hash", FilterOp::Equal, token);
    db::delete_by_filters(ctx, TABLE, vec![this])
        .await
        .map_err(|e| db_failed("site: end a session", e))
}

/// The cookie that gives `token` to the browser which sent `msg`.
///
/// `Lax`, because the tab can be opened by another site, the sandbox: with
/// `Strict` its owner would look signed out there. Without `Secure` only for a
/// page on plain http, which is one on the same computer
/// ([`crate::site_address::key_may_travel`]): not every browser keeps a
/// `Secure` cookie from there.
pub fn cookie(msg: &Message, token: &str) -> String {
    let secure = if msg.header("origin").starts_with("http://") {
        ""
    } else {
        "; Secure"
    };
    format!("{COOKIE}={token}; HttpOnly; Path=/b/site; SameSite=Lax{secure}")
}

/// The cookie that takes it away again.
pub fn no_cookie(msg: &Message) -> String {
    format!("{}; Max-Age=0", cookie(msg, ""))
}
