//! The machine itself: its status and ports, updating and restarting it,
//! and its sessions' histories.

use super::{Routed, answer, not_mine};
use crate::conn::Conn;
use crate::{Daemon, update};
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, ServerMsg, System};

impl Daemon {
    /// The machine's status, ports or last update asked for, it updated or
    /// restarted, or its sessions' histories read.
    pub(super) async fn machine_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Status { id } => answer(self.status_reply(conn, id).await),
            ClientMsg::Ports { id } => {
                answer(self.ports_of_user(conn).await.map(|ports| ServerMsg::PortList { id, ports }))
            }
            ClientMsg::Update { id, version } => answer(self.update_machine(conn, id, version).await),
            ClientMsg::LastUpdate { id } => answer(self.last_update_reply(conn, id)),
            ClientMsg::UsageId { id } => answer(self.usage_id_reply(conn, id).await),
            ClientMsg::Handover { id, successor, check, .. } => {
                let restarted = self.restart_by_handover(conn, &successor, check).await;
                answer(restarted.map(|terminals| ServerMsg::HandoverOk { id, terminals }))
            }
            ClientMsg::HandoverInPlace { id, successor, .. } => {
                answer(self.restart_in_place(conn, id, &successor).await)
            }
            ClientMsg::SessionHistory { id, session, before, limit } => {
                let read = self.session_history(conn, &session, before, limit);
                answer(read.map(|(entries, more)| ServerMsg::SessionHistory { id, entries, more }))
            }
            ClientMsg::SessionsEnded { id } => answer(self.sessions_ended_reply(conn, id)),
            ClientMsg::Browser(b) => self.browser_request(conn, b).await.map(|r| Routed::Answered(r.map(Box::new))),
            other => not_mine(other),
        }
    }

    /// The machine's status and the limits in force, for an owner of it.
    async fn status_reply(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see its status");
        }
        Ok(ServerMsg::Status { id, status: self.status(), limits: self.limits_status().await })
    }

    /// How the machine was last updated, for an owner of it.
    fn last_update_reply(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see how it was updated");
        }
        let update = self.config.home.as_deref().and_then(update::last);
        Ok(ServerMsg::LastUpdate { id, update })
    }

    /// The machine's usage ID, or none, and its system, for an owner of it.
    /// The ID is read or made off the async threads: a slow disk holds up this
    /// answer alone.
    async fn usage_id_reply(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine is told its usage ID");
        }
        let (kept, home, log) = (self.usage_id.clone(), self.config.home.clone(), self.config.log.clone());
        let usage_id = tokio::task::spawn_blocking(move || kept.get_or_make(home.as_deref(), &log)).await?;
        Ok(ServerMsg::UsageId { id, usage_id, system: System::of_this_build() })
    }

    /// The sessions that ended, whose histories are kept, for an owner of
    /// the machine.
    fn sessions_ended_reply(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see the histories of its sessions");
        }
        Ok(ServerMsg::SessionsEnded { id, sessions: self.history.ended() })
    }
}
