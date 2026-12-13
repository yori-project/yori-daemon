//! What a client asks about relays (`ClientMsg::Relay`),
//! each sent on to what does it.

use crate::adding_machines::Asked;
use crate::invites::Invited;
use crate::pairing::pairing_owner_only;
use crate::{Conn, Daemon};
use anyhow::Result;
use yori_proto::ServerMsg;
use yori_proto::relay::RelayAsk;

impl Daemon {
    /// Do what `ask` asks and answer it. A window and an invite answer
    /// on a channel of their own.
    pub(crate) async fn relay_ask(&self, conn: &Conn, ask: RelayAsk) -> Result<()> {
        let answer = match ask {
            RelayAsk::PairOpen { id } => return self.pair_open_for_anywhere(conn, id).await,
            RelayAsk::Invite { id, session, role, expires } => {
                let invited = Invited { session: &session, role, expires, anywhere: true };
                return self.invite_for_anywhere(conn, id, invited).await;
            }
            RelayAsk::MachineAdd { id, key, name, addresses, gives, relay, let_in_by, joined_at } => {
                let asked = Asked { key, name, addresses, gives, let_in_by };
                self.machine_add_at_relay(conn, asked, (&relay, joined_at))
                    .await
                    .map(|machine| ServerMsg::MachineAdded { id, machine })
            }
            RelayAsk::MachineRelay { id, who, change } => {
                self.machine_relay(conn, &who, change).await.map(|()| ServerMsg::Done { id })
            }
            RelayAsk::ReachMe { id, on } => self.reach_me(conn, on).await.map(|()| ServerMsg::Done { id }),
            RelayAsk::SetHomeRelay { id, relay } => {
                self.set_home_relay(conn, relay).await.map(|()| ServerMsg::Done { id })
            }
        };
        Ok(conn.out.send((0, answer?)).await?)
    }

    /// A pairing window for a machine anywhere: refused, before anything
    /// is opened, when this machine uses no relay. Who may open one is
    /// asked first, so nobody else learns whether it uses one.
    async fn pair_open_for_anywhere(&self, conn: &Conn, id: u64) -> Result<()> {
        pairing_owner_only(conn)?;
        let address = self.key_address()?;
        self.pair_open(conn, id, Some(address)).await
    }

    /// An invite for someone anywhere: refused, before anything is made,
    /// when this machine uses no relay. Who may make one is asked first,
    /// so nobody else learns whether it uses one.
    async fn invite_for_anywhere(&self, conn: &Conn, id: u64, invited: Invited<'_>) -> Result<()> {
        self.invites_owner_only(conn)?;
        self.key_address()?;
        self.invite(conn, id, invited).await
    }
}
