//! Who may use an address of the owner's page: the column `guard` of
//! [`super::owner`]'s table.
//!
//! For the router all of them are public, because a site has no accounts it
//! could ask for. This is the one place that decides, before any handler.

use wafer_run::{context::Context, Message, WaferError};

use super::sessions;
use crate::csrf::{self, Origin};

/// Who may use an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Everybody with a browser. The handler asks for the key where it needs
    /// one.
    Open,
    /// The browser in which the owner is signed in.
    Session,
}

/// Why a request goes no further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It would change something, and no page of this site sent it.
    FromElsewhere,
    /// Nobody is signed in.
    SignedOut,
}

impl Guard {
    /// Whether `msg` may go on to its handler.
    ///
    /// Whatever is not only read has to come from a page of this site. A
    /// request that does not say where it comes from does not. A page of the
    /// site can lead a browser to any address with a `GET`, so no `GET` of the
    /// table changes anything.
    pub async fn admits(
        self,
        ctx: &dyn Context,
        msg: &Message,
    ) -> Result<Result<(), Refused>, WaferError> {
        if msg.action() != "retrieve" && csrf::request_origin(ctx, msg).await? != Origin::SameOrigin
        {
            return Ok(Err(Refused::FromElsewhere));
        }
        Ok(match self {
            Self::Open => Ok(()),
            Self::Session if sessions::is_open(ctx, msg).await? => Ok(()),
            Self::Session => Err(Refused::SignedOut),
        })
    }
}
