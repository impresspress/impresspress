//! A server that is a site of pages, published by its owner
//! (`impresspress/site`, feature `site`).

use impresspress_core::{blocks::site, routing::OwnAnswer};

use crate::AppHooks;

pub mod command;
mod start;
pub use start::{start, Start};

/// The blocks such a server runs: the site, the contact form of its pages, and
/// the one that has the form's styles and `/health`.
pub const BLOCKS: &[&str] = &[
    "impresspress/site",
    "impresspress/contact",
    "impresspress/system",
];

/// The answers of the program itself that such a server has. `/openapi.json`
/// describes the contact form. Nothing here is a tool for a browser's agent, so
/// there is neither a list of tools nor the script that offers them.
pub const OWN_ANSWERS: &[OwnAnswer] = &[OwnAnswer::OpenApi];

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
