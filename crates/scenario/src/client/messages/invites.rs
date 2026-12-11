//! An invite's channel: the invite made, the joins asked with it, and its end.

use super::super::replies::{InviteView, JoinAsked, Reply};
use super::super::view::View;
use yori_proto::{InviteEnd, ServerMsg};

impl View {
    /// An invite made on `channel`, or what happened to it: a join asked
    /// or ended, or the invite over.
    pub(super) fn invite_told(&mut self, channel: u16, msg: ServerMsg) {
        if let ServerMsg::Inviting { id, code, .. } = msg {
            self.invites.insert(channel, InviteView { code, ..InviteView::default() });
            return self.reply(Some(id), Reply::Inviting(channel));
        }
        let Some(i) = self.invites.get_mut(&channel) else { return };
        match msg {
            ServerMsg::JoinAsked { join, name, fingerprint, code, .. } => {
                i.asked.push(JoinAsked { join, name, fingerprint, code })
            }
            ServerMsg::JoinEnded { join, outcome } => i.ended.push((join, outcome)),
            ServerMsg::InviteEnded { why } => i.over = Some(why),
            ServerMsg::InviteOver { how } => i.over = Some(invite_over_words(how)),
            _ => unreachable!("only an invite's channel is told here"),
        }
    }
}

/// How an invite ended, as a value from protocol 20, in the words an older
/// daemon said it in, so a story reads either the same.
fn invite_over_words(how: InviteEnd) -> String {
    match how {
        InviteEnd::Used { by } => format!("it was used: {by} joined"),
        InviteEnd::Expired => "it expired".into(),
        InviteEnd::Revoked => "it was taken away".into(),
        InviteEnd::Failed => "3 joins with it failed, so it was revoked".into(),
        InviteEnd::SessionEnded => "its session ended".into(),
    }
}
