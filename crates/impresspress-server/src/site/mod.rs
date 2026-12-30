//! A server that is a site of pages, published by its owner
//! (`impresspress/site`, feature `site`).

use impresspress_core::blocks::site;

use crate::AppHooks;

mod start;
pub use start::{start, Start};

/// The blocks such a server runs: the site, the contact form of its pages, and
/// the one that has the form's styles and `/health`.
pub const BLOCKS: &[&str] = &[
    "impresspress/site",
    "impresspress/contact",
    "impresspress/system",
];

/// The answers of the program itself
/// ([`OWN_ANSWERS`](impresspress_core::routing::OWN_ANSWERS)) that such a
/// server has: the descriptions. The policy of a site of pages lets none of
/// them run the script that offers the tools to a browser, so it is left out.
pub const OWN_ANSWERS: &[&str] = &[
    "/openapi.json",
    "/.well-known/agent.json",
    "/b/webmcp/manifest.json",
];

/// The hooks that make [`run`](crate::run) serve such a site, with
/// [`IMPRESSPRESS_LISTENER_FLOW`](crate::IMPRESSPRESS_LISTENER_FLOW). It runs
/// [`BLOCKS`] alone, so it has no accounts. [`start`] does all of it.
pub fn hooks() -> AppHooks {
    AppHooks {
        register_blocks: Box::new(|builder| Ok(site::install(builder).own_answers(OWN_ANSWERS))),
        only_blocks: Some(BLOCKS),
        ..AppHooks::none()
    }
}
