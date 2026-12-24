//! A request on channel 0, answered there with its id: routed to the area it
//! belongs to, which checks it against the connection's grant and hands it
//! to what does it.

pub(crate) mod agent_handover;
mod areas;
pub(crate) mod checked_source;
mod ending;
pub(crate) mod forking;
mod keeping;
mod membership;
mod removing;
mod restarting;
mod starting;

use crate::Daemon;
use crate::conn::Conn;
use anyhow::{Result, bail};
use areas::Routed;
use yori_proto::ClientMsg;

impl Daemon {
    /// A request, on channel 0. Each is answered there, with its id: by
    /// the area it belongs to, which sends the answer itself where it is
    /// more than one message.
    pub(crate) async fn request(&self, conn: &Conn, msg: ClientMsg) -> Result<()> {
        match self.route(conn, msg).await? {
            Routed::Answered(Some(reply)) => Ok(conn.out.send((0, *reply)).await?),
            Routed::Answered(None) => Ok(()),
            Routed::NotMine(other) => bail!("{} goes on a terminal's channel, not channel 0", other.kind()),
        }
    }
}
