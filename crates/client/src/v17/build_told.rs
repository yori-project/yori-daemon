//! The build a machine's daemon says it is: [`Client::build`]. Every
//! restart, a hand-over, a restart in place or a stop and a start, ends the
//! connection (a restart in place closes its clients' connections at the
//! exec), and the next one's welcome says the build that runs now, or, for
//! an Owner's client of 0.1.1, whose welcome says none, its status, asked
//! once. Kept with what the connection said ([`super::said`]); never asked
//! of `Status` on a timer.

use crate::{Client, Runtime};
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::Build;

impl Client {
    /// The daemon's build as its connection now said it: its release, the
    /// hash of its binary and how it was made, kept current across every
    /// reconnect. `None` while there is no connection, and on a member's
    /// client of a daemon of 0.1.1, whose welcome says none (an Owner's
    /// asks its status).
    pub fn build(&self) -> BuildTold {
        BuildTold { told: self.core.said.build.subscribe(), _runtime: self.runtime.clone() }
    }
}

/// The build a machine's daemon says it is: [`Client::build`].
pub struct BuildTold {
    told: watch::Receiver<Option<Build>>,
    _runtime: Arc<Runtime>,
}

impl BuildTold {
    /// As the connection now says it; `None` while not said.
    pub fn now(&self) -> Option<Build> {
        self.told.borrow().clone()
    }

    /// The build once it has changed (the latest, if it changed several
    /// times meanwhile; `None` while there is no connection); `None` once
    /// the client has shut down.
    pub async fn next(&mut self) -> Option<Option<Build>> {
        self.told.changed().await.ok()?;
        Some(self.told.borrow_and_update().clone())
    }
}
