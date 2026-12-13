//! The machines this home dials, their relays and their forwards.

use super::{Routed, answer, answered_itself, done, not_mine};
use crate::Daemon;
use crate::adding_machines::Asked;
use crate::conn::Conn;
use anyhow::Result;
use yori_proto::{ClientMsg, ServerMsg};

impl Daemon {
    /// The machines listed, one added, removed, renamed or reached, its
    /// ssh said, or asked of through its relay or for a forward.
    pub(super) async fn machines_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Machines { id } => {
                answer(self.machines(conn).map(|machines| ServerMsg::Machines { id, machines }))
            }
            ClientMsg::MachineAdd { id, key, name, addresses, gives, let_in_by } => {
                answer(self.machine_add(conn, id, Asked { key, name, addresses, gives, let_in_by }).await)
            }
            ClientMsg::Relay(ask) => self.relay_ask(conn, ask).await.map(answered_itself),
            ClientMsg::Forwarding(ask) => self.forward_ask(conn, ask).await.map(answered_itself),
            ClientMsg::MachineRemove { id, who } => done(id, self.machine_remove(conn, &who).await),
            ClientMsg::MachineName { id, who, name } => done(id, self.machine_name(conn, &who, &name).await),
            ClientMsg::MachineReached { id, key, refused } => done(id, self.machine_reached(conn, key, refused).await),
            ClientMsg::ReachedMachine { id, key, kind } => done(id, self.reached_machine(conn, key, kind).await),
            ClientMsg::MachineSsh { id, who, ssh } => done(id, self.machine_ssh(conn, &who, ssh).await),
            other => not_mine(other),
        }
    }
}
