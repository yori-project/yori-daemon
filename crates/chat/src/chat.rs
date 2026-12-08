//! One chat as a device in it holds it: who is in it,
//! and sending. Changing who is in it is in [`crate::change`], taking
//! what others sent in [`crate::receive`], passing its history on to a
//! newcomer in [`crate::seal`].
//!
//! Whatever leaves a `Chat` as bytes for others leaves only after the
//! state that made it is in the store: sealing twice from one stored
//! state would use one key twice.

use crate::device::Device;
use crate::error::{Error, failed, mls_failed, store_failed};
use crate::home::{HomeParts, MemberConfig};
use crate::id::ChatId;
use crate::message::{ChatMessage, Draft};
use crate::open::OpenChat;
use crate::origin::Origin;
use crate::roster;
use crate::store::SentCounters;
use crate::text::Text;
use crate::time::Time;
use mls_rs::{Group, GroupStateStorage, KeyPackageStorage};

/// A chat of this home's, open. Dropping it closes it; its state is in
/// the store.
pub struct Chat<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
{
    pub(crate) group: Group<MemberConfig<G, K>>,
    pub(crate) id: ChatId,
    pub(crate) home: HomeParts<N>,
    /// Set when a write failed: see [`Chat::write`].
    behind: bool,
    _open: OpenChat,
}

/// A message this device sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    /// What goes to the relay, for every other device.
    pub ciphertext: Vec<u8>,
    /// The message, to keep: a device can't open its own ciphertext.
    pub message: ChatMessage,
}

impl<G, K, N> Chat<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
    N: SentCounters + Clone,
{
    pub(crate) fn new(group: Group<MemberConfig<G, K>>, home: HomeParts<N>, open: OpenChat) -> Self {
        let id = ChatId::from_bytes(group.group_id().to_vec());
        Chat { group, id, home, behind: false, _open: open }
    }

    pub fn id(&self) -> &ChatId {
        &self.id
    }

    /// How many commits the chat has had: every device and the relay
    /// agree on it.
    pub fn epoch(&self) -> u64 {
        self.group.current_epoch()
    }

    /// The devices in the chat, this one among them.
    pub fn devices(&self) -> Result<Vec<Device>, Error> {
        roster::devices(&self.group.roster())
    }

    /// The chat's public state: what a relay starts following it from
    /// ([`crate::ChatRelay::observe`]). It holds every device's keys in the
    /// clear and no key that opens a message.
    pub fn public_state(&self) -> Result<Vec<u8>, Error> {
        self.group.group_info_message(true).and_then(|info| info.to_bytes()).map_err(failed)
    }

    /// Seals `text` for every other device in the chat, signed inside by
    /// this home's chat key with its next counter and its clock's time.
    /// [`Error::CommitRequired`] while a proposal waits.
    pub fn send(&mut self, text: Text) -> Result<Sent, Error> {
        self.seal(text, None)
    }

    /// [`Chat::send`], saying where it was written: `origin` is signed
    /// with it.
    pub fn send_from(&mut self, origin: Origin, text: Text) -> Result<Sent, Error> {
        self.seal(text, Some(origin))
    }

    fn seal(&mut self, text: Text, origin: Option<Origin>) -> Result<Sent, Error> {
        self.usable()?;
        if self.group.commit_required() {
            return Err(Error::CommitRequired);
        }
        let counter = match self.home.counters.last(&self.id).map_err(store_failed)? {
            Some(last) => last.checked_add(1).ok_or_else(|| mls_failed("no counter is left"))?,
            None => 0,
        };
        let draft = Draft { counter, sent_at: self.now(), text, origin };
        let message = ChatMessage::sign(&self.id, self.home.key.keypair(), self.home.device, draft);
        let sealed = self.group.encrypt_application_message(&message.sealed_bytes(), Vec::new()).map_err(failed)?;
        let ciphertext = sealed.to_bytes().map_err(failed)?;
        self.write()?;
        self.home.counters.record(&self.id, counter).map_err(store_failed)?;
        Ok(Sent { ciphertext, message })
    }

    pub(crate) fn now(&self) -> Time {
        self.home.clock.now()
    }

    /// Whether this `Chat` may still be used: not once a step of its
    /// couldn't be stored.
    pub(crate) fn usable(&self) -> Result<(), Error> {
        if self.behind { Err(Error::StoreBehind) } else { Ok(()) }
    }

    /// Puts the chat's state in the store. If the store refuses, what
    /// is in memory is ahead of it and may hold what the caller was
    /// never told (a commit applied, a key used): the `Chat` does
    /// nothing more, and the caller loads the chat again from the store.
    pub(crate) fn write(&mut self) -> Result<(), Error> {
        let written = self.group.write_to_storage().map_err(failed);
        self.behind = written.is_err();
        written
    }
}
