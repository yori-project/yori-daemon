//! A message the chat relay refused as sealed for an epoch past (`StaleEpoch`):
//! the relay never took it (a first post's refusal: it had never been given
//! those bytes), and it is sealed again once this home's state reaches the
//! epoch the relay said it was in then (the daemon tells; the client doesn't
//! guess). Until its new seal is set aside in its place, in one write, it stays
//! set aside, marked to be sealed again ([`Posting::SealAgain`]): so a client
//! that dies at any point loses nothing. Its client seals it again while it
//! runs (it holds its caller's send); once that client ended, whichever client
//! of the home is in the chat and has reached that epoch does, and posts it.
//!
//! Nothing is sent twice: the old seal was never taken and is never
//! posted again, and the new one is a message of its own, with a counter
//! of its own, posted again only as any message set aside is (the relay
//! answers it with its place if it took it).

use super::say::{InFlight, Sealed};
use super::step::{Held, Step};
use crate::Error;
use crate::chat::{Posted, Refusal};
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::{Posting, Unordered};
use crate::session_chat::folder::clients;
use crate::session_chat::folder::kept_chat::unsent::{self, Became};
use yori_chat::{Origin, Text};

/// What became of sealing a message again.
pub(crate) enum SealedAgain {
    /// As sealing a new one would: posted, waiting, or not in the chat.
    Sealed(Sealed),
    /// This home's state isn't past the epoch it was sealed in yet: it
    /// takes the change the machine ordered first.
    NotYet,
    /// It isn't set aside to be sealed again any more: another client of
    /// the home kept it as not sent, or as its chat was given up.
    Settled,
}

impl Step<'_> {
    /// The chat relay refused `refused`'s first post as sealed for an
    /// epoch past: it stays set aside, marked to be sealed again. Whether
    /// it does, its sender's still to seal again: not when another client
    /// of the home kept it already (as its chat was given up: that entry
    /// says not sent from now on), or its chat's state is gone.
    pub(crate) fn refused_as_stale(&self, refused: &InFlight, relay_epoch: u64) -> Result<bool, Failure> {
        let given_up = unsent::settle(&self.locked, self.in_chat(&refused.chat), &refused.sent, Became::NeverSent)?;
        if given_up {
            self.take_set_aside(&refused.chat, refused.ciphertext())?;
            self.flush()?;
            return Ok(false);
        }
        let ciphertext = refused.ciphertext();
        let marked = self.states.change(&refused.chat, |state| {
            let sent = state.unordered.iter_mut().find(|sent| sent.ciphertext == ciphertext)?;
            sent.posting = Posting::SealAgain { relay_epoch };
            Some(())
        })?;
        self.flush()?;
        Ok(marked.flatten().is_some())
    }

    /// Seals `text` (from `origin`) again in place of `old`, which the
    /// chat relay refused as stale: once this home's state reaches the
    /// epoch the relay said it was in (a home's never passes the relay's,
    /// which orders every commit it takes, so this comes as the home takes
    /// what the relay holds for it; a home that falls behind or is put out
    /// gives the chat up, and `old` with it), the new seal set aside and
    /// the old one taken out in one write.
    pub(crate) fn seal_again(
        &self,
        old: &InFlight,
        text: Text,
        origin: Option<Origin>,
    ) -> Result<SealedAgain, Failure> {
        let Some(mut held) = self.held()? else { return Ok(SealedAgain::Sealed(Sealed::NotInChat)) };
        let Some(relay_epoch) = self.still_to_seal_again(&held, old)? else { return Ok(SealedAgain::Settled) };
        if held.chat.epoch() < relay_epoch {
            return Ok(SealedAgain::NotYet);
        }
        let Some(sent) = self.sealed(&mut held, text, origin)? else {
            return Ok(SealedAgain::Sealed(Sealed::ChangeWaits));
        };
        let sent = self.set_aside(&held, sent, old.sent.by);
        self.replace(&held.id, &old.sent, sent.clone())?;
        self.flush()?;
        Ok(SealedAgain::Sealed(Sealed::Ciphertext(InFlight { chat: held.id, sent })))
    }

    /// The chat relay's epoch when it refused `old`, if `old` is still set
    /// aside in `held`, to be sealed again.
    fn still_to_seal_again(&self, held: &Held, old: &InFlight) -> Result<Option<u64>, Failure> {
        let in_chat = self.in_chat(&held.id);
        if old.chat != held.id || unsent::settle(&self.locked, in_chat, &old.sent, Became::NeverSent)? {
            return Ok(None);
        }
        let ciphertext = old.ciphertext();
        let found = self.states.read(&held.id, |state| {
            state.unordered.iter().filter(|sent| sent.ciphertext == ciphertext).find_map(|sent| match sent.posting {
                Posting::SealAgain { relay_epoch } => Some(relay_epoch),
                Posting::AsSealed => None,
            })
        });
        Ok(found?.flatten())
    }

    /// Sealing `old` again is given up (the chat stayed busy, and its
    /// sender says so): it is set aside no more.
    pub(crate) fn seal_again_given_up(&self, old: &InFlight) -> Result<(), Failure> {
        self.take_set_aside(&old.chat, old.ciphertext())?;
        unsent::settle(&self.locked, self.in_chat(&old.chat), &old.sent, Became::NeverSent)?;
        self.flush()
    }

    /// What clients of the home that ended left to seal again, sealed
    /// again now that the chat reached the relay's epoch, each set aside in its
    /// place (still theirs, so any client settles it): the messages to
    /// post. Those that can't be sealed yet (a change waits) wait.
    pub(crate) fn seal_again_left(&self, held: &mut Held) -> Result<Vec<InFlight>, Failure> {
        let mut sealed_again = Vec::new();
        for old in self.left_to_seal_again(held)? {
            let (text, origin) = written(&held.id, &old)?;
            let Some(sent) = self.sealed(held, text, origin)? else { break };
            let sent = self.set_aside(held, sent, old.by);
            self.replace(&held.id, &old, sent.clone())?;
            sealed_again.push(InFlight { chat: held.id.clone(), sent });
        }
        self.flush()?;
        Ok(sealed_again)
    }

    /// The messages set aside in `held` to be sealed again whose clients
    /// ended, once its epoch reached the relay's when it refused them.
    fn left_to_seal_again(&self, held: &Held) -> Result<Vec<Unordered>, Failure> {
        let epoch = held.chat.epoch();
        let set_aside = self.states.read(&held.id, |state| state.unordered.clone())?.unwrap_or_default();
        let mut left = Vec::new();
        let reached =
            |sent: &Unordered| matches!(sent.posting, Posting::SealAgain { relay_epoch } if epoch >= relay_epoch);
        for sent in set_aside.into_iter().filter(reached) {
            if !clients::is_running(&self.locked, sent.by)? {
                left.push(sent);
            }
        }
        Ok(left)
    }

    /// What the machine's answer to `sealed_again`, sealed again for a
    /// client that ended, showed is kept: ordered, kept at its place;
    /// refused as stale, marked to be sealed again; otherwise, left as it
    /// is ([`Heard::Unknown`]).
    pub(crate) fn sealed_again_heard(&self, sealed_again: &InFlight, heard: Heard) -> Result<(), Failure> {
        match heard {
            Heard::Ordered(posted) => self.ordered(sealed_again, posted),
            Heard::Stale(relay_epoch) => self.refused_as_stale(sealed_again, relay_epoch).map(|_| ()),
            Heard::Unknown => Ok(()),
        }
    }

    /// `new` set aside in the place of `old`, in the chat `chat`.
    fn replace(&self, chat: &[u8], old: &Unordered, new: Unordered) -> Result<(), Failure> {
        self.change(chat, |state| {
            state.unordered.retain(|sent| sent.ciphertext != old.ciphertext);
            state.unordered.push(new);
        })
    }
}

/// What the machine's answer to a message sealed again for a client that
/// ended shows.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// It ordered it there.
    Ordered(Posted),
    /// It refused it as stale, being in this epoch: sealed again once
    /// this home's state is too.
    Stale(u64),
    /// Nothing that shows whether it took it: no answer, or a refusal. A
    /// message a client that ended left is any client's of the home to
    /// post, and another may post the same bytes as this one is refused,
    /// and have them taken. It stays set aside, settled by what comes of
    /// it: its echo or answer, or a change past its epoch (taken in
    /// order, which shows it never was).
    Unknown,
}

pub(crate) fn heard(answer: &Result<Result<Posted, Refusal>, Error>) -> Heard {
    match answer {
        Ok(Ok(posted)) => Heard::Ordered(*posted),
        Ok(Err(refusal)) => refusal.seal_again_in().map_or(Heard::Unknown, Heard::Stale),
        Err(_) => Heard::Unknown,
    }
}

/// What `sent` said, and where it was written, to seal it again.
fn written(chat: &[u8], sent: &Unordered) -> Result<(Text, Option<Origin>), Failure> {
    let message = sent.sealed_message(chat)?;
    Ok((message.text().clone(), message.origin().cloned()))
}
