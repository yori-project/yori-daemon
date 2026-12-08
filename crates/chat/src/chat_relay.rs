//! The relay's side of a chat: it follows the chat's public state, so it can
//! check each change, order commits one to an epoch, and ask for a device to be
//! removed. It sees who is in the chat and when that changes, and holds
//! no key that opens a message.

use crate::device::{Device, RelayIdentity};
use crate::error::{Error, Refusal, failed, refused};
use crate::home::SUITE;
use crate::id::ChatId;
use crate::identity::BoundIdentities;
use crate::key::RelayKey;
use crate::outcome::{self, Commit, Proposal};
use crate::roster;
use crate::rules::ChatRules;
use crate::time::Clock;
use mls_rs::extension::built_in::ExternalSendersExt;
use mls_rs::external_client::builder::{ExternalBaseConfig, WithCryptoProvider, WithIdentityProvider, WithMlsRules};
use mls_rs::external_client::{ExternalClient, ExternalGroup, ExternalReceivedMessage, ExternalSnapshot};
use mls_rs::group::{ContentType, ProposalMessageDescription};
use mls_rs::{MlsMessage, WireFormat};
use mls_rs_crypto_rustcrypto::RustCryptoProvider;
use std::sync::Arc;
use yori_net::PublicKey;

type RelayConfig = WithMlsRules<
    ChatRules,
    WithIdentityProvider<BoundIdentities, WithCryptoProvider<RustCryptoProvider, ExternalBaseConfig>>,
>;

/// One chat as its relay follows it. A clone follows it apart from the
/// original from then on: a relay builds a change on one and keeps it
/// only once the change is written.
#[derive(Clone)]
pub struct ChatRelay {
    group: ExternalGroup<RelayConfig>,
    clock: Arc<dyn Clock>,
}

/// What the relay took, and so passes on to every device in the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    /// A sealed message of this chat. The relay can't open it.
    Message,
    /// A change a device asked for. `state` is the relay's state with
    /// the request in it: a relay restored from an earlier state can't
    /// take the commit that carries it.
    Proposal { proposal: Proposal, state: Vec<u8> },
    /// The commit of its epoch: the chat is in its next one. `state` is
    /// the relay's state from here on ([`ChatRelay::state`]): keep it before
    /// the commit is passed on, or the relay falls behind the chat.
    Commit { commit: Commit, state: Vec<u8> },
}

/// A request the relay made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// For every device in the chat.
    pub request: Vec<u8>,
    /// The relay's state with the request in it: keep it before the
    /// request is passed on, or a relay restored from an earlier state
    /// can't take the commit that carries it.
    pub state: Vec<u8>,
}

impl ChatRelay {
    /// Starts following a chat from the public state a device in it gave
    /// ([`crate::Chat::public_state`]), if the chat names `identity` as
    /// its relay.
    pub fn observe(
        key: &RelayKey,
        identity: &RelayIdentity,
        public_state: &[u8],
        clock: Arc<dyn Clock>,
    ) -> Result<ChatRelay, Error> {
        let info = MlsMessage::from_bytes(public_state).map_err(|_| Refusal::Malformed)?;
        // As on joining, no lifetime is checked of the devices already in.
        let group = client(key, identity).observe_group(info, None, None).map_err(refused)?;
        ChatId::check_len(&group.group_context().group_id)?;
        let senders = group.group_context().extensions.get_as::<ExternalSendersExt>();
        let named = senders.ok().flatten().is_some_and(|senders| {
            senders.allowed_senders().iter().any(|sender| *sender == identity.binding().signing_identity())
        });
        if !named {
            return Err(Refusal::WrongRelay.into());
        }
        Ok(ChatRelay { group, clock })
    }

    /// The relay as [`ChatRelay::state`] kept it.
    pub fn restore(
        key: &RelayKey,
        identity: &RelayIdentity,
        state: &[u8],
        clock: Arc<dyn Clock>,
    ) -> Result<ChatRelay, Error> {
        let snapshot = ExternalSnapshot::from_bytes(state).map_err(|_| Refusal::Malformed)?;
        let group = client(key, identity).load_group(snapshot).map_err(failed)?;
        Ok(ChatRelay { group, clock })
    }

    /// What to keep of the relay, to have it again: the chat's public
    /// state and the proposals that wait.
    pub fn state(&self) -> Result<Vec<u8>, Error> {
        self.group.snapshot().to_bytes().map_err(failed)
    }

    pub fn id(&self) -> ChatId {
        ChatId::from_bytes(self.group.group_context().group_id.clone())
    }

    /// The epoch the next commit must be made for.
    pub fn epoch(&self) -> u64 {
        self.group.group_context().epoch
    }

    /// The devices in the chat.
    pub fn devices(&self) -> Result<Vec<Device>, Error> {
        roster::devices(&self.group.roster())
    }

    /// Whether `bytes` come sealed, by what they say of themselves: a
    /// message (or a change wrongly sealed), never a commit or a proposal.
    pub fn is_sealed(bytes: &[u8]) -> bool {
        MlsMessage::from_bytes(bytes).is_ok_and(|message| message.wire_format() == WireFormat::PrivateMessage)
    }

    /// Checks one thing a device sent for the chat. `Ok` is to pass it
    /// on to every device; a refusal passes nothing on and leaves the
    /// relay as it was. A commit that adds a key package outside its
    /// lifetime by the relay's clock is refused here, where a refusal
    /// leaves nobody behind. Of the commits made for one epoch the first is
    /// taken and the rest get [`Refusal::StaleEpoch`]: their authors take
    /// the first and build their change again. So does a message not sealed
    /// in the relay's epoch: every device takes it in that epoch, and one
    /// a commit let in holds no key of the epochs before (its author seals
    /// it again).
    pub fn take(&mut self, bytes: &[u8]) -> Result<Taken, Error> {
        let taken = self.take_if(bytes, Ok::<Taken, std::convert::Infallible>)?;
        Ok(taken.unwrap_or_else(|never| match never {}))
    }

    /// As [`ChatRelay::take`], kept only if `stands` lets what was taken
    /// stand (the caller's own rules: who may be in the chat, its
    /// bounds): when it refuses, the relay is as it was, and its refusal
    /// is returned. Nothing is rebuilt to get there: only a change (a
    /// commit or a proposal, which come unsealed) moves the relay on, and
    /// one is taken with the relay as it was kept aside until it stands;
    /// anything the library refuses moves nothing.
    pub fn take_if<T, E>(
        &mut self,
        bytes: &[u8],
        stands: impl FnOnce(Taken) -> Result<T, E>,
    ) -> Result<Result<T, E>, Error> {
        let message = MlsMessage::from_bytes(bytes).map_err(|_| Refusal::Malformed)?;
        let before = (message.wire_format() == WireFormat::PublicMessage).then(|| self.group.clone());
        match self.take_message(message).map(stands) {
            Ok(Ok(stood)) => Ok(Ok(stood)),
            refused => {
                if let Some(before) = before {
                    self.group = before;
                }
                refused
            }
        }
    }

    fn take_message(&mut self, message: MlsMessage) -> Result<Taken, Error> {
        let sealed_in = message.epoch();
        let now = self.clock.now().mls();
        let received = self.group.process_incoming_message_with_time(message, now).map_err(refused)?;
        let taken = self.taken(received)?;
        if taken == Taken::Message && sealed_in != Some(self.epoch()) {
            return Err(Refusal::StaleEpoch.into());
        }
        Ok(taken)
    }

    /// What the library made of a message, as what the relay does next.
    fn taken(&self, received: ExternalReceivedMessage) -> Result<Taken, Error> {
        match received {
            ExternalReceivedMessage::Ciphertext(ContentType::Application) => Ok(Taken::Message),
            ExternalReceivedMessage::Ciphertext(_) => Err(Refusal::SealedChange.into()),
            ExternalReceivedMessage::Proposal(proposal) => {
                Ok(Taken::Proposal { proposal: self.proposal(&proposal)?, state: self.state()? })
            }
            ExternalReceivedMessage::Commit(commit) => {
                Ok(Taken::Commit { commit: outcome::commit(&commit)?, state: self.state()? })
            }
            _ => Err(Refusal::Malformed.into()),
        }
    }

    /// A request, signed by the relay key, that the chat remove the
    /// device with this device key. It happens when a device in the chat
    /// commits it. A request dies with its epoch: when a commit without
    /// it is taken first, ask again.
    pub fn ask_removal(&mut self, device: &PublicKey) -> Result<Asked, Error> {
        let index = roster::index_of(&self.group.roster(), device)?;
        let proposal = self.group.propose_remove(index, Vec::new()).map_err(failed)?;
        Ok(Asked { request: proposal.to_bytes().map_err(failed)?, state: self.state()? })
    }

    fn proposal(&self, description: &ProposalMessageDescription) -> Result<Proposal, Error> {
        outcome::proposal_taken(description, &self.group.roster())
    }
}

/// The MLS library as a relay uses it: the same identity check and rules
/// as the devices in the chat, and the relay key to sign requests with.
fn client(key: &RelayKey, identity: &RelayIdentity) -> ExternalClient<RelayConfig> {
    ExternalClient::builder()
        .crypto_provider(RustCryptoProvider::with_enabled_cipher_suites(vec![SUITE]))
        .identity_provider(BoundIdentities)
        .mls_rules(ChatRules)
        .cache_proposals(true)
        .signer(key.keypair().mls_secret(), identity.binding().signing_identity())
        .build()
}
