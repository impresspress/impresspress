//! A server that is a site of pages, published by its owner
//! (`impresspress/site`, feature `site`).

use impresspress_core::blocks::site;

use crate::AppHooks;

/// The hooks that make [`run`](crate::run) serve such a site, with
/// [`IMPRESSPRESS_LISTENER_FLOW`](crate::IMPRESSPRESS_LISTENER_FLOW).
pub fn hooks() -> AppHooks {
    AppHooks {
        register_blocks: Box::new(|builder| Ok(site::install(builder))),
        ..AppHooks::none()
    }
}
