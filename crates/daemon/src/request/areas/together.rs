//! What a session's people share: its chat (`chat_relay`), its layout and
//! the pins.

use super::{Routed, answer, answered_itself, done, not_mine};
use crate::Daemon;
use crate::conn::Conn;
use anyhow::Result;
use yori_proto::ClientMsg;

impl Daemon {
    /// A session's chat watched or asked of, its layout arranged, or the
    /// pins edited.
    pub(super) async fn together_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::ChatWatch { id, session } => self.chat_watch(conn, id, &session).await.map(answered_itself),
            chat @ (ClientMsg::ChatOpen { .. }
            | ClientMsg::ChatPost { .. }
            | ClientMsg::ChatKeyPackages { .. }
            | ClientMsg::ChatKeyPackage { .. }
            | ClientMsg::ChatTaken { .. }
            | ClientMsg::ChatCannotFollow { .. }
            | ClientMsg::ChatDrop { .. }
            | ClientMsg::ChatRead { .. }) => answer(self.chat_request(conn, chat).await),
            ClientMsg::Arrange { id, session, edit } => done(id, self.arrange(conn, &session, &edit).await),
            ClientMsg::EditPins { id, edit } => done(id, self.edit_pins(conn, edit).await),
            other => not_mine(other),
        }
    }
}
