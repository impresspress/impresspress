use std::path::PathBuf;

use anyhow::Context;
use impresspress_native::InfraConfig;

use crate::{log_infrastructure, pages::Pages, serve, start_logging, IMPRESSPRESS_LISTENER_FLOW};

/// Where a site is, and where it is served.
#[derive(Debug, Clone)]
pub struct Start {
    /// The site's folder, which may be empty: its database and files go to
    /// `data/` there.
    pub folder: PathBuf,
    /// The address to listen on, `host:port`. With port 0 the system chooses
    /// one, and the log names it.
    pub listen: String,
}

/// Serve the site in a folder until shutdown.
///
/// It needs no setting, and reads no `.env`. A setting in the process's own
/// environment counts as it does for [`run`](crate::run), except
/// `IMPRESSPRESS_LISTEN`: the caller says where to listen. Pages that lie in
/// the folder are not served, because a site has the ones its owner publishes.
pub async fn start(start: Start) -> anyhow::Result<()> {
    start_logging("info")?;
    let mut infra = InfraConfig::from_env(&start.folder)
        .context("read the IMPRESSPRESS_* infrastructure config")?;
    infra.listen = start.listen;
    log_infrastructure(&infra);
    serve(
        infra,
        IMPRESSPRESS_LISTENER_FLOW,
        super::hooks(),
        Pages::default(),
    )
    .await
}
