//! Invites, pairing and the machines nearby.

use super::{Routed, answer, answered_itself, done, not_mine};
use crate::Daemon;
use crate::conn::Conn;
use crate::invites::Invited;
use anyhow::Result;
use yori_proto::{ClientMsg, ServerMsg};

impl Daemon {
    /// An invite made, waited on, listed or removed, a pairing opened or
    /// dialled, or the machines nearby asked for or watched.
    pub(super) async fn joining_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Invite { id, session, role, expires } => {
                self.invite(conn, id, Invited::nearby(&session, role, expires)).await.map(answered_itself)
            }
            ClientMsg::InviteWait { id, invite } => self.invite_wait(conn, id, invite).await.map(answered_itself),
            ClientMsg::Invites { id } => {
                answer(self.invites_info(conn).map(|invites| ServerMsg::Invites { id, invites }))
            }
            ClientMsg::InviteRemove { id, invite } => done(id, self.invite_remove(conn, invite).await),
            ClientMsg::PairOpen { id } => self.pair_open(conn, id, None).await.map(answered_itself),
            ClientMsg::PairDial { id, address, key, fingerprint, both, name } => {
                let dialing = self.pair_dial(conn, id, address, key, fingerprint, both, name);
                dialing.await.map(answered_itself)
            }
            ClientMsg::Nearby { id } => {
                answer(self.nearby(conn).await.map(|machines| ServerMsg::Nearby { id, machines }))
            }
            ClientMsg::WatchNearby { id } => self.watch_nearby(conn, id).await.map(answered_itself),
            other => not_mine(other),
        }
    }
}
