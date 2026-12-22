use wafer_core::clients::crypto;
use wafer_run::{context::Context, ErrorCode, Message, OutputStream};

use super::{
    repo::{self, shares::ShareState},
    serving::{self, Opened, Wanted},
};
use crate::{
    blocks::{
        crud,
        rate_limit::{check_rate_limit, ip_identity, RateLimit, RateLimitOutcome, UserRateLimiter},
    },
    http::{err_internal, err_internal_no_cause, err_not_found, err_unavailable},
    util::hex_encode,
};

/// Bytes of entropy in a share token. 256 bits of CSPRNG output is what
/// makes the token unguessable, which is the whole of its secrecy: it is a
/// bearer credential naming one row, not a signed assertion about it.
const SHARE_TOKEN_BYTES: usize = 32;

/// Mint the opaque token that addresses a share link.
///
/// The token says nothing — not the bucket, not the key, not a lifetime.
/// The share row it selects carries the expiry and the access cap, and
/// [`handle_direct_access`] enforces both from that row, so a link lives
/// exactly as long as the share its owner created and there is no second
/// clock to disagree with it.
pub async fn generate_share_token(ctx: &dyn Context) -> Result<String, OutputStream> {
    crypto::random_bytes(ctx, SHARE_TOKEN_BYTES)
        .await
        .map(|bytes| hex_encode(&bytes))
        .map_err(|e| err_internal("Token generation failed", e))
}

/// The path of the public link `token` addresses, relative to the
/// deployment's origin.
pub(super) fn link_path(token: &str) -> String {
    format!("/b/storage/direct/{token}")
}

/// Answer a share link that serves nothing: [`serving::refuse`], whose page
/// sends the visitor home. It is the bare page whoever opens the link — a
/// share link is not a page of the app, and no account changes what it
/// answers.
async fn dead_link(
    ctx: &dyn Context,
    msg: &Message,
    status: u16,
    sentence: &str,
    json: OutputStream,
) -> OutputStream {
    let home = ("Go home", "/");
    serving::refuse(ctx, msg, status, "Link unavailable", sentence, home, json).await
}

/// Why a share link that has been opened as often as it allows is refused.
const SHARE_LIMIT_REACHED: &str = "Share link access limit reached";

pub async fn handle_direct_access(
    ctx: &dyn Context,
    msg: &Message,
    limiter: &UserRateLimiter,
) -> OutputStream {
    // `{token}` in `GET /b/storage/direct/{token}`, as the block's route
    // table bound it.
    let token = match crud::path_var(msg, "token", "Missing share token") {
        Ok(value) => value,
        Err(response) => return response,
    };

    // Rate-limit per client network (`ip_identity`) before doing any work —
    // `/storage/direct/*` is public (no auth required) so without this an
    // attacker can enumerate valid tokens / amplify DOS by issuing many
    // lookups.
    let identity = ip_identity(msg);
    match check_rate_limit(limiter, ctx, &identity, "share_direct", RateLimit::API_READ).await {
        RateLimitOutcome::Limited(r) => return r,
        // Allowed headers can't be attached to a binary file response here —
        // accept this as a known limitation; the platform layer would need
        // streaming-meta middleware to inject them.
        RateLimitOutcome::Allowed(_) | RateLimitOutcome::Disabled => {}
    }

    // The token is the whole credential: 256 random bits addressing one row,
    // so a lookup miss is the only "wrong token" there is. A lookup that
    // FAILED is not a miss — an outage on the shares table is a 500, not a
    // 404 telling the recipient their link was revoked.
    let share = match repo::shares::find_by_token(ctx, token).await {
        Ok(share) => share,
        Err(e) if e.code == ErrorCode::NotFound => {
            return dead_link(
                ctx,
                msg,
                404,
                "This share link doesn't exist or has been revoked.",
                err_not_found("Share not found or expired"),
            )
            .await
        }
        Err(e) => return crud::db_error_page(msg, e, "Share lookup failed"),
    };

    // The row is the only place a share's lifetime and cap are recorded — the
    // token asserts nothing — and `own_state` is the one reading of it.
    // Whether its file still exists is the next question, asked below.
    match share.own_state(chrono::Utc::now()) {
        ShareState::Active | ShareState::FileDeleted => {}
        ShareState::Expired => {
            return crate::ui::forbidden_response(
                ctx,
                msg,
                "Share link has expired",
                crate::ui::SignedOutAction::GoHome,
            )
            .await
        }
        // Refused before paying for the object. The authority is still the
        // CAS UPDATE below — this read can be stale, and a share at
        // `access_count = max - 1` with two requests in flight is decided
        // there — but a share that is visibly finished must not cost a
        // storage read per request for the rest of its life.
        ShareState::UsedUp => {
            return crate::ui::forbidden_response(
                ctx,
                msg,
                SHARE_LIMIT_REACHED,
                crate::ui::SignedOutAction::GoHome,
            )
            .await
        }
        // A row with no expiry, or one that does not parse, is not a link
        // that lives forever: its end cannot be established, so it is refused
        // as the fault it is, not as an expiry. Nothing in this release can
        // write such a row — `NewShare::expires_at` is not optional and the
        // legacy repair (migration 003) gave every historical row an end —
        // but the column is nullable, so an import, a restore or a
        // hand-written row can still produce one.
        ShareState::Unavailable => {
            tracing::error!(
                share_id = %share.id,
                expires_at = ?share.expires_at,
                bucket = %share.bucket,
                key = %share.key,
                "share row records no readable end; refusing its link",
            );
            return dead_link(
                ctx,
                msg,
                500,
                "This share link can't be opened because of a problem on our side.",
                err_internal_no_cause("Share link is unavailable"),
            )
            .await;
        }
    }

    // Resolve the object BEFORE spending an access, so a link that serves
    // nothing does not burn one of a capped share's: `serving::open` has the
    // object's `ObjectInfo` in hand before any byte is sent.
    //
    // By id: the share is a link to the object it was made for, and not to
    // whatever is stored under that object's name. Nothing here writes to the
    // share. A file that is gone cannot come back under its id, and one whose
    // bytes storage does not hand over may be served by the next request.
    let (object, stream) = match serving::open(ctx, Wanted::WithId(&share.object_id)).await {
        Ok(Opened::File(object, stream)) => (object, stream),
        Ok(Opened::Gone) => {
            return dead_link(
                ctx,
                msg,
                404,
                "The file behind this share link is no longer available.",
                err_not_found("File not found"),
            )
            .await
        }
        Ok(Opened::Unreadable) => {
            let sentence = "The file behind this share link can't be served right now. \
                            Please try again later.";
            return dead_link(ctx, msg, 503, sentence, err_unavailable(sentence)).await;
        }
        Err(e) => return crud::db_error_page(msg, e, "Shared file lookup failed"),
    };

    // Spend the access. The cap lives inside the UPDATE's WHERE clause —
    // this, not the stale read above, is what decides it:
    //   UPDATE shares SET access_count = access_count + 1
    //   WHERE id = ? AND access_count < max_access_count
    // so at most one updater wins per row and rowcount 0 ⇒ cap reached; two
    // concurrent accesses cannot both pass a `max_access_count = 1` share.
    // `None` (no cap) reaches `increment_access_count_capped` as 0, which is
    // the "unlimited" sentinel its filter is written against.
    //
    // This statement IS the cap check, so a failure refuses the download.
    // The read above cannot stand in for it: it saw one moment, and a share
    // one access short of its cap passes it every time.
    let max = share.max_access_count.unwrap_or(0);
    match repo::shares::increment_access_count_capped(ctx, &share.id, max).await {
        Ok(true) => {}
        Ok(false) => {
            return crate::ui::forbidden_response(
                ctx,
                msg,
                SHARE_LIMIT_REACHED,
                crate::ui::SignedOutAction::GoHome,
            )
            .await
        }
        Err(e) => return crud::db_error_page(msg, e, "Share access accounting failed"),
    }

    // The audit trail, unlike the counter, is not load-bearing for the cap:
    // a lost log row is logged and the download proceeds.
    if let Err(e) =
        repo::shares::log_access(ctx, &share.id, msg.remote_addr(), msg.header("User-Agent")).await
    {
        tracing::warn!("Failed to log share access: {e}");
    }

    // Serve the file — stream the body straight from storage (R2
    // `get_streaming` on CF) rather than buffering the whole object in the
    // isolate. The leading meta carries the streaming opt-in marker +
    // content-type + download headers so the pipeline and platform adapter
    // take the streaming response path (see `crate::streaming`).
    //
    // This route is unauthenticated and its bytes are whatever an uploader
    // chose, so the headers come from [`serving`] — the same builder
    // the authenticated download uses. That is what keeps an uploaded page
    // from executing on this origin when its owner sends someone the link.
    //
    // No local fallback for a backend that reports no type: the empty string
    // is not a media type, so `serving` substitutes `application/octet-stream`
    // for it exactly as it does for a type it cannot read.
    let leading = serving::user_object_leading_meta(
        &stream.info().content_type.clone(),
        &object.key,
        serving::Delivery::Preview,
        &[("Cache-Control", "private, max-age=3600")],
    );
    crate::streaming::stream_download(stream, leading)
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use serde_json::json;
    use wafer_core::clients::storage as store;

    use super::{
        super::test_support::{
            routed, seed_legacy_object, share_ctx, share_ctx_before, share_ctx_over, upload_msg,
        },
        *,
    };
    use crate::{
        blocks::rate_limit::UserRateLimiter,
        test_support::{
            anon_msg, auth_msg, output_is_error, output_json, AfterDbOpContext, FailingDbOpContext,
            TestContext,
        },
    };

    /// A token as the block mints them: opaque hex, asserting nothing about
    /// the share it addresses.
    const OPAQUE_TOKEN: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    /// Seed one share row for `photos/a.png` — for the object that has the
    /// name, or for one that is gone — so a test controls the token, the
    /// expiry and the cap the handler will read.
    async fn seed_share(ctx: &TestContext, fields: &[(&str, serde_json::Value)]) -> String {
        let object = repo::objects::find_by_bucket_key(ctx, "photos", "a.png")
            .await
            .expect("object lookup");
        let id = object.map_or("a-deleted-object".to_string(), |object| object.id);
        let mut data = share_row(fields);
        data.insert("object_id".into(), json!(id));
        repo::shares::seed(ctx, data).await.expect("seed share").id
    }

    /// A share row for `photos/a.png` with `fields` over the defaults, and no
    /// `object_id`: one from before migration 006.
    fn share_row(fields: &[(&str, serde_json::Value)]) -> HashMap<String, serde_json::Value> {
        let mut data: HashMap<String, serde_json::Value> = HashMap::new();
        data.insert("token".into(), json!(OPAQUE_TOKEN));
        data.insert("bucket".into(), json!("photos"));
        data.insert("key".into(), json!("a.png"));
        data.insert("created_by".into(), json!("alice"));
        data.insert("created_at".into(), json!(crate::util::now_rfc3339()));
        data.insert("access_count".into(), json!(0));
        // A live expiry by default: every share link records an end, so a
        // fixture without one is the exception a test states for itself.
        data.insert(
            "expires_at".into(),
            json!((chrono::Utc::now() + chrono::Duration::days(365)).to_rfc3339()),
        );
        for (k, v) in fields {
            data.insert((*k).to_string(), v.clone());
        }
        data
    }

    /// `GET /b/storage/direct/{token}` as the public link is fetched: the
    /// URL goes through the block's own route table, so `{token}` is bound
    /// the way the router binds it rather than the way a test believes it
    /// does.
    async fn direct_access(ctx: &dyn Context, token: &str) -> OutputStream {
        let msg = routed(anon_msg("retrieve", &format!("/b/storage/direct/{token}")));
        handle_direct_access(ctx, &msg, &UserRateLimiter::default()).await
    }

    /// The status and body a browser opening the link gets.
    async fn browser_page(ctx: &dyn Context, token: &str) -> (u16, String) {
        let mut msg = routed(anon_msg("retrieve", &format!("/b/storage/direct/{token}")));
        msg.set_meta("http.header.accept", "text/html,application/xhtml+xml");
        let out = handle_direct_access(ctx, &msg, &UserRateLimiter::default()).await;
        let buf = out
            .collect_buffered()
            .await
            .unwrap_or_else(|_| panic!("a browser must get a page, not the JSON error"));
        let status = buf
            .meta
            .iter()
            .find(|e| e.key == "resp.status")
            .map_or(0, |e| e.value.parse().unwrap_or(0));
        (status, String::from_utf8(buf.body).expect("html"))
    }

    /// A visitor who opens a link that will never serve again reads a page
    /// with one sentence, not the JSON the API answers.
    #[tokio::test]
    async fn a_dead_link_is_a_page_for_a_browser() {
        // Revoked, or never minted: nothing tells the two apart.
        let ctx = share_ctx("photos", "alice").await;
        let (status, body) = browser_page(&ctx, OPAQUE_TOKEN).await;
        assert_eq!(status, 404);
        assert!(
            body.contains("This share link doesn't exist or has been revoked."),
            "{body}"
        );

        // The share is there, its file is not.
        let id = seed_share(&ctx, &[]).await;
        let (status, body) = browser_page(&ctx, OPAQUE_TOKEN).await;
        assert_eq!(status, 404);
        assert!(
            body.contains("The file behind this share link is no longer available."),
            "{body}"
        );
        assert!(body.contains(r#"href="/""#), "{body}");
        repo::shares::find_by_id(&ctx, &id)
            .await
            .expect("opening a link removes nothing");

        // A row whose end cannot be established.
        repo::shares::delete(&ctx, &id)
            .await
            .expect("free the token");
        seed_share(&ctx, &[("expires_at", json!(null))]).await;
        let (status, body) = browser_page(&ctx, OPAQUE_TOKEN).await;
        assert_eq!(status, 500);
        assert!(body.contains("problem on our side"), "{body}");
    }

    /// Drain a served response into the bytes the recipient receives.
    async fn served_bytes(out: OutputStream) -> Vec<u8> {
        let mut body = Vec::new();
        let mut events = out;
        while let Some(evt) = futures::StreamExt::next(&mut events).await {
            match evt {
                wafer_block::stream::StreamEvent::Chunk(bytes) => body.extend_from_slice(&bytes),
                wafer_block::stream::StreamEvent::Error(e) => {
                    panic!("the share link errored instead of serving: {}", e.message)
                }
                _ => {}
            }
        }
        body
    }

    /// The share row is the only clock on a link.
    ///
    /// The token addresses a row and says nothing else; a row whose
    /// `expires_at` is a year out is served, whatever any credential-side
    /// lifetime might once have claimed. This is the day-31 failure of a
    /// year-long share: the row reads active and the link says "not found".
    #[tokio::test]
    async fn a_live_share_row_is_served_whatever_its_token_claims() {
        let ctx = share_ctx("photos", "alice").await;
        let stored: &[u8] = b"PNG\x89bytes-that-must-come-back";
        seed_legacy_object(&ctx, "photos", "a.png", stored, "image/png", "alice").await;
        let a_year_out = (chrono::Utc::now() + chrono::Duration::days(365)).to_rfc3339();
        seed_share(&ctx, &[("expires_at", json!(a_year_out))]).await;

        let body = served_bytes(direct_access(&ctx, OPAQUE_TOKEN).await).await;

        assert_eq!(
            body, stored,
            "a share whose row is live must serve, however old the link is"
        );
    }

    /// A share whose expiry has passed is refused — the row's clock is the
    /// one that ends a link now that the token carries none.
    #[tokio::test]
    async fn an_expired_share_is_refused() {
        let ctx = share_ctx("photos", "alice").await;
        seed_legacy_object(&ctx, "photos", "a.png", b"secret", "image/png", "alice").await;
        let yesterday = (chrono::Utc::now() - chrono::Duration::days(1)).to_rfc3339();
        let id = seed_share(&ctx, &[("expires_at", json!(yesterday))]).await;

        assert!(
            output_is_error(direct_access(&ctx, OPAQUE_TOKEN).await, "PermissionDenied").await,
            "a share past its expiry must not serve"
        );
        assert_eq!(
            repo::shares::find_by_id(&ctx, &id)
                .await
                .expect("share row")
                .access_count,
            0,
            "a refused link spends no access"
        );
    }

    /// A token that addresses no row — never minted, or revoked since — is
    /// a 404. Nothing else stands between a guess and the shares table now
    /// that there is no signature to check first.
    #[tokio::test]
    async fn a_token_that_addresses_no_row_is_not_found() {
        let ctx = share_ctx("photos", "alice").await;
        let id = seed_share(&ctx, &[]).await;
        repo::shares::delete(&ctx, &id).await.expect("revoke it");

        assert!(
            output_is_error(direct_access(&ctx, OPAQUE_TOKEN).await, "NotFound").await,
            "a revoked share must stop serving"
        );
        assert!(
            output_is_error(
                direct_access(&ctx, "not-a-token-anyone-minted").await,
                "NotFound"
            )
            .await,
            "a guessed token must be a 404"
        );
    }

    /// A share link minted under the old JWT token scheme stays dead.
    ///
    /// Its token used to carry a 30-day expiry that was checked before the
    /// row was read, and its row carries no expiry of its own (the share
    /// modal's expiry never reached the handler). Reading that token as the
    /// opaque string it now is would make every such link permanently live,
    /// so the block's `003_legacy_share_token_expiry` migration writes the
    /// expiry the JWT used to impose. This builds the files schema up to the
    /// repair, seeds the row, applies the shipped list through the real
    /// runner (which runs the repair) and then drives the real handler.
    #[tokio::test]
    async fn a_legacy_jwt_share_link_stays_dead_after_its_thirty_days() {
        use super::super::migrations::{LEGACY_SHARE_TOKEN_EXPIRY, SQLITE_MIGRATIONS};
        let ctx = share_ctx_before("photos", "alice", LEGACY_SHARE_TOKEN_EXPIRY).await;
        seed_legacy_object(
            &ctx,
            "photos",
            "a.png",
            b"once-shared",
            "image/png",
            "alice",
        )
        .await;

        // A row as the old code left it: a JWT token, minted well over 30
        // days ago, with no expiry on the row at all.
        const LEGACY_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJ0eXBlIjoic2hhcmUifQ.sig";
        let minted = (chrono::Utc::now() - chrono::Duration::days(90)).to_rfc3339();
        let id = repo::shares::seed(
            &ctx,
            share_row(&[
                ("token", json!(LEGACY_TOKEN)),
                ("created_at", json!(minted)),
                ("expires_at", json!(null)),
            ]),
        )
        .await
        .expect("seed share")
        .id;
        assert_eq!(
            repo::shares::find_by_id(&ctx, &id)
                .await
                .expect("share row")
                .expires_at,
            None,
            "precondition: a legacy UI-created share carries no expiry"
        );

        // The upgrade: the shipped list, whose pending files are the repair
        // and what follows it.
        crate::migration_helper::apply_pending(
            &ctx,
            super::super::FilesBlock::BLOCK_NAME,
            SQLITE_MIGRATIONS,
            &[],
        )
        .await
        .expect("apply the legacy-expiry repair");

        assert!(
            output_is_error(direct_access(&ctx, LEGACY_TOKEN).await, "PermissionDenied").await,
            "a legacy link that is dead today must not come back to life"
        );
    }

    /// A row that records no end is refused, not served forever.
    ///
    /// Nothing in this release writes one — `NewShare::expires_at` is not
    /// optional — but the column is nullable, so an import, a restore or a
    /// hand-written row can still produce one. The serving path is where
    /// that stops, so the invariant does not rest on "no such row exists".
    #[tokio::test]
    async fn a_share_that_records_no_end_is_refused() {
        let ctx = share_ctx("photos", "alice").await;
        seed_legacy_object(&ctx, "photos", "a.png", b"secret", "image/png", "alice").await;
        let id = seed_share(&ctx, &[("expires_at", json!(null))]).await;
        assert_eq!(
            repo::shares::find_by_id(&ctx, &id)
                .await
                .expect("share row")
                .expires_at,
            None,
            "precondition: the row under test records no end"
        );

        assert!(
            output_is_error(direct_access(&ctx, OPAQUE_TOKEN).await, "Internal").await,
            "a share with no recorded end must be refused, not served forever"
        );
    }

    /// An expiry that cannot be read is not an absent expiry.
    ///
    /// The owner set one; a value the handler cannot parse cannot be shown
    /// to be in the future, so the link is refused rather than served
    /// forever.
    #[tokio::test]
    async fn an_unreadable_expiry_is_not_a_share_that_never_expires() {
        let ctx = share_ctx("photos", "alice").await;
        seed_legacy_object(&ctx, "photos", "a.png", b"secret", "image/png", "alice").await;
        seed_share(&ctx, &[("expires_at", json!("next tuesday"))]).await;

        assert!(
            output_is_error(direct_access(&ctx, OPAQUE_TOKEN).await, "Internal").await,
            "an expiry the handler cannot parse must refuse the link as the fault it is, \
             neither serving it forever nor telling the recipient it expired"
        );
    }

    /// A share lookup that FAILED is not a share that does not exist.
    ///
    /// Answering 404 during an outage tells the recipient their link was
    /// revoked, and tells the owner nothing.
    #[tokio::test]
    async fn a_share_lookup_outage_is_not_a_missing_share() {
        let ctx = share_ctx("photos", "alice").await;
        seed_legacy_object(&ctx, "photos", "a.png", b"bytes", "image/png", "alice").await;
        seed_share(&ctx, &[]).await;
        let failing = FailingDbOpContext::new(ctx, vec![("database.list", repo::shares::TABLE)]);

        assert!(
            output_is_error(direct_access(&failing, OPAQUE_TOKEN).await, "Internal").await,
            "an outage on the shares table must be a 500, not `Share not found`"
        );
    }

    /// A request that serves nothing must not spend one of a capped share's
    /// accesses.
    ///
    /// The share below allows exactly one access and its file cannot be looked up.
    /// Once it can, that one access must still be available, and the share is
    /// still there: an outage is not a missing file.
    #[tokio::test]
    async fn a_request_that_serves_nothing_does_not_spend_an_access() {
        let ctx = share_ctx("photos", "alice").await;
        let stored: &[u8] = b"the-bytes";
        seed_legacy_object(&ctx, "photos", "a.png", stored, "image/png", "alice").await;
        let id = seed_share(&ctx, &[("max_access_count", json!(1))]).await;

        let outage =
            FailingDbOpContext::new(ctx.clone(), vec![("database.get", repo::objects::TABLE)]);
        let out = direct_access(&outage, OPAQUE_TOKEN).await;
        assert!(output_is_error(out, "Internal").await);
        assert_eq!(
            repo::shares::find_by_id(&ctx, &id)
                .await
                .expect("share row")
                .access_count,
            0,
            "nothing was served, so no access was spent"
        );

        let body = served_bytes(direct_access(&ctx, OPAQUE_TOKEN).await).await;
        assert_eq!(
            body, stored,
            "the one permitted access must still be available"
        );
    }

    /// A share that is already at its cap is refused without reading the
    /// object.
    ///
    /// The CAS UPDATE is still what decides a contended cap, but a finished
    /// share must not cost a storage read per request for the rest of its
    /// life. The object here does not exist: a handler that fetched first
    /// would answer `NotFound`, and the cap answer is the true one.
    #[tokio::test]
    async fn a_finished_share_is_refused_before_the_object_is_read() {
        let ctx = share_ctx("photos", "alice").await;
        seed_share(
            &ctx,
            &[("max_access_count", json!(1)), ("access_count", json!(1))],
        )
        .await;

        assert!(
            output_is_error(direct_access(&ctx, OPAQUE_TOKEN).await, "PermissionDenied").await,
            "a share at its cap must be refused as capped, without paying for a storage read"
        );
    }

    /// An access that cannot be recorded is not served.
    ///
    /// The increment IS the cap check — it is the statement that refuses the
    /// access past `max_access_count` — so serving when it fails serves past
    /// the cap, and does it silently.
    #[tokio::test]
    async fn an_access_that_cannot_be_recorded_is_not_served() {
        let ctx = share_ctx("photos", "alice").await;
        seed_legacy_object(
            &ctx,
            "photos",
            "a.png",
            b"paid-for-bytes",
            "image/png",
            "alice",
        )
        .await;
        seed_share(&ctx, &[("max_access_count", json!(1))]).await;
        let failing = FailingDbOpContext::new(
            ctx,
            vec![("database.increment_field_where", repo::shares::TABLE)],
        );

        assert!(
            output_is_error(direct_access(&failing, OPAQUE_TOKEN).await, "Internal").await,
            "an unrecordable access must refuse the download, not serve past the cap"
        );
    }

    /// A share link serves the object the key holds NOW: its bytes are
    /// resolved through the object's row, so after a replacement the link
    /// serves the replacement — never the blob the replacement superseded,
    /// which is deleted.
    #[tokio::test]
    async fn a_share_link_serves_the_bytes_the_objects_row_names() {
        let storage = Arc::new(crate::test_support::InMemoryStorageService::new());
        let ctx = share_ctx_over("photos", "alice", storage.clone()).await;
        seed_legacy_object(&ctx, "photos", "a.png", b"first", "image/png", "alice").await;
        seed_share(&ctx, &[]).await;
        assert_eq!(
            served_bytes(direct_access(&ctx, OPAQUE_TOKEN).await).await,
            b"first"
        );

        let replaced = crate::blocks::files::storage::handle_upload_object(
            &ctx,
            &upload_msg("photos", "a.png", "image/png", "alice"),
            wafer_run::InputStream::from_bytes(b"second".to_vec()),
        )
        .await;
        assert_eq!(crate::test_support::output_http_status(replaced).await, 200);

        assert_eq!(
            served_bytes(direct_access(&ctx, OPAQUE_TOKEN).await).await,
            b"second",
            "the link serves the object's current bytes"
        );
        assert!(
            wafer_core::clients::storage::get(&ctx, "photos", "a.png")
                .await
                .is_err(),
            "the superseded blob at the object key is deleted"
        );
    }

    /// `POST /b/cloudstorage/shares` for `photos/a.png`: the link's token.
    async fn share_a_png(ctx: &dyn Context) -> String {
        let out = crate::blocks::files::cloud::handle_create_share(
            ctx,
            &routed(auth_msg("create", "/b/cloudstorage/shares", "alice")),
            wafer_run::InputStream::from_bytes(
                json!({"bucket": "photos", "key": "a.png"})
                    .to_string()
                    .into_bytes(),
            ),
        )
        .await;
        output_json(out).await["token"]
            .as_str()
            .expect("a token")
            .to_string()
    }

    async fn upload_a_png(ctx: &dyn Context, bytes: &[u8]) {
        let out = crate::blocks::files::storage::handle_upload_object(
            ctx,
            &upload_msg("photos", "a.png", "image/png", "alice"),
            wafer_run::InputStream::from_bytes(bytes.to_vec()),
        )
        .await;
        assert_eq!(crate::test_support::output_http_status(out).await, 200);
    }

    async fn delete_a_png(ctx: &dyn Context) {
        let path = "/b/storage/api/buckets/photos/objects/a.png";
        let out = crate::blocks::files::storage::handle_delete_object(
            ctx,
            &routed(auth_msg("delete", path, "alice")),
        )
        .await;
        assert_eq!(output_json(out).await["deleted"], json!(true));
    }

    /// Deleting a file ends its links for good: they are gone from the table,
    /// and a file uploaded under the same name later is not what they open.
    #[tokio::test]
    async fn a_deleted_files_link_never_opens_the_next_file_of_that_name() {
        let ctx = share_ctx("photos", "alice").await;
        upload_a_png(&ctx, b"shared on purpose").await;
        let token = share_a_png(&ctx).await;
        assert_eq!(
            served_bytes(direct_access(&ctx, &token).await).await,
            b"shared on purpose"
        );

        delete_a_png(&ctx).await;
        assert_eq!(browser_page(&ctx, &token).await.0, 404);
        assert_eq!(repo::shares::count_all(&ctx).await.expect("count"), 0);

        upload_a_png(&ctx, b"never shared").await;
        assert!(
            output_is_error(direct_access(&ctx, &token).await, "NotFound").await,
            "the old link must not open a file nobody shared"
        );
    }

    /// The binding alone keeps an old link off the next file of that name:
    /// here the share outlives its file, as it does when its clean-up fails.
    #[tokio::test]
    async fn a_share_that_outlived_its_file_never_opens_the_next_file_of_that_name() {
        let ctx = share_ctx("photos", "alice").await;
        upload_a_png(&ctx, b"shared on purpose").await;
        let token = share_a_png(&ctx).await;
        let clean_up_fails =
            FailingDbOpContext::new(ctx.clone(), vec![("database.batch", repo::shares::TABLE)]);
        delete_a_png(&clean_up_fails).await;
        assert_eq!(repo::shares::count_all(&ctx).await.expect("count"), 1);

        upload_a_png(&ctx, b"never shared").await;

        assert!(output_is_error(direct_access(&ctx, &token).await, "NotFound").await);
        let (status, body) = browser_page(&ctx, &token).await;
        assert_eq!(status, 404);
        assert!(body.contains("no longer available"), "{body}");
        // Refusing changed nothing: the share is left for its owner to remove.
        let share = repo::shares::find_by_token(&ctx, &token)
            .await
            .expect("the share");
        assert_eq!(share.access_count, 0);
    }

    /// Bytes that cannot be read are not a file that is gone — storage may be
    /// unmounted, or an upload's bytes still on their way. The link says it
    /// cannot serve the file right now, nothing is written, and it works again
    /// once the bytes are back.
    #[tokio::test]
    async fn a_file_whose_bytes_are_missing_keeps_its_link() {
        let storage = Arc::new(crate::test_support::InMemoryStorageService::new());
        let ctx = share_ctx_over("photos", "alice", storage).await;
        upload_a_png(&ctx, b"the bytes").await;
        let token = share_a_png(&ctx).await;
        let blob_key = repo::objects::find_stored(&ctx, "photos", "a.png")
            .await
            .expect("lookup")
            .expect("the object")
            .blob_key();
        store::delete(&ctx, "photos", &blob_key)
            .await
            .expect("take the bytes away");

        assert!(output_is_error(direct_access(&ctx, &token).await, "Unavailable").await);
        let (status, body) = browser_page(&ctx, &token).await;
        assert_eq!(status, 503);
        assert!(body.contains("can't be served right now"), "{body}");
        assert!(!body.contains("no longer available"), "{body}");
        let share = repo::shares::find_by_token(&ctx, &token)
            .await
            .expect("the share is kept");
        assert_eq!(share.access_count, 0, "nothing was served");

        store::put(&ctx, "photos", &blob_key, b"the bytes", "image/png")
            .await
            .expect("the bytes are back");
        assert_eq!(
            served_bytes(direct_access(&ctx, &token).await).await,
            b"the bytes"
        );
    }

    /// Replacing a file is not deleting it: its link serves the new version.
    #[tokio::test]
    async fn a_replaced_files_link_serves_the_new_version() {
        let ctx = share_ctx("photos", "alice").await;
        upload_a_png(&ctx, b"version one").await;
        let token = share_a_png(&ctx).await;
        upload_a_png(&ctx, b"version two").await;
        assert_eq!(
            served_bytes(direct_access(&ctx, &token).await).await,
            b"version two"
        );
    }

    /// A file deleted — and its name taken again — while a link to it is being
    /// made leaves a link that opens nothing: it names the file that was there
    /// when it was asked for.
    #[tokio::test]
    async fn a_link_to_a_file_deleted_while_it_was_made_opens_nothing() {
        for name_taken_again in [false, true] {
            let ctx = share_ctx("photos", "alice").await;
            upload_a_png(&ctx, b"going").await;
            let meanwhile = ctx.clone();
            let racing = AfterDbOpContext::new(
                ctx.clone(),
                "database.list",
                repo::objects::TABLE,
                async move {
                    delete_a_png(&meanwhile).await;
                    if name_taken_again {
                        upload_a_png(&meanwhile, b"another file").await;
                    }
                },
            );

            let token = share_a_png(&racing).await;

            assert!(racing.fired(), "the point in the handler was reached");
            assert!(output_is_error(direct_access(&ctx, &token).await, "NotFound").await);
        }
    }

    /// A replacement that settles while a link is being opened deletes the
    /// blob the link had just resolved. The file is not gone, so the link
    /// serves the new version and stays.
    #[tokio::test]
    async fn a_file_replaced_while_its_link_is_opened_is_served_not_ended() {
        let ctx = share_ctx("photos", "alice").await;
        upload_a_png(&ctx, b"version one").await;
        let token = share_a_png(&ctx).await;
        let meanwhile = ctx.clone();
        let racing = AfterDbOpContext::new(
            ctx.clone(),
            "database.get",
            repo::objects::TABLE,
            async move { upload_a_png(&meanwhile, b"version two").await },
        );

        let body = served_bytes(direct_access(&racing, &token).await).await;

        assert!(racing.fired(), "the point in the handler was reached");
        assert_eq!(body, b"version two");
        assert_eq!(repo::shares::count_all(&ctx).await.expect("count"), 1);
    }
}
