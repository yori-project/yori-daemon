//! Sessions, and attaching to their terminals.

use super::{Routed, answer, answered_itself, not_mine};
use crate::Daemon;
use crate::conn::Conn;
use crate::request::starting::NewTerminal;
use anyhow::Result;
use yori_proto::ClientMsg;

impl Daemon {
    /// A session made, joined or left, a terminal started in one,
    /// attached or ended, or the sessions subscribed to.
    pub(super) async fn session_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Subscribe { id, session, after } => {
                self.subscribe(conn, id, session, after).await.map(answered_itself)
            }
            ClientMsg::Create { id, name, command, cwd, cols, rows, keep, conversation } => {
                let new = NewTerminal { name, command, cwd, cols, rows, keep, conversation };
                answer(self.create_session(conn, id, new).await)
            }
            ClientMsg::ForkConversation { id, terminal, cols, rows, keep } => {
                answer(self.fork_conversation(conn, id, &terminal, ((cols, rows), keep)).await)
            }
            ClientMsg::Start { id, session, name, command, cwd, cols, rows, keep, conversation } => {
                let new = NewTerminal { name, command, cwd, cols, rows, keep, conversation };
                answer(self.start_terminal(conn, id, &session, new).await)
            }
            ClientMsg::Join { id, session } => answer(self.join_session(conn, id, &session)),
            ClientMsg::Leave { id, session } => answer(self.leave_session(conn, id, &session).await),
            ClientMsg::Attach { id, terminal, cols, rows } => {
                self.attach(conn, id, &terminal, cols, rows, None).await.map(answered_itself)
            }
            ClientMsg::AttachWithHistory { id, terminal, cols, rows, lines } => {
                self.attach(conn, id, &terminal, cols, rows, Some(lines)).await.map(answered_itself)
            }
            other => self.ending_request(conn, other).await,
        }
    }

    /// A terminal or session ended.
    async fn ending_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Kill { id, terminal } => answer(self.kill_terminal(conn, id, &terminal)),
            ClientMsg::KillAll { id, session } => answer(self.kill_session(conn, id, &session)),
            ClientMsg::EndChecked { id, terminal, others } => {
                answer(Ok(self.end_checked(conn, id, &terminal, &others).await))
            }
            other => not_mine(other),
        }
    }
}
