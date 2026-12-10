//! Reaching this machine's daemon on its socket: the major settled as this
//! client offers, then the connection established there.

use super::greeting::{self, Opened};
use super::{Core, LOCAL};
use crate::Error;
use crate::options::Offers;
use std::path::Path;
use std::sync::Arc;
use tokio::net::UnixStream;
use yori_proto::major::{self, Major};

impl Core {
    /// Settle the major with this machine's daemon on `stream`, just
    /// reached at its socket, and establish the connection there. A
    /// daemon that settled legacy yet is of a release that answers the
    /// preamble was reached as a daemon of 0.1.1 handed its socket over to
    /// it: settled again, once, on a fresh connection, so this client
    /// never stays in legacy with a daemon that speaks major 1.
    pub(super) async fn establish_here(self: &Arc<Self>, stream: UnixStream) -> Result<(), Error> {
        let socket = self.daemon.socket();
        let opened = self.opened_here(stream, &socket).await?;
        let settled = opened.major;
        self.establish(opened, LOCAL, None).await?;
        if settled != Major::Legacy || self.offers != Offers::EveryMajor || !self.answers_the_preamble().await {
            return Ok(());
        }
        let stream = UnixStream::connect(&socket).await.map_err(|_| Error::Disconnected)?;
        let opened = greeting::opened_here(stream, &socket).await?;
        self.establish(opened, LOCAL, None).await
    }

    /// `stream`, this machine's socket at `socket`, settled as this client
    /// offers.
    async fn opened_here(&self, stream: UnixStream, socket: &Path) -> Result<Opened, Error> {
        match self.offers {
            Offers::EveryMajor => greeting::opened_here(stream, socket).await,
            // As 0.1.1's client: legacy's hello straight away.
            #[cfg(feature = "test-hooks")]
            Offers::LegacyAlone => {
                let (r, w) = stream.into_split();
                Ok(Opened { halves: (Box::new(r), Box::new(w)), major: Major::Legacy })
            }
        }
    }

    /// Whether the daemon this client's connection reaches is of a release
    /// that answers the preamble, as its status says. One that doesn't say
    /// (this client isn't an Owner of its machine) is taken as not.
    async fn answers_the_preamble(&self) -> bool {
        self.version().await.is_ok_and(|build| major::answers_the_preamble(&build.release))
    }
}

#[cfg(test)]
mod tests;
