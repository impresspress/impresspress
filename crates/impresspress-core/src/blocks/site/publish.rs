//! Publishing over HTTP: what is online, what a new version would change, its
//! files, and the change itself, forward ([`publish`]) or back ([`undo`]).
//!
//! The page sends the list of files to [`check`], then the content of those
//! that are missing ([`put_file`]), then the list again to [`publish`]. Each
//! step can be asked again when its answer got lost.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;
use wafer_block::wire::storage::STORAGE_FULL;
use wafer_run::{context::Context, ErrorCode, InputStream, Message, OutputStream, WaferError};

use super::{
    config::{self, is_sha256},
    messages,
    owner::{json_body, refused},
    store,
    versions::{self, FileEntry, NotPublished, Version},
    SiteShared,
};
use crate::{
    http::{ok_json, ResponseBuilder},
    pages_site::Limits,
    util::{at_most, sha256_hex},
};

#[derive(Serialize)]
struct Online {
    live: Option<Version>,
    /// What *Undo* brings back, as far as damage is known.
    undo_to: Option<Earlier>,
    limits: Limits,
    /// How many messages the owner has not seen yet.
    new_messages: i64,
}

#[derive(Serialize)]
struct Earlier {
    number: i64,
    published_at: String,
    /// The new version that *Undo* makes has this `back_to` too, and no other
    /// version after the live one has it.
    back_to: i64,
}

impl From<Version> for Earlier {
    fn from(version: Version) -> Self {
        Self {
            number: version.number,
            published_at: version.published_at,
            back_to: version.back_to,
        }
    }
}

/// `GET /b/site/api/versions`.
pub(super) async fn online(ctx: &dyn Context, msg: &Message) -> Result<OutputStream, WaferError> {
    let live = versions::live(ctx).await?;
    let earlier = match &live {
        Some(live) => versions::earlier(ctx, live).await?,
        None => Vec::new(),
    };
    let undo_to = earlier.into_iter().flatten().next().map(Earlier::from);
    Ok(ok_json(&Online {
        live,
        undo_to,
        limits: config::limits(ctx).await?,
        new_messages: messages::count_new(ctx, msg).await?,
    }))
}

#[derive(Deserialize)]
struct Files {
    files: Vec<FileEntry>,
}

/// What publishing a list of files would do.
#[derive(Default, Serialize)]
struct Check {
    /// The number of the version that is online, 0 for none.
    live: i64,
    /// Paths, as the next two.
    added: Vec<String>,
    changed: Vec<String>,
    removed: Vec<String>,
    /// The files to send, by SHA-256. None when something is refused.
    missing: Vec<String>,
    /// A sentence for each rule that is broken.
    refused: Vec<String>,
}

/// `POST /b/site/api/check`.
pub(super) async fn check(
    ctx: &dyn Context,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let mut files = match json_body::<Files>(msg, input).await {
        Ok(sent) if have_fingerprints(&sent.files) => sent.files,
        Ok(_) => return Ok(refused(400, "not_understood")),
        Err(refused) => return Ok(refused),
    };
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let live = versions::live(ctx).await?;
    let mut check = Check {
        live: live.as_ref().map_or(0, |live| live.number),
        ..Check::default()
    };
    let online = live.as_ref().map_or(&[][..], |live| &live.files);
    let (old, new) = (by_path(online), by_path(&files));
    for (path, sha256) in &new {
        match old.get(path) {
            None => check.added.push(path.to_string()),
            Some(old) if old != sha256 => check.changed.push(path.to_string()),
            Some(_) => {}
        }
    }
    let removed = old.keys().filter(|path| !new.contains_key(*path));
    check.removed = removed.map(ToString::to_string).collect();
    match versions::can_be_live(ctx, live.as_ref(), &files).await? {
        Err(NotPublished::Refused(why)) => check.refused = why,
        Err(NotPublished::Missing(files)) => check.missing = files,
        _ => {}
    }
    Ok(ok_json(&check))
}

/// The SHA-256 of each of `files`.
fn by_path(files: &[FileEntry]) -> BTreeMap<&str, &str> {
    let files = files.iter();
    files.map(|file| (&*file.path, &*file.sha256)).collect()
}

/// Whether each of `files` is named by a SHA-256.
fn have_fingerprints(files: &[FileEntry]) -> bool {
    files.iter().all(|file| is_sha256(&file.sha256))
}

/// `PUT /b/site/api/files/{sha256}`: the content, as the body.
pub(super) async fn put_file(
    ctx: &dyn Context,
    shared: &SiteShared,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let limits = config::limits(ctx).await?;
    let site = usize::try_from(limits.max_site_bytes).unwrap_or(usize::MAX);
    let most = limits.max_file_bytes.min(site);
    let declared = msg.header("content-length").parse().unwrap_or(0);
    let bytes = match at_most(most, declared, input).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(refused(413, "too_large")),
        // It did not arrive whole.
        Err(e) => return Ok(OutputStream::error(e)),
    };
    let sha256 = msg.var("sha256");
    if sha256_hex(&bytes) != sha256 {
        return Ok(refused(400, "other_content"));
    }
    match store::put(ctx, shared, sha256, &bytes).await {
        Ok(()) => Ok(ResponseBuilder::new().status(204).empty()),
        // The store is full, or the site has kept as much as it may.
        Err(e)
            if e.detail_code() == Some(STORAGE_FULL) || e.code == ErrorCode::ResourceExhausted =>
        {
            tracing::warn!(error = %e, "site: a file was not taken");
            Ok(refused(507, "no_room"))
        }
        Err(e) => Err(e),
    }
}

/// `GET /b/site/api/files/{sha256}`: the content of a file that a kept version
/// names, to look at and not to open as a page.
pub(super) async fn get_file(ctx: &dyn Context, msg: &Message) -> Result<OutputStream, WaferError> {
    let sha256 = msg.var("sha256");
    if !versions::named_files(ctx).await?.files.contains(sha256) {
        return Ok(refused(404, "no_file"));
    }
    Ok(match store::get(ctx, sha256).await {
        Ok(bytes) => ResponseBuilder::new().body(bytes, "application/octet-stream"),
        Err(e) => {
            tracing::error!(sha256, error = %e, "site: a file of a version was not read");
            refused(503, "unreadable")
        }
    })
}

#[derive(Deserialize)]
struct NewVersion {
    /// The version that `files` were made from, 0 for none.
    base: i64,
    files: Vec<FileEntry>,
}

/// `POST /b/site/api/versions`.
pub(super) async fn publish(
    ctx: &dyn Context,
    shared: &SiteShared,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let sent = match json_body::<NewVersion>(msg, input).await {
        Ok(sent) if have_fingerprints(&sent.files) => sent,
        Ok(_) => return Ok(refused(400, "not_understood")),
        Err(refused) => return Ok(refused),
    };
    let published = versions::publish(ctx, shared, sent.base, sent.files).await?;
    Ok(published.map_or_else(not_published, created))
}

#[derive(Deserialize)]
struct Undo {
    /// The version that is undone: the live one, as the page shows it.
    base: i64,
    /// The version that comes back, as the page shows it.
    to: i64,
}

/// `POST /b/site/api/undo`.
pub(super) async fn undo(
    ctx: &dyn Context,
    shared: &SiteShared,
    msg: &Message,
    input: InputStream,
) -> Result<OutputStream, WaferError> {
    let sent = match json_body::<Undo>(msg, input).await {
        Ok(sent) => sent,
        Err(refused) => return Ok(refused),
    };
    let undone = versions::undo(ctx, shared, sent.base, sent.to).await?;
    Ok(undone.map_or_else(not_published, created))
}

fn created(version: Version) -> OutputStream {
    ResponseBuilder::new().status(201).json(&version)
}

fn not_published(why: NotPublished) -> OutputStream {
    let (status, answer) = match why {
        NotPublished::AlreadyLive(live) => return ok_json(&live),
        NotPublished::Outdated { live } => (409, json!({ "error": "outdated", "live": live })),
        NotPublished::Missing(files) => (409, json!({ "error": "missing", "files": files })),
        NotPublished::Refused(why) => (400, json!({ "error": "refused", "refused": why })),
        NotPublished::NothingToUndo => return refused(409, "nothing_to_undo"),
        NotPublished::AnotherVersion(found) => {
            let undo_to = Earlier::from(found);
            (
                409,
                json!({ "error": "another_version", "undo_to": undo_to }),
            )
        }
        // The page has none of their files to send. The site stays as it is.
        NotPublished::Damaged => return refused(409, "damaged"),
    };
    ResponseBuilder::new().status(status).json(&answer)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use serde_json::Value;
    use wafer_block::http_codec::{build_http_message, collect_http_response};
    use wafer_run::Block as _;

    use super::*;
    use crate::{
        blocks::site::{keys, sessions, SiteBlock},
        test_support::{AfterDbOpContext, CountingDbContext, TestContext},
    };

    /// A site, and the cookie of its owner.
    #[derive(Clone)]
    struct Site {
        ctx: TestContext,
        block: Arc<SiteBlock>,
        cookie: String,
    }

    /// Method, address below `/b/site/api/`, and body.
    type Request = (&'static str, String, Vec<u8>);
    type Answer = (u16, Value);

    fn send(content: &str) -> Request {
        let address = format!("files/{}", sha256_hex(content.as_bytes()));
        ("PUT", address, content.into())
    }

    /// A site whose pages have these contents.
    fn list(contents: &[String]) -> Value {
        let pages = contents.iter().enumerate();
        pages
            .map(|(n, content)| {
                let sha256 = sha256_hex(content.as_bytes());
                json!({ "path": format!("{n}.html"), "sha256": sha256, "size": content.len() })
            })
            .collect()
    }

    fn publication(base: i64, contents: &[String]) -> Request {
        let body = json!({ "base": base, "files": list(contents) });
        ("POST", "versions".into(), body.to_string().into())
    }

    fn undo(base: i64, to: i64) -> Request {
        let body = json!({ "base": base, "to": to }).to_string();
        ("POST", "undo".into(), body.into())
    }

    impl Site {
        async fn new() -> Self {
            let ctx = TestContext::with_site().await;
            let key = format!("site_{:032}", 1);
            let code = format!("code_{:032}", 1);
            let mut with_code = ctx.clone();
            with_code.set_config(config::CODE_FINGERPRINT_KEY, &sha256_hex(code.as_bytes()));
            let code = keys::Authority::Code(code);
            let set = keys::set_key(&with_code, code, &key).await;
            let number = set.expect("the database works").expect("a good code");
            let token = sessions::begin(&ctx, number).await.expect("sign in");
            Self {
                ctx,
                block: Arc::new(SiteBlock::new()),
                cookie: format!("impresspress_site={token}"),
            }
        }

        async fn ask_as(
            &self,
            ctx: &dyn Context,
            method: &str,
            address: &str,
            body: InputStream,
        ) -> Answer {
            let headers = [
                ("Host", "bakery.example"),
                ("Origin", "https://bakery.example"),
                ("Sec-Fetch-Site", "same-origin"),
                ("Content-Type", "application/json"),
                ("Cookie", self.cookie.as_str()),
            ];
            let address = format!("/b/site/api/{address}");
            let msg = build_http_message(method, &address, "", "127.0.0.1", headers);
            let answer = self.block.handle(ctx, msg, body).await;
            let answer = collect_http_response(answer).await;
            let body = serde_json::from_slice(&answer.body).unwrap_or_default();
            (answer.status, body)
        }

        async fn ask(&self, ctx: &dyn Context, (method, address, body): Request) -> Answer {
            self.ask_as(ctx, method, &address, InputStream::from_bytes(body))
                .await
        }

        async fn send_all(&self, contents: &[String]) {
            for content in contents {
                assert_eq!(self.ask(&self.ctx, send(content)).await.0, 204);
            }
        }

        /// The answers to two requests, the second of which comes when the
        /// first has the lock: it has read the versions `reads` times, the last
        /// time to see which one is live, and has done nothing yet.
        async fn at_once(&self, first: Request, second: Request, reads: usize) -> [Answer; 2] {
            let waiting = Arc::new(Mutex::new(None));
            let (other, is_waiting) = (self.clone(), waiting.clone());
            let table = versions::TABLE;
            let meanwhile =
                AfterDbOpContext::new(self.ctx.clone(), "database.list", table, async move {
                    let ctx = other.ctx.clone();
                    let ctx =
                        AfterDbOpContext::new(ctx, "database.list", sessions::TABLE, async {});
                    let on_its_way = ctx.clone();
                    let second = tokio::spawn(async move { other.ask(&ctx, second).await });
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    assert!(on_its_way.fired(), "the second is on its way");
                    assert!(!second.is_finished(), "and waits for the first");
                    *is_waiting.lock().unwrap() = Some(second);
                })
                .skipping(reads - 1);
            let first = self.ask(&meanwhile, first).await;
            let second = waiting.lock().unwrap().take().expect("it was sent");
            [first, second.await.expect("it is answered")]
        }

        /// Three versions of one page each: one, two and three.
        async fn publish_three(&self) {
            for (base, content) in [(0, "one"), (1, "two"), (2, "three")] {
                self.send_all(&page(content)).await;
                let published = self.ask(&self.ctx, publication(base, &page(content)));
                assert_eq!(published.await.0, 201);
            }
        }

        async fn live(&self) -> Version {
            let live = versions::live(&self.ctx).await.expect("read it");
            live.expect("there is one")
        }
    }

    fn page(content: &str) -> Vec<String> {
        vec![content.to_string()]
    }

    #[tokio::test]
    async fn of_two_browsers_that_publish_at_once_one_does() {
        let site = Site::new().await;
        let (one, other) = (page("one"), page("other"));
        site.send_all(&[&one[..], &other].concat()).await;
        let answers = site
            .at_once(publication(0, &one), publication(0, &other), 1)
            .await;
        let live = json!(site.live().await);
        assert_eq!(live["files"], list(&one));
        let outdated = json!({ "error": "outdated", "live": live });
        assert_eq!(answers, [(201, live), (409, outdated)]);
    }

    /// The connection broke and the page asks again, while the first request
    /// is still at work.
    #[tokio::test]
    async fn a_publication_asked_for_again_meanwhile_is_one_version() {
        let site = Site::new().await;
        site.send_all(&page("one")).await;
        let request = publication(0, &page("one"));
        let answers = site.at_once(request.clone(), request, 1).await;
        let live = json!(site.live().await);
        assert_eq!(live["number"], 1);
        assert_eq!(answers, [(201, live.clone()), (200, live)]);
    }

    #[tokio::test]
    async fn undo_pressed_twice_at_once_undoes_once() {
        let site = Site::new().await;
        site.publish_three().await;
        let answers = site.at_once(undo(3, 2), undo(3, 2), 3).await;
        let live = json!(site.live().await);
        assert_eq!(live["files"], list(&page("two")));
        let outdated = json!({ "error": "outdated", "live": live });
        assert_eq!(answers, [(201, live), (409, outdated)]);
    }

    /// Both files do not fit beside each other among those no version names,
    /// and an upload makes room there.
    #[tokio::test]
    async fn an_upload_during_a_publication_takes_none_of_its_files() {
        let mut site = Site::new().await;
        site.ctx.set_config(config::MAX_SITE_MB_KEY, "1");
        site.ctx.set_config(config::MAX_FILE_KB_KEY, "1024");
        let published = page(&"a".repeat(600 * 1024));
        let sent = "b".repeat(600 * 1024);
        site.send_all(&published).await;
        let answers = site
            .at_once(publication(0, &published), send(&sent), 1)
            .await;
        assert_eq!(answers.map(|(status, _)| status), [201, 204]);
        for content in [&published[0], &sent] {
            let read = store::get(&site.ctx, &sha256_hex(content.as_bytes())).await;
            assert!(read.is_ok_and(|read| read == content.as_bytes()));
        }
    }

    /// The rest of a body that is too large is not read, whether or not the
    /// request says how large it is.
    #[tokio::test]
    async fn a_body_that_is_too_large_is_not_read_to_its_end() {
        const CHUNK: usize = 64 * 1024;
        let site = Site::new().await;
        let read = Arc::new(Mutex::new(0));
        let counted = read.clone();
        let endless = futures::stream::repeat_with(move || {
            *counted.lock().unwrap() += CHUNK;
            Ok(vec![b'x'; CHUNK])
        });
        let body = InputStream::from_stream(futures::StreamExt::take(endless, 1000));
        let (_, address, _) = send("x");
        let answer = site.ask_as(&site.ctx, "PUT", &address, body).await;
        assert_eq!(answer, (413, json!({ "error": "too_large" })));
        let most = Limits::STANDARD.max_file_bytes;
        assert_eq!(*read.lock().unwrap(), most + CHUNK);
    }

    /// A body that breaks off is no file, whatever came before.
    #[tokio::test]
    async fn a_body_that_breaks_off_is_not_stored() {
        let site = Site::new().await;
        let broken = WaferError::new(ErrorCode::Unavailable, "the connection broke");
        let body = futures::stream::iter([Ok(b"a page".to_vec()), Err(broken)]);
        let (_, address, _) = send("a page");
        let body = InputStream::from_stream(body);
        let (status, _) = site.ask_as(&site.ctx, "PUT", &address, body).await;
        assert_eq!(status, 503);
        let read = store::get(&site.ctx, &sha256_hex(b"a page")).await;
        assert_eq!(read.expect_err("no file").code, ErrorCode::NotFound);
    }

    /// Every call is a query, and none is made for each file.
    #[tokio::test]
    async fn a_site_of_a_hundred_files_takes_as_many_queries_as_one_of_one() {
        for count in [1, 100] {
            let site = Site::new().await;
            let contents: Vec<_> = (0..count).map(|n| format!("page {n}")).collect();
            site.send_all(&contents[1..]).await;
            let queries = async |request: Request, status: u16| {
                let ctx = CountingDbContext::new(site.ctx.clone());
                assert_eq!(site.ask(&ctx, request).await.0, status);
                ctx.calls()
            };
            let files = json!({ "files": list(&contents) }).to_string();
            let check = queries(("POST", "check".into(), files.into()), 200).await;
            let upload = queries(send(&contents[0]), 204).await;
            let publish = queries(publication(0, &contents), 201).await;
            assert_eq!([check, upload, publish], [5, 5, 9], "{count} files");

            // The undo reads each of them again.
            site.send_all(&page("two")).await;
            assert_eq!(queries(publication(1, &page("two")), 201).await, publish);
            let online = queries(("GET", "versions".into(), vec![]), 200).await;
            let undo = queries(undo(2, 1), 201).await;
            assert_eq!([online, undo], [5, 13], "{count} files");
        }
    }
}
