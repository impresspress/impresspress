//! Content that is stored under its own hash, and reading it back.
//!
//! Whoever keeps files under their SHA-256, or a list with the hash of every
//! file, can always compare what a store answers with what was asked for, and
//! a read here always does: it answers that content or an error, never
//! something else.
//!
//! [`put`], [`get`] and [`delete`] are for a folder in which the hash is the
//! name. The folder is relative to the namespace of the calling block.
//! [`read`] and [`read_direct`] are for content that has another name.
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
use wafer_block::hash::sha256_hex;
use wafer_core::{
    clients::storage,
    interfaces::storage::{handler::storage_error_to_wafer, service::StorageService},
};
use wafer_run::{context::Context, ErrorCode, WaferError};

/// Content type content is stored under. The *file's* content type is a
/// property of the path that names the content, not of the content: the same
/// bytes can be reachable as `site/a.txt` and `blocks/x/README`, so it is
/// derived from the path and never recorded here.
const CONTENT_TYPE: &str = "application/octet-stream";

/// What a [`put`] did with the bytes it was given.
///
/// The caller needs to know: an account of how many bytes are stored may only
/// grow when the store actually grew, and a `Deduplicated` write costs the
/// store nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// The bytes were not in the store and were written.
    New,
    /// The bytes were already stored under this hash; nothing was written.
    Deduplicated,
    /// Something else was stored under this hash, and the bytes were written
    /// over it. The store holds as many objects as before; how many bytes
    /// more or less is not said.
    Repaired,
}

/// Store `bytes`, which hash to `sha256`, in `folder`, unless they are stored
/// there already.
///
/// `sha256` must be the hash of `bytes`: anything else would file the content
/// under a name that is not its own, and no read would ever answer it.
/// `max_bytes` is what [`get`] is given for this folder, and `bytes` are no
/// more than that.
///
/// Stored already means that these bytes read back ([`get`]), which is the
/// common case: a page saved twice, or two paths holding the same asset. So
/// saving a file again puts content right that no longer is what it should
/// be. The content is read for that and not only measured, because a size says
/// nothing about other bytes of the same number, and the read is one of a
/// single file, made only when there is an object of that name.
pub async fn put(
    ctx: &dyn Context,
    folder: &str,
    sha256: &str,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<Stored, WaferError> {
    debug_assert_eq!(
        sha256,
        sha256_hex(bytes),
        "the name must be the content's hash"
    );
    debug_assert!(bytes.len() <= max_bytes, "more than is ever read back");
    let stored = match get(ctx, folder, sha256, max_bytes).await {
        Ok(_) => return Ok(Stored::Deduplicated),
        Err(e) if e.code == ErrorCode::NotFound => Stored::New,
        Err(e) if e.code == ErrorCode::DataLoss => Stored::Repaired,
        Err(e) => return Err(e),
    };
    overwrite(ctx, folder, sha256, bytes).await?;
    Ok(stored)
}

/// [`put`] that does not ask what is there and always writes.
///
/// A store can go on showing for a while what was deleted. [`put`] takes that
/// for stored and writes nothing. Whoever deletes content and may be given it
/// again soon writes it with this.
pub async fn overwrite(
    ctx: &dyn Context,
    folder: &str,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), WaferError> {
    storage::put(ctx, folder, sha256, bytes, CONTENT_TYPE).await
}

/// The content named `sha256` in `folder`, checked against that name
/// ([`read`]).
pub async fn get(
    ctx: &dyn Context,
    folder: &str,
    sha256: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, WaferError> {
    read(ctx, folder, sha256, sha256, max_bytes).await
}

/// Remove the content named `sha256` from `folder`. That there is none is no
/// error.
pub async fn delete(ctx: &dyn Context, folder: &str, sha256: &str) -> Result<(), WaferError> {
    match storage::delete(ctx, folder, sha256).await {
        // Already gone is the outcome the caller asked for.
        Err(e) if e.code == ErrorCode::NotFound => Ok(()),
        other => other,
    }
}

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
/// it.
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
pub async fn at_most(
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
pub fn unless_lost<T>(read: Result<T, WaferError>) -> Result<Option<T>, WaferError> {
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
    use crate::test_support::{InMemoryStorageService, TestContext};

    const CONTENT: &[u8] = b"hello";

    /// A block that keeps files, and an empty store. The block is none of the
    /// built-in ones, so a build without any of them has this fixture too.
    async fn keeping_files() -> TestContext {
        TestContext::new()
            .await
            .with_storage_added()
            .running_as("test/files")
    }

    /// Each folder is a store of its own, and what is damaged in it is put
    /// right by storing the content again.
    #[tokio::test]
    async fn content_is_kept_under_its_hash_in_the_folder_it_is_given() {
        let ctx = keeping_files().await;
        let sha = sha256_hex(CONTENT);
        let store = || put(&ctx, "one", &sha, CONTENT, CONTENT.len());
        assert_eq!(store().await.expect("store"), Stored::New);
        assert_eq!(store().await.expect("again"), Stored::Deduplicated);
        let elsewhere = get(&ctx, "two", &sha, CONTENT.len()).await;
        assert_eq!(elsewhere.expect_err("not there").code, ErrorCode::NotFound);

        storage::put(&ctx, "one", &sha, b"help!", CONTENT_TYPE)
            .await
            .expect("damage it");
        assert_eq!(store().await.expect("repair"), Stored::Repaired);
        let read = get(&ctx, "one", &sha, CONTENT.len()).await;
        assert_eq!(read.expect("read"), CONTENT);

        delete(&ctx, "one", &sha).await.expect("delete");
        delete(&ctx, "one", &sha).await.expect("nothing to delete");
        assert_eq!(store().await.expect("anew"), Stored::New);
    }

    /// A store with `stored` where [`CONTENT`] should be.
    async fn holding(stored: &[u8]) -> TestContext {
        let ctx = keeping_files().await;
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

        let nothing = keeping_files().await;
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
