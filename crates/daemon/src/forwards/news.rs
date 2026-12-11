//! The forwards held, told to each Owner of this machine on its own
//! socket whose hello lists `forward`: right after its `Welcome`, and
//! again whenever they change.

use crate::conn::Conn;
use crate::{Daemon, TaskGuard};
use std::sync::Arc;
use yori_proto::ServerMsg;
use yori_proto::capability::FORWARD;
use yori_proto::forwards::ForwardTold;

impl Daemon {
    /// Tell `conn` the forwards held now, then each change to them, for
    /// as long as the guard returned is kept.
    pub(crate) async fn tell_forwards(self: &Arc<Self>, conn: &Conn) -> Option<TaskGuard> {
        if !conn.grant.owns_machine() || conn.peer.is_network() || !conn.listed(FORWARD) {
            return None;
        }
        let mut changes = self.forwards.changes();
        let mut told = self.forwards_now();
        let tell = |forwards| (0, ServerMsg::Forwarding(ForwardTold::Changed { forwards }));
        conn.out.send(tell(told.clone())).await.ok()?;
        let (me, out) = (Arc::downgrade(self), conn.out.clone());
        Some(TaskGuard::spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(now) = me.upgrade().map(|daemon| daemon.forwards_now()) else { return };
                if now == told {
                    continue;
                }
                told = now;
                if out.send(tell(told.clone())).await.is_err() {
                    return;
                }
            }
        }))
    }
}
