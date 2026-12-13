//! Replies to requests: answers kept whole, refusals and notices in the
//! daemon's words, and replies kept as what they made or said.

use super::super::replies::Reply;
use super::super::view::View;
use yori_proto::{self as proto, ServerMsg};

impl View {
    /// An answer kept whole (orchestration's, the machine's, its trust
    /// store's and the like), or a refusal or notice, kept as the daemon's
    /// words for the terminal at `address`.
    pub(super) fn answer_told(&mut self, address: Option<&str>, msg: ServerMsg) {
        match msg {
            ServerMsg::Notice(n) => {
                let at = address.unwrap_or_default();
                let message = match n {
                    proto::Notice::InputStopped => proto::input_stopped(at),
                    proto::Notice::InputTakenAgain => proto::input_taken_again(at),
                    _ => proto::input_refused_once(at),
                };
                self.reply(None, Reply::Error(message));
            }
            ServerMsg::Refused { id, refusal: proto::Refusal::NotNow { by, seconds } } => {
                self.reply(Some(id), Reply::Error(format!("{} said not now: ask again in {seconds} s", by.name)))
            }
            ServerMsg::Error { id, message } => self.reply(id, Reply::Error(message)),
            answer => self.reply(answer.id(), Reply::Answer(Box::new(answer))),
        }
    }

    /// A reply kept as what it made or said.
    pub(super) fn replied(&mut self, msg: ServerMsg) {
        let (id, reply) = match msg {
            ServerMsg::Edited { id, file } => (id, Reply::Edited(file)),
            ServerMsg::Listing { id, entries, .. } => (id, Reply::Listing(entries)),
            ServerMsg::Created { id, terminal } => (id, Reply::Created(terminal)),
            ServerMsg::Joined { id, .. } => (id, Reply::Joined),
            ServerMsg::Snapshot { id: Some(id), sessions, .. } => (id, Reply::Snapshot(sessions)),
            ServerMsg::Resumed { id, .. } => (id, Reply::Resumed),
            ServerMsg::Done { id } => (id, Reply::Done),
            // Scenarios read limits through `yori holders`.
            ServerMsg::Status { id, status, .. } => (id, Reply::Status(Box::new(status))),
            ServerMsg::HandoverOk { id, .. } | ServerMsg::HandingOverInPlace { id, .. } => (id, Reply::HandoverOk),
            _ => unreachable!("only replies kept as what they made or said are told here"),
        };
        self.reply(Some(id), reply);
    }
}
