//! A checked end ([`crate::Client::end_checked`]): sent only to a daemon
//! that checks it, and settled as that daemon decided, never in words.

use super::Core;
use super::orchestrate::unexpected;
use crate::{CheckedEnd, Error, Feature, Fingerprint, MemberId, PersonId, Watcher};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// `EndChecked` of `terminal`, naming `others`. Never sent to a daemon
    /// without the capability (`NotChecked`, nothing sent, never a plain
    /// end instead). `Ended` once the list says its program ended, as a
    /// plain end waits ([`Core::until_ended`]); `Watched` once the list has
    /// the listing it was decided on, which the daemon sends first.
    pub async fn end_checked(&self, terminal: &str, others: &[PersonId]) -> Result<CheckedEnd, Error> {
        if !self.can(Feature::CheckedEnd) {
            return Ok(CheckedEnd::NotChecked);
        }
        let others = others.iter().map(wire_person_id).collect();
        let answer = self.ask(|id| ClientMsg::EndChecked { id, terminal: terminal.into(), others }).await?;
        Ok(match answer {
            ServerMsg::Done { .. } => {
                self.until_ended(terminal).await?;
                CheckedEnd::Ended
            }
            ServerMsg::Refused { refusal: proto::Refusal::Watched { people }, .. } => {
                CheckedEnd::Watched(people.into_iter().map(watcher).collect())
            }
            ServerMsg::Refused { refusal: proto::Refusal::Ended, .. } => CheckedEnd::AlreadyEnded,
            ServerMsg::Refused { refusal: proto::Refusal::NotFound, .. } => CheckedEnd::NotFound,
            ServerMsg::Refused { refusal: proto::Refusal::NotAllowed, .. } => CheckedEnd::NotAllowed,
            ServerMsg::Refused { refusal: proto::Refusal::Unreachable, .. } => CheckedEnd::Unreachable,
            other => return Err(unexpected(&other)),
        })
    }
}

/// Someone a checked end names, in the app's types.
pub(crate) fn watcher(w: proto::Watcher) -> Watcher {
    let id = match w.id {
        proto::PersonId::Owners => PersonId::Owners,
        proto::PersonId::Member(f) => PersonId::Member(Fingerprint(f.0)),
        proto::PersonId::Connection(id) => PersonId::Connection(MemberId(id)),
    };
    Watcher { id, name: w.name }
}

fn wire_person_id(id: &PersonId) -> proto::PersonId {
    match id {
        PersonId::Owners => proto::PersonId::Owners,
        PersonId::Member(f) => proto::PersonId::Member(proto::Fingerprint(f.0)),
        PersonId::Connection(MemberId(id)) => proto::PersonId::Connection(*id),
    }
}
