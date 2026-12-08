//! `Kill` and `KillAll`: ending one terminal, or every terminal of a session.

use crate::Daemon;
use crate::conn::Conn;
use crate::grant_checks::may_end;
use anyhow::Result;
use yori_proto::ServerMsg;

impl Daemon {
    /// `Kill`: one terminal, by someone who may end it.
    pub(super) fn kill_terminal(&self, conn: &Conn, id: u64, terminal: &str) -> Result<ServerMsg> {
        let t = self.terminal_at(conn, terminal)?;
        may_end(conn.role_in(&t)?, conn.starter(), &t)?;
        t.kill()?;
        Ok(ServerMsg::Done { id })
    }

    /// `KillAll`: every terminal of a session, or none.
    pub(super) fn kill_session(&self, conn: &Conn, id: u64, session: &str) -> Result<ServerMsg> {
        let (session, role) = self.session_of(conn, session)?;
        // All or none, decided and done under the sessions lock, so
        // no terminal starts in it meanwhile (one being started
        // refuses it): every one is checked before any is ended.
        let sessions = self.sessions.lock().unwrap();
        let all = sessions.ending_all(session, |t| {
            may_end(role, conn.starter(), t)?;
            t.may_be_ended_now()
        })?;
        for t in &all {
            t.kill()?;
        }
        Ok(ServerMsg::Done { id })
    }
}
