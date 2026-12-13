//! A terminal kept, ended, moved, or asked by an agent: orchestration
//! (`orchestrate.rs`).

use super::{Routed, answer, not_mine};
use crate::conn::Conn;
use crate::{Daemon, terminal};
use anyhow::{Result, bail};
use terminal::AgentTyping;
use yori_proto::{self as proto, ClientMsg, KeyPress};

impl Daemon {
    /// A terminal removed, kept or moved, a helper run, or a terminal typed
    /// into, read or asked who calls.
    pub(super) async fn terminal_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::Remove { id, terminal } => answer(self.remove_exited(conn, id, &terminal).await),
            ClientMsg::Keep { id, terminal, keep } => answer(self.keep_terminal(conn, id, &terminal, keep).await),
            ClientMsg::Run { id, name, command, cwd, outlive } => {
                let _one = self.helpers_starting.lock().await;
                answer(self.run_helper(conn, id, name, command, cwd, outlive).await)
            }
            ClientMsg::Send { id, terminal, text, enter } => {
                answer(self.type_as_agent(conn, id, &terminal, text_to_send(text, enter)).await)
            }
            ClientMsg::Keys { id, terminal, keys } => {
                answer(self.type_as_agent(conn, id, &terminal, keys_to_press(keys)).await)
            }
            ClientMsg::Read { id, terminal, history } => answer(self.read_text(conn, id, &terminal, history).await),
            ClientMsg::Caller { id } => answer(Ok(self.caller_reply(conn, id))),
            ClientMsg::MovePrivate { id, terminal } => {
                let _one = self.moving.lock().await;
                answer(self.move_private(conn, id, &terminal).await)
            }
            other => not_mine(other),
        }
    }

    /// `typing` typed into `terminal` as an agent asked, unless it was
    /// refused before anything was typed.
    async fn type_as_agent(
        &self,
        conn: &Conn,
        id: u64,
        terminal: &str,
        typing: Result<AgentTyping>,
    ) -> Result<proto::ServerMsg> {
        self.agent_types(conn, id, terminal, typing?).await
    }
}

/// `text` to type, refused whole when it is more than one send carries.
fn text_to_send(text: String, enter: bool) -> Result<AgentTyping> {
    if text.len() > proto::MAX_SEND {
        bail!("at most {} bytes are sent at once, not {}", proto::MAX_SEND, text.len());
    }
    Ok(AgentTyping::Text { text, enter })
}

/// `keys` to press, refused whole when they are more than one press carries
/// or one is no key.
fn keys_to_press(keys: Vec<KeyPress>) -> Result<AgentTyping> {
    if keys.len() > proto::MAX_KEYS {
        bail!("at most {} keys are pressed at once, not {}", proto::MAX_KEYS, keys.len());
    }
    if let Some(k) = keys.iter().find(|k| !k.key.is_valid()) {
        bail!("there is no key {:?} to press: nothing was sent", k.key);
    }
    Ok(AgentTyping::Keys(keys))
}
