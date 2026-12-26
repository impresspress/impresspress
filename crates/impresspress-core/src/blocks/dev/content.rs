//! Reading back what was stored under the hash of its content.
//!
//! [`super::blobs`] and [`super::artifacts`] file everything under its
//! SHA-256, and a generation's manifest has the hash of every file it
//! publishes. So what a store answers can always be compared with what was
//! asked for, and a read here always does: it answers that content or an
//! error, never something else.
//!
//! The error's code says which of three things is true:
//!
//! * [`ErrorCode::NotFound`]: nothing is stored there.
//! * [`ErrorCode::DataLoss`]: something is, and it is not that content. No
//!   storage backend answers this code, so it means nothing else.
//! * Any other: the read itself failed. That says nothing about what is
//!   stored, and the next one may succeed.
//!
//! The first two are the same to whoever needs the content ([`is_lost`]), and
//! [`lost`] is the sentence they are told.

use std::sync::Arc;

use futures::{Stream, StreamExt};
use wafer_core::{
    clients::storage,
    interfaces::storage::{handler::storage_error_to_wafer, service::StorageService},
};
use wafer_run::{context::Context, ErrorCode, WaferError};

use super::blobs::sha256_hex;

/// The object at `folder`/`key`, if it is the content `sha256` names.
///
/// `max_bytes` is the most such content can have, and no more is read
/// ([`at_most`]).
pub async fn read(
    ctx: &dyn Context,
    folder: &str,
    key: &str,
    sha256: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, WaferError> {
    let body = storage::get_stream(ctx, folder, key).await?;
    check(body.info().size, body, sha256, max_bytes).await
}

/// [`read`] for a caller that holds the platform's `StorageService` rather
/// than a request [`Context`]; `folder` is spelled as the store itself knows
/// it. [`super::artifacts::get_direct`] says who that is.
pub async fn read_direct(
    storage: &Arc<dyn StorageService>,
    folder: &str,
    key: &str,
    sha256: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, WaferError> {
    let (body, info) = storage
        .get_streaming(folder, key)
        .await
        .map_err(storage_error_to_wafer)?;
    check(info.size, body.body_stream_or_error(), sha256, max_bytes).await
}

/// `body`, whole, if it is the content `sha256` names.
async fn check(
    size: i64,
    body: impl Stream<Item = Result<Vec<u8>, WaferError>>,
    sha256: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, WaferError> {
    match at_most(max_bytes, size, body).await? {
        Some(bytes) if sha256_hex(&bytes) == sha256 => Ok(bytes),
        _ => Err(WaferError::new(
            ErrorCode::DataLoss,
            format!("what is stored for {sha256} is not that content"),
        )),
    }
}

/// `body`, whole, or `None` when it has more than `max_bytes`.
///
/// `size` is what the store says it has. When that is too much already,
/// nothing is read: an object that went wrong while it was stored can be as
/// large as the memory of the program that stored it, and a start that looks
/// at a hundred of those must not read them all. A store that sends more than
/// it said is stopped there.
pub(super) async fn at_most(
    max_bytes: usize,
    size: i64,
    body: impl Stream<Item = Result<Vec<u8>, WaferError>>,
) -> Result<Option<Vec<u8>>, WaferError> {
    let size = usize::try_from(size).unwrap_or(0);
    if size > max_bytes {
        return Ok(None);
    }
    let mut body = std::pin::pin!(body);
    let mut bytes = Vec::with_capacity(size);
    while let Some(chunk) = body.next().await {
        bytes.extend_from_slice(&chunk?);
        if bytes.len() > max_bytes {
            return Ok(None);
        }
    }
    Ok(Some(bytes))
}

/// Whether a read that failed with `error` says that the content is not there
/// any more. When it does not, the read itself failed.
pub fn is_lost(error: &WaferError) -> bool {
    matches!(error.code, ErrorCode::DataLoss | ErrorCode::NotFound)
}

/// What `read` found, or `None` when what is stored there is lost. A read that
/// failed is still an error.
pub(super) fn unless_lost<T>(read: Result<T, WaferError>) -> Result<Option<T>, WaferError> {
    match read {
        Err(e) if is_lost(&e) => Ok(None),
        read => read.map(Some),
    }
}

/// The sentence for content that [`is_lost`], `None` for any other error.
///
/// `what` is the name its author knows it by (`site/index.html`, `block
/// site/hello`), never the hash.
pub fn lost(what: &str, error: &WaferError) -> Option<String> {
    match error.code {
        ErrorCode::DataLoss => Some(format!("the stored content of {what} is damaged")),
        ErrorCode::NotFound => Some(format!("the content of {what} is no longer stored")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        blocks::dev::test_support::FakeControl,
        test_support::{InMemoryStorageService, TestContext},
    };

    const CONTENT: &[u8] = b"hello";

    /// A store with `stored` where [`CONTENT`] should be.
    async fn holding(stored: &[u8]) -> TestContext {
        let ctx = TestContext::with_site_runtime(FakeControl::new()).await;
        storage::put(&ctx, "files", "k", stored, "text/plain")
            .await
            .expect("store");
        ctx
    }

    async fn read_content(ctx: &TestContext) -> Result<Vec<u8>, WaferError> {
        read(ctx, "files", "k", &sha256_hex(CONTENT), CONTENT.len()).await
    }

    #[tokio::test]
    async fn a_read_answers_the_content_it_was_asked_for() {
        assert_eq!(
            read_content(&holding(CONTENT).await).await.expect("read"),
            CONTENT
        );
        // Content of no length is content too.
        let empty = read(&holding(b"").await, "files", "k", &sha256_hex(b""), 0).await;
        assert_eq!(empty.expect("read"), b"");
    }

    /// Nothing there, something else there, and no answer are three things,
    /// and only the first two are about the content.
    #[tokio::test]
    async fn an_error_says_what_became_of_the_content() {
        for stored in [&b""[..], b"help!", b"hello, world"] {
            let error = read_content(&holding(stored).await)
                .await
                .expect_err("something else");
            assert_eq!(error.code, ErrorCode::DataLoss, "{stored:?}");
            assert!(is_lost(&error));
            assert_eq!(
                lost("site/a.css", &error).as_deref(),
                Some("the stored content of site/a.css is damaged")
            );
        }

        let nothing = TestContext::with_site_runtime(FakeControl::new()).await;
        let error = read_content(&nothing).await.expect_err("nothing there");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(is_lost(&error));
        assert_eq!(
            lost("site/a.css", &error).as_deref(),
            Some("the content of site/a.css is no longer stored")
        );

        for code in [
            ErrorCode::Internal,
            ErrorCode::Unavailable,
            ErrorCode::PermissionDenied,
        ] {
            let error = WaferError::new(code, "the store does not answer");
            assert!(!is_lost(&error));
            assert_eq!(lost("site/a.css", &error), None);
        }
    }

    /// A read past the storage block answers as one through it does: what the
    /// store says about its failure is for the log.
    #[tokio::test]
    async fn a_direct_read_that_fails_says_a_fixed_sentence() {
        let store = Arc::new(InMemoryStorageService::new());
        store.fail_next_read("read /srv/data/k: denied");
        let storage: Arc<dyn StorageService> = store;
        let error = read_direct(&storage, "files", "k", "", 0)
            .await
            .expect_err("a failed read");
        assert_eq!(
            error,
            WaferError::new(ErrorCode::Internal, "internal storage error")
        );
    }

    /// The size is asked first, so an object of any length costs no more than
    /// the few chunks a store has under way before it is asked to stop.
    #[tokio::test]
    async fn an_object_that_is_too_long_is_refused_unread() {
        let ctx = holding(&vec![b'h'; 32 * 1024 * 1024]).await;
        let before = ctx.storage_bytes_read();
        let error = read_content(&ctx).await.expect_err("too long");
        assert_eq!(error.code, ErrorCode::DataLoss);
        let read = ctx.storage_bytes_read() - before;
        assert!(read < 4 * 1024 * 1024, "{read} bytes of 32 MiB were read");
    }

    /// The size is only what the store says. One that sends more is not read
    /// to the end.
    #[tokio::test]
    async fn a_store_that_sends_more_than_it_said_is_stopped() {
        let sent = std::cell::Cell::new(0);
        let body = futures::stream::repeat_with(|| {
            sent.set(sent.get() + 1);
            Ok(b"hel".to_vec())
        });
        let error = check(5, body.take(100), &sha256_hex(CONTENT), CONTENT.len())
            .await
            .expect_err("too long");
        assert_eq!(error.code, ErrorCode::DataLoss);
        assert_eq!(sent.get(), 2, "chunks of 3 bytes were read for 5 bytes");
    }
}
