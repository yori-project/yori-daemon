//! Sending a message: sealed and set aside before it
//! leaves, since a device can't open its own ciphertext, and kept once
//! the chat relay ordered it. One set aside whose client stopped, or
//! never heard back, is posted again by the next to be up to date (the
//! relay answers a message it took with its place), and kept as not sent
//! once the chat moves past reading it ([`super::take`]).

use super::step::{Held, Step};
use super::take::kept_message;
use crate::chat::Posted;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_home::chat_failed;
use crate::session_chat::folder::chat::chat_state::{Posting, Unordered};
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::folder::kept_chat::kept::KeptAt;
use crate::session_chat::folder::kept_chat::unsent::{self, Became};
use std::collections::HashSet;
use yori_chat::{Origin, Text};

/// What became of sealing a message.
pub(crate) enum Sealed {
    /// The message to post; its state is written.
    Ciphertext(InFlight),
    /// A change to the chat waits for a commit: nothing is sent until
    /// one is ordered.
    ChangeWaits,
    /// This home holds no state of the session's chat.
    NotInChat,
}

/// A message this client posts, as it remembers it: should the chat's
/// state go before the post is answered (another client of the home gave
/// the chat up, keeping it as maybe sent), the answer still settles what
/// was kept of it. Never printed: it holds what was written.
#[derive(Clone)]
pub(crate) struct InFlight {
    /// The chat it was sealed in.
    pub(super) chat: Vec<u8>,
    pub(super) sent: Unordered,
}

impl InFlight {
    pub(crate) fn ciphertext(&self) -> &[u8] {
        &self.sent.ciphertext
    }
}

#[cfg(test)]
impl InFlight {
    /// Tests only: one sealed in the chat `chat` in `epoch`, holding no
    /// message.
    pub(crate) fn for_tests(chat: &[u8], epoch: u64) -> InFlight {
        let by = crate::session_chat::folder::clients::ClientId::for_tests(1);
        let sent =
            Unordered { ciphertext: vec![epoch as u8], message: Vec::new(), epoch, by, posting: Posting::AsSealed };
        InFlight { chat: chat.to_vec(), sent }
    }
}

/// Without what was written.
impl std::fmt::Debug for InFlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InFlight").field("epoch", &self.sent.epoch).finish_non_exhaustive()
    }
}

impl Step<'_> {
    /// Seals `text`, saying it was written at `origin` when there is one.
    pub(crate) fn seal(&self, text: Text, origin: Option<Origin>) -> Result<Sealed, Failure> {
        let Some(mut held) = self.held()? else { return Ok(Sealed::NotInChat) };
        let Some(sent) = self.sealed(&mut held, text, origin)? else { return Ok(Sealed::ChangeWaits) };
        let sent = self.set_aside(&held, sent, self.place.client);
        self.change(&held.id, |state| state.unordered.push(sent.clone()))?;
        self.flush()?;
        Ok(Sealed::Ciphertext(InFlight { chat: held.id, sent }))
    }

    /// `text` sealed in the chat `held`; `None` when a change to it waits
    /// for a commit first (marked asked, and written).
    pub(super) fn sealed(
        &self,
        held: &mut Held,
        text: Text,
        origin: Option<Origin>,
    ) -> Result<Option<yori_chat::Sent>, Failure> {
        let sealed = match origin {
            Some(origin) => held.chat.send_from(origin, text),
            None => held.chat.send(text),
        };
        match sealed {
            Ok(sent) => Ok(Some(sent)),
            Err(yori_chat::Error::CommitRequired) => {
                self.change(&held.id, |state| state.asked = true)?;
                self.flush()?;
                Ok(None)
            }
            Err(other) => Err(chat_failed(other)),
        }
    }

    /// `sent`, just sealed in the chat `held` by the client `by`, as it is
    /// set aside.
    pub(super) fn set_aside(&self, held: &Held, sent: yori_chat::Sent, by: ClientId) -> Unordered {
        let (ciphertext, message, epoch) = (sent.ciphertext, sent.message.to_bytes(), held.chat.epoch());
        Unordered { ciphertext, message, epoch, by, posting: Posting::AsSealed }
    }

    /// The chat relay ordered `sent` as `posted` says: it is taken from
    /// those set aside and kept at its place, unless it was kept already
    /// (its echo came first), or kept as its chat was given up: then that
    /// entry says where it was ordered.
    pub(crate) fn ordered(&self, sent: &InFlight, posted: Posted) -> Result<(), Failure> {
        let taken_out = self.take_set_aside(&sent.chat, sent.ciphertext())?;
        let given_up = unsent::settle(&self.locked, self.in_chat(&sent.chat), &sent.sent, Became::Ordered(posted))?;
        let (Some(_), false) = (taken_out, given_up) else { return self.flush() };
        let message = sent.sent.sealed_message(&sent.chat)?;
        self.finish(&sent.chat, KeptAt::Item(posted.order), &[kept_message(posted.order, posted.at, &message)])
    }

    /// The chat relay refused `refused` for good the first time it was
    /// posted: it never took it. It is taken from those set aside, and
    /// kept nowhere: its sender says so. If another client of the home
    /// kept it as its chat was given up, that entry says not sent from
    /// now on.
    pub(crate) fn refused(&self, refused: &InFlight) -> Result<(), Failure> {
        self.take_set_aside(&refused.chat, refused.ciphertext())?;
        unsent::settle(&self.locked, self.in_chat(&refused.chat), &refused.sent, Became::NeverSent)?;
        self.flush()
    }

    /// Takes from those set aside, in the chat `chat`, the messages sealed
    /// in an epoch before `epoch` that are this client's to settle: its
    /// own, or of a client of the home that has ended. The chat relay
    /// orders a message in the epoch it was sealed in alone, so none of
    /// them can be sent as it is. One a running client sealed is that
    /// client's to seal again; one the relay refused as stale is sealed
    /// again, never kept as not sent ([`super::seal_again`]).
    pub(crate) fn out_of_reach(&self, chat: &[u8], epoch: u64) -> Result<Vec<Unordered>, Failure> {
        let settled = self.settled_here(chat)?;
        self.change(chat, |state| {
            let (gone, still): (Vec<Unordered>, Vec<Unordered>) =
                std::mem::take(&mut state.unordered).into_iter().partition(|sent| {
                    sent.epoch < epoch && settled.contains(&sent.by) && sent.posting == Posting::AsSealed
                });
            state.unordered = still;
            gone
        })
    }

    /// Once this client is up to date: the messages set aside that are
    /// its to settle are posted again (those of the chat's epoch now: one
    /// the relay took moments ago is answered with its place), or, sealed
    /// in an epoch before (whatever the relay took of that epoch came back
    /// before the change that ended it, and was taken), kept as not sent,
    /// after the last item taken. The messages to post again: never one
    /// the relay refused as stale, which is sealed again instead.
    pub(crate) fn settle_unordered(&self) -> Result<Vec<InFlight>, Failure> {
        let Some(held) = self.held()? else { return Ok(Vec::new()) };
        let gone = self.out_of_reach(&held.id, held.chat.epoch())?;
        let after = self.states.read(&held.id, |state| state.taken)?.unwrap_or(0);
        unsent::keep_never_sent(&self.locked, self.in_chat(&held.id), after, &gone)?;
        self.flush()?;
        let settled = self.settled_here(&held.id)?;
        let chat = &held.id;
        let sealed = self.states.read(chat, |state| {
            let as_sealed = |sent: &&Unordered| sent.posting == Posting::AsSealed;
            let mine = state.unordered.iter().filter(as_sealed).filter(|sent| settled.contains(&sent.by));
            mine.map(|sent| InFlight { chat: chat.clone(), sent: sent.clone() }).collect()
        });
        Ok(sealed?.unwrap_or_default())
    }

    /// The clients whose messages set aside in the chat `chat` this one
    /// settles: itself, and those that have ended.
    fn settled_here(&self, chat: &[u8]) -> Result<HashSet<ClientId>, Failure> {
        let owners = self.states.read(chat, |state| state.unordered.iter().map(|sent| sent.by).collect());
        let owners: HashSet<ClientId> = owners?.unwrap_or_default();
        let mut settled = HashSet::new();
        for owner in owners {
            if unsent::settles(&self.locked, self.place.client, owner)? {
                settled.insert(owner);
            }
        }
        Ok(settled)
    }

    /// Takes the message sealed as `ciphertext` from those set aside in
    /// the chat `chat`, if its state is there and it still is.
    pub(crate) fn take_set_aside(&self, chat: &[u8], ciphertext: &[u8]) -> Result<Option<Unordered>, Failure> {
        let taken = self.states.change(chat, |state| {
            let at = state.unordered.iter().position(|sent| sent.ciphertext == ciphertext)?;
            Some(state.unordered.remove(at))
        });
        Ok(taken?.flatten())
    }
}
