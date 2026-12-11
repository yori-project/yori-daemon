//! What a client of this home asks its own daemon about forwards, each
//! answered on channel 0: by an Owner of this machine on its own socket
//! alone, since a forward listens on this device for whatever runs here.

use super::held::Holding;
use crate::conn::Conn;
use crate::{Daemon, log};
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_proto::ServerMsg;
use yori_proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};

impl Daemon {
    /// A request about forwards, answered.
    pub(crate) async fn forward_ask(&self, conn: &Conn, ask: ForwardAsk) -> Result<()> {
        if !conn.grant.owns_machine() || conn.peer.is_network() {
            bail!("forwards are opened by an owner of this machine, on it, never over the network");
        }
        let answer = match ask {
            ForwardAsk::Forward { id, machine, port, local } => self.forwarded(id, &machine, port, local).await?,
            ForwardAsk::StopForward { id, machine, port } => {
                self.not_handing_over()?;
                self.stop_forward(&machine, port)?;
                return Ok(conn.out.send((0, ServerMsg::Done { id })).await?);
            }
            ForwardAsk::Forwards { id } => ForwardTold::Forwards { id, forwards: self.forwards_now() },
        };
        Ok(conn.out.send((0, ServerMsg::Forwarding(answer))).await?)
    }

    /// `Forward`: `port` of the machine `who` names, forwarded to this
    /// device (at `local`, if given).
    async fn forwarded(&self, id: u64, who: &str, port: u16, local: Option<u16>) -> Result<ForwardTold> {
        // What the next daemon holds was saved as the hand-over began: one
        // opened now would listen here for neither.
        self.not_handing_over()?;
        let (held, elsewhere) = self.open_forward(who, port, local).await?;
        Ok(ForwardTold::Forwarded { id, forward: self.forward_info(held), elsewhere })
    }

    /// `StopForward`: the forward at `port` of the machine `who` names as
    /// the forwards' list names it, or as this home names it; refused if
    /// no such forward is held.
    fn stop_forward(&self, who: &str, port: u16) -> Result<()> {
        let listed = self.forwards_now().into_iter().find(|f| f.machine == who && f.port == port);
        let key = match listed {
            Some(forward) => PublicKey::from_bytes(forward.key)?,
            None => self.forwarded_machine(who)?.0,
        };
        if !self.forwards.stop((key, port)) {
            bail!("{who}:{port} isn't forwarded here");
        }
        log!(self.config.log, "yori: a forward stopped, {} held", self.forwards.held().len());
        Ok(())
    }

    /// Every forward held, each machine by its name as this home lists it
    /// now.
    pub(super) fn forwards_now(&self) -> Vec<ForwardInfo> {
        self.forwards.held().into_iter().map(|held| self.forward_info(held)).collect()
    }

    fn forward_info(&self, held: Holding) -> ForwardInfo {
        let name = self.store(|t| t.machine(&held.key).map(|m| m.name.clone())).ok().flatten();
        ForwardInfo {
            machine: name.unwrap_or_else(|| held.key.fingerprint().short()),
            key: *held.key.as_bytes(),
            port: held.port,
            local: held.local,
            listening: held.listening,
        }
    }
}
