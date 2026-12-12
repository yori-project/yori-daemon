//! `Kill`, `KillAll` and `EndChecked`: ending one terminal, every terminal
//! of a session, or one only if nobody else is on it.

use crate::Daemon;
use crate::checked_end::Asker;
use crate::conn::Conn;
use crate::ending::ended_by;
use crate::grant_checks::may_end;
use crate::terminal::{CannotEnd, Check, CheckedRefusal};
use anyhow::Result;
use yori_proto::{PersonId, Refusal, ServerMsg};

impl Daemon {
    /// `Kill`: one terminal, by someone who may end it.
    pub(super) fn kill_terminal(&self, conn: &Conn, id: u64, terminal: &str) -> Result<ServerMsg> {
        let t = self.terminal_at(conn, terminal)?;
        may_end(conn.role_in(&t)?, conn.starter(), &t)?;
        self.end_as(&t, Some(&ended_by(conn))).map_err(CannotEnd::words)?;
        Ok(ServerMsg::Done { id })
    }

    /// `KillAll`: every terminal of a session, or none.
    pub(super) fn kill_session(&self, conn: &Conn, id: u64, session: &str) -> Result<ServerMsg> {
        let (session, role) = self.session_of(conn, session)?;
        let by = ended_by(conn);
        // All or none, decided and done under the sessions lock, so
        // no terminal starts in it meanwhile (one being started
        // refuses it): every one is checked before any is ended, and
        // every end is sent under one hold of the records, so a hand-over
        // can't come between two of them.
        let sessions = self.sessions.lock().unwrap();
        let all = sessions.ending_all(session, |t| {
            may_end(role, conn.starter(), t)?;
            t.may_be_ended_now()
        })?;
        self.end_all_as(&all, &by).map_err(CannotEnd::words)?;
        Ok(ServerMsg::Done { id })
    }

    /// `EndChecked`: as `Kill`, only if everyone on the terminal but this
    /// connection is among `others`; every refusal a value. `Watched` is
    /// sent once this connection's subscription has been sent the listing
    /// it was decided on, so a client's list already has everyone it names.
    pub(super) async fn end_checked(&self, conn: &Conn, id: u64, terminal: &str, others: &[PersonId]) -> ServerMsg {
        let refused = |refusal| ServerMsg::Refused { id, refusal };
        let Ok(t) = self.terminal_at(conn, terminal) else { return refused(Refusal::NotFound) };
        let Ok(role) = conn.role_in(&t) else { return refused(Refusal::NotFound) };
        if may_end(role, conn.starter(), &t).is_err() {
            return refused(Refusal::NotAllowed);
        }
        let asker = Asker { conn: conn.id, person: conn.person(), machine: self.identity.name() };
        // Under the sessions' lock, as an attach watches and joins: whoever
        // is on it is a member of its session by now.
        let ended = {
            let _sessions = self.sessions.lock().unwrap();
            self.end_checked_as(&t, &ended_by(conn), Check { asker, others })
        };
        match ended {
            Ok(()) => ServerMsg::Done { id },
            Err(CheckedRefusal::CannotEnd(CannotEnd::Ended(_))) => refused(Refusal::Ended),
            Err(CheckedRefusal::CannotEnd(CannotEnd::Unreachable(_))) => refused(Refusal::Unreachable),
            Err(CheckedRefusal::Watched(people)) => {
                self.told_first(conn).await;
                refused(Refusal::Watched { people })
            }
        }
    }
}

#[cfg(test)]
mod tests;
