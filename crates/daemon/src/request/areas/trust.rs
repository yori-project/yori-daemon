//! Who this machine trusts, and leaving it for good.

use super::{Routed, answer, answered_itself, done, not_mine};
use crate::Daemon;
use crate::conn::Conn;
use anyhow::Result;
use yori_proto::{ClientMsg, ServerMsg};

impl Daemon {
    /// The machine's key or network asked for or changed, its trust store
    /// read or changed, or a session left for good.
    pub(super) async fn trust_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Key { id, new } => answer(self.key(conn, new).await.map(|key| ServerMsg::Key { id, key })),
            ClientMsg::Net { id } => answer(self.net(conn).map(|net| ServerMsg::Net { id, net })),
            ClientMsg::Trust { id } => answer(self.trust_info(conn).map(|trust| ServerMsg::Trust { id, trust })),
            ClientMsg::Untrust { id, who, session, check } => {
                let untrusted = self.untrust(conn, &who, session.as_deref(), check).await;
                answer(untrusted.map(|untrusted| ServerMsg::Untrusted { id, untrusted }))
            }
            ClientMsg::TrustName { id, who, name } => done(id, self.trust_name(conn, &who, &name).await),
            ClientMsg::MemberRole { id, who, session, role } => {
                done(id, self.member_role(conn, &who, &session, role).await)
            }
            ClientMsg::TrustAdd { id, key, name } => {
                answer(self.trust_add(conn, key, &name).await.map(|device| ServerMsg::Trusted { id, device }))
            }
            // It answers itself: before the daemon, perhaps left with
            // nobody to let in, stops listening.
            ClientMsg::LeaveForGood { id, session } => {
                self.leave_for_good(conn, id, &session).await.map(answered_itself)
            }
            other => not_mine(other),
        }
    }
}
