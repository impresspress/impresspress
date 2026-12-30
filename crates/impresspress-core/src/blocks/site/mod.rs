//! A site of pages that its owner publishes, version by version
//! (`impresspress/site`).
//!
//! A version is a list of files, and a file is kept under the SHA-256 of its
//! content. The version with the highest number is the live site, so one
//! inserted row publishes: whoever opens the site gets one version or the
//! other, and a publication that stops halfway leaves the site as it was.
//!
//! What a publication writes, in this order, each step after the one before:
//!
//! | Step | If it stops here |
//! |---|---|
//! | the file's row, not marked as stored | the old version is live |
//! | its content | the same |
//! | the mark that it is stored | the same, and it is not sent again |
//! | the row of the version ([`versions`]) | the new version is live, whole |
//! | what nobody needs any more goes ([`store::clean_up`]) | the next one repeats it |
//!
//! One process has the database and the store. Within it, one lock
//! ([`SiteShared`]) keeps an upload, a publication and a clean-up apart. Where
//! two overlap, as when a new one starts before the old one has ended, a file
//! is deleted only if nobody wanted it since it was judged.
//!
//! The owner has a page at `/b/site` ([`owner`]), which a key opens ([`keys`])
//! and below it the addresses for publishing ([`publish`]), for the messages of
//! the contact form ([`messages`]) and for the site as a zip ([`download`]).
//!
//! The block is in no build that does not ask for it (feature `block-site`),
//! and in no runtime that was not built through [`install`].

pub mod config;
mod download;
pub mod guard;
pub mod keys;
mod messages;
pub mod migrations;
mod owner;
mod page;
mod pages;
mod publish;
pub mod sessions;
pub mod store;
pub mod versions;

use std::sync::Arc;

use futures::lock::{Mutex, MutexGuard};
use wafer_block::meta::META_RESP_HEADER_PREFIX;
use wafer_run::{
    streams::output::{BufferedResponse, TerminalNotResponse},
    BlockCategory, BlockInfo, CollectionSchema, InstanceMode, LifecycleType, MetaEntry,
    OutputStream, WaferError,
};

use crate::{
    builder::ImpresspressBuilder,
    endpoint_match,
    flows::site_main,
    routing::{ExtraRoute, RouteAccess},
};

/// How many versions stay beside the live one: *Undo* works as often as this,
/// one after another, and an undo itself cannot be undone.
pub const EARLIER_VERSIONS: usize = 20;

/// The tables of the block.
pub const TABLES: [&str; 4] = [versions::TABLE, store::TABLE, keys::TABLE, sessions::TABLE];

/// What everything that writes to one site shares.
#[derive(Default)]
pub struct SiteShared {
    writing: Mutex<()>,
}

/// The lock of [`SiteShared`], held.
type Writing<'a> = MutexGuard<'a, ()>;

/// `answer`, whatever it is, with `headers` too.
async fn with_headers(answer: OutputStream, headers: &[(&str, &str)]) -> OutputStream {
    let headers = headers.iter().map(|(name, value)| MetaEntry {
        key: format!("{META_RESP_HEADER_PREFIX}{name}"),
        value: (*value).to_string(),
    });
    match answer.collect_buffered().await {
        Ok(BufferedResponse { body, mut meta })
        | Err(TerminalNotResponse::Halt(BufferedResponse { body, mut meta })) => {
            meta.extend(headers);
            OutputStream::respond_with_meta(body, meta)
        }
        Err(ended) => {
            let mut error = WaferError::from(ended);
            error.meta.extend(headers);
            OutputStream::error(error)
        }
    }
}

crate::impresspress_feature_block! {
    /// The site and its versions (`impresspress/site`).
    pub struct SiteBlock;
    fields: { shared: SiteShared },
    name: "impresspress/site",
    info: |_this| {
        BlockInfo::new(
            Self::BLOCK_NAME,
            "0.0.1",
            "http-handler@v1",
            "A site of pages, served from its published versions",
        )
        .instance_mode(InstanceMode::Singleton)
        .requires(vec![
            "wafer-run/database".into(),
            "wafer-run/storage".into(),
            "wafer-run/config".into(),
            // The pages hold its form, and the owner reads its messages.
            "impresspress/contact".into(),
        ])
        .collections(TABLES.into_iter().map(CollectionSchema::new).collect())
        .config_keys(config::config_vars())
        .category(BlockCategory::Feature)
        .endpoints(endpoint_match::declare(owner::ROUTES))
        .description(
            "Shows the site its owner published last, and keeps the versions before it.",
        )
        // Without it there is no site, and nobody to turn it on again.
        .can_disable(false)
    },
    handle: |this, ctx, mut msg, input| {
        // The addresses below `/b/` are the program's, and those that lead
        // here are the owner's.
        if msg.path().starts_with("/b/") {
            owner::answer(ctx, &this.shared, &mut msg, input).await
        } else {
            pages::answer(ctx, &msg).await
        }
    },
    lifecycle: |this, ctx, event| {
        crate::migration_helper::lifecycle_init(ctx, &event, &migrations::MIGRATIONS).await?;
        if matches!(event.event_type, LifecycleType::Init) {
            // What is left over takes room and nothing else: the site can be
            // shown with it.
            if let Err(e) = store::clean_up(ctx, &this.shared, chrono::Utc::now()).await {
                tracing::warn!(error = %e, "site: what nobody needs any more was not cleaned up");
            }
        }
        Ok(())
    },
}

/// Makes the runtime that `builder` builds a site: the block, the page of its
/// owner, and its pages in the place of `wafer-run/web`.
pub fn install(builder: ImpresspressBuilder) -> ImpresspressBuilder {
    builder
        .extra_block(SiteBlock::BLOCK_NAME, Arc::new(SiteBlock::new()))
        .add_extra_route(ExtraRoute::refined(
            "/b/site/",
            SiteBlock::BLOCK_NAME,
            RouteAccess::Public,
        ))
        .final_block_config(
            "wafer-run/router",
            serde_json::json!({ "routes": site_main::routes_with_site_at(SiteBlock::BLOCK_NAME) }),
        )
}
