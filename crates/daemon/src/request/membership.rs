//! `Join` and `Leave`: a connection's membership of a session.

use crate::Daemon;
use crate::conn::Conn;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result};
use std::collections::BTreeSet;
use yori_proto::{self as proto, ServerMsg};

impl Daemon {
    /// `Join`: into a session the connection may see, answered with its listing.
    pub(super) fn join_session(&self, conn: &Conn, id: u64, session: &str) -> Result<ServerMsg> {
        let (session, role) = self.session_of(conn, session)?;
        self.sessions.lock().unwrap().join(session, conn.id, conn.who(role));
        let info = self.events.listing_for(session, conn.id, conn.person(), &conn.grant);
        Ok(ServerMsg::Joined { id, session: info.context("the session ended meanwhile")? })
    }

    /// `Leave`: out of a session, with the connection's channels on its terminals closed.
    pub(super) async fn leave_session(&self, conn: &Conn, id: u64, name: &str) -> Result<ServerMsg> {
        self.stops.in_leave().await;
        let found = self.session_of(conn, name);
        // Channels still open on terminals of a session `name` named
        // that is gone (its last terminal ended while they waited
        // for `Close`, or just now): closed too. The connection saw
        // that session, so this tells it nothing new. Looked at only
        // after `session_of`, so a session that ended in between is
        // among them.
        let attached = conn.attached_sessions();
        let gone: BTreeSet<u64> = {
            let sessions = self.sessions.lock().unwrap();
            attached.into_iter().filter(|s| sessions.get(*s).is_none()).collect()
        };
        let by_id = proto::parse_id(name);
        let was_named =
            |t: &Terminal| gone.contains(&t.session()) && (t.session_name() == *name || by_id == Some(t.session()));
        let closed = match found {
            Ok((session, _)) => {
                // Out of the session first, then its channels there
                // closed, so each terminal it watched tells its
                // watchers once.
                self.sessions.lock().unwrap().leave(session, conn.id);
                conn.close_where(|t| t.session() == session || was_named(t))
            }
            Err(e) => {
                let closed = conn.close_where(was_named);
                if closed.is_empty() {
                    return Err(e);
                }
                closed
            }
        };
        for channel in closed {
            conn.out.send((channel, ServerMsg::Closed)).await?;
        }
        Ok(ServerMsg::Done { id })
    }
}
