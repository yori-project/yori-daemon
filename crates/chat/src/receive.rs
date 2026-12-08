//! Taking what the relay passes on: other devices' messages, proposals,
//! and commits, this device's own among them.

use crate::chat::Chat;
use crate::error::{Error, Refusal, refused};
use crate::message::ChatMessage;
use crate::outcome::{self, Commit, Proposal};
use crate::roster;
use crate::store::SentCounters;
use mls_rs::group::{CommitEffect, CommitMessageDescription, ContentType, ProposalMessageDescription, ReceivedMessage};
use mls_rs::{GroupStateStorage, KeyPackageStorage, MlsMessage, MlsMessageDescription};

/// What was taken from the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// A message from another device, checked: the device MLS says sent
    /// it signed it. The sender is looked up among the devices in the
    /// chat now, so a message that arrives after its sender was removed
    /// is refused.
    Message(ChatMessage),
    /// A change someone asked for. Nothing can be sent until a commit is
    /// ordered: commit at once ([`Chat::commit`]).
    Proposal(Proposal),
    /// A commit was applied: the chat is in its next epoch.
    Commit { commit: Commit, own: OwnCommit },
    /// A commit removed this device: it reads nothing sent from here on.
    Removed(Commit),
}

/// What an applied commit meant for the commit this device had waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnCommit {
    /// This device had none waiting.
    NoneWaiting,
    /// It is the one that was applied.
    Applied,
    /// Another's was ordered first, and this device's is gone: build the
    /// change again, if it is still wanted.
    Dropped,
}

impl<G, K, N> Chat<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
    N: SentCounters + Clone,
{
    /// Takes one thing the relay passed on. A refusal changes nothing of
    /// who is in the chat or its epoch. What was taken is in the store
    /// before it is returned; if the store refuses it, this `Chat` is
    /// ahead of its store and done ([`Error::StoreBehind`] from here
    /// on): load the chat again and take the same bytes again.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Received, Error> {
        self.usable()?;
        let message = MlsMessage::from_bytes(bytes).map_err(|_| Refusal::Malformed)?;
        let had_waiting = self.group.has_pending_commit();
        // No time is given: what the relay ordered is taken whatever this
        // device's clock says, or a clock that is off would leave it
        // behind the chat for good. The device that adds checks a key
        // package's lifetime, and so does the relay.
        let taken = self.group.process_incoming_message(message).map_err(refused)?;
        self.write()?;
        match taken {
            ReceivedMessage::ApplicationMessage(sealed) => {
                let sender = roster::device_at(&self.group.roster(), sealed.sender_index);
                let sender = sender.map_err(|_| Refusal::SenderGone)?;
                Ok(Received::Message(ChatMessage::from_sealed_bytes(self.id(), sender, sealed.data())?))
            }
            ReceivedMessage::Proposal(proposal) => self.proposal(&proposal).map(Received::Proposal),
            ReceivedMessage::Commit(commit) => self.commit_taken(&commit, had_waiting),
            _ => Err(Refusal::Malformed.into()),
        }
    }

    /// Whether `bytes` are, by what they say of themselves, a commit of
    /// this chat made for this device's epoch or a later one: checked or
    /// not. A relay
    /// passes only the commit it ordered for an epoch, so one of these
    /// that this device can't take is a change it can't follow the chat
    /// without, ever.
    pub fn is_current_commit(&self, bytes: &[u8]) -> bool {
        let Ok(message) = MlsMessage::from_bytes(bytes) else { return false };
        match message.description() {
            MlsMessageDescription::PublicProtocolMessage { group_id, content_type, epoch_id, .. }
            | MlsMessageDescription::PrivateProtocolMessage { group_id, content_type, epoch_id } => {
                group_id == self.id().as_bytes() && content_type == ContentType::Commit && epoch_id >= self.epoch()
            }
            _ => false,
        }
    }

    /// Whether `bytes` are, by what they say of themselves, of this chat
    /// and of a later epoch than this device's: something it was passed
    /// after it missed a commit, which it can never take.
    pub fn is_of_a_later_epoch(&self, bytes: &[u8]) -> bool {
        let Ok(message) = MlsMessage::from_bytes(bytes) else { return false };
        match message.description() {
            MlsMessageDescription::PublicProtocolMessage { group_id, epoch_id, .. }
            | MlsMessageDescription::PrivateProtocolMessage { group_id, epoch_id, .. } => {
                group_id == self.id().as_bytes() && epoch_id > self.epoch()
            }
            _ => false,
        }
    }

    fn proposal(&self, description: &ProposalMessageDescription) -> Result<Proposal, Error> {
        outcome::proposal_taken(description, &self.group.roster())
    }

    fn commit_taken(&self, description: &CommitMessageDescription, had_waiting: bool) -> Result<Received, Error> {
        let commit = outcome::commit(description)?;
        if matches!(description.effect, CommitEffect::Removed { .. }) {
            return Ok(Received::Removed(commit));
        }
        let own = match had_waiting {
            false => OwnCommit::NoneWaiting,
            true if commit.by == self.home.device => OwnCommit::Applied,
            true => OwnCommit::Dropped,
        };
        Ok(Received::Commit { commit, own })
    }
}
