//! `GET` and `PATCH /b/dev/api/project` — the site that this workspace holds, and
//! where it last went online from here.
//!
//! The page "Put it online" ([`super::online`]) asks before it hands the site
//! over, so that the other side knows which version the pages follow, and says
//! so once they are online. No tool does either: where a site goes is for its
//! owner to say, and an assistant reads it with `site_places`.

use wafer_run::{context::Context, ErrorCode, InputStream, OutputStream};

use super::{
    contracts::{Publication, WentOnline},
    files::read_body,
    no_store, no_store_db_error_internal, no_store_error, no_store_error_status,
    repo::project,
};

/// Where it is answered.
pub const PATH: &str = "/b/dev/api/project";

/// The largest number that a page can count with.
const MAX_VERSION: i64 = (1 << 53) - 1;

/// `GET /b/dev/api/project`.
pub async fn handle_read(ctx: &dyn Context) -> OutputStream {
    match project::read(ctx).await {
        Ok(project) => no_store().json(&project),
        Err(e) => no_store_db_error_internal(e, "project: read failed"),
    }
}

/// `PATCH /b/dev/api/project`: the pages of this workspace are online.
///
/// Answers what is remembered then, which is another publication when this one is
/// no news. A 409 says that the workspace holds another site by now.
pub async fn handle_went_online(ctx: &dyn Context, input: InputStream) -> OutputStream {
    let now: WentOnline = match read_body(input).await {
        Ok(now) => now,
        Err(refusal) => return refusal,
    };
    if !is_possible(&now.online) {
        return impossible("online");
    }
    match project::went_online(ctx, &now).await {
        Ok(project) if project.started_at == now.started_at => no_store().json(&project),
        Ok(_) => no_store_error_status(
            ErrorCode::FailedPrecondition,
            409,
            "the workspace holds another site by now",
        ),
        Err(e) => no_store_db_error_internal(e, "project: write failed"),
    }
}

/// The refusal of `field`, which is no publication that [`is_possible`].
pub(super) fn impossible(field: &str) -> OutputStream {
    no_store_error(
        ErrorCode::InvalidArgument,
        &format!(
            "{field} has to be a publication: an address as a browser names an origin, with \
             https or on this computer, a version from 1 on, and the time that the site gave it"
        ),
    )
}

/// Whether a site that a browser lets hand over to can have said that.
pub(super) fn is_possible(online: &Publication) -> bool {
    let is_origin = url::Url::parse(&online.address).is_ok_and(|url| {
        let is_reached = url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")));
        is_reached && url.origin().ascii_serialization() == online.address
    });
    is_origin
        && (1..=MAX_VERSION).contains(&online.version)
        && project::moment(&online.published_at).is_some()
}
