//! A server that is a site of pages, published by its owner
//! (`impresspress/site`, feature `site`).

use impresspress_core::blocks::site;

use crate::AppHooks;

/// The blocks such a server runs: the site, the contact form of its pages, and
/// the one that has the form's styles and `/health`.
pub const BLOCKS: &[&str] = &[
    "impresspress/site",
    "impresspress/contact",
    "impresspress/system",
];

/// The hooks that make [`run`](crate::run) serve such a site, with
/// [`IMPRESSPRESS_LISTENER_FLOW`](crate::IMPRESSPRESS_LISTENER_FLOW). It runs
/// [`BLOCKS`] alone, so it has no accounts.
pub fn hooks() -> AppHooks {
    AppHooks {
        register_blocks: Box::new(|builder| Ok(site::install(builder))),
        only_blocks: Some(BLOCKS),
        ..AppHooks::none()
    }
}
