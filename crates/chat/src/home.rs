//! A home's side of its chats: its chat key, its
//! stores and its clock, from which chats are made, joined and opened
//! again.

use crate::binding::{Binding, KeyUse};
use crate::chat::Chat;
use crate::current_epoch::CurrentEpochOnly;
use crate::device::{Device, RelayIdentity};
use crate::error::{Error, Refusal, failed, mls_failed, refused, store_failed};
use crate::id::ChatId;
use crate::identity::BoundIdentities;
use crate::key::ChatKey;
use crate::open::OpenChats;
use crate::roster;
use crate::rules::ChatRules;
use crate::store::{SentCounters, Stores};
use crate::time::Clock;
use mls_rs::client_builder::{
    BaseConfig, MlsConfig, WithCryptoProvider, WithGroupStateStorage, WithIdentityProvider, WithKeyPackageRepo,
    WithMlsRules,
};
use mls_rs::error::IntoAnyError as _;
use mls_rs::extension::built_in::ExternalSendersExt;
use mls_rs::{CipherSuite, Client, ExtensionList, Group, GroupStateStorage, KeyPackageStorage, MlsMessage};
use mls_rs_crypto_rustcrypto::RustCryptoProvider;
use std::sync::Arc;
use yori_net::PublicKey;

/// The one cipher suite of chats:
/// `MLS_128_DHKEMX25519_CHACHA20POLY1305_SHA256_Ed25519`.
pub(crate) const SUITE: CipherSuite = CipherSuite::CURVE25519_CHACHA;

/// The MLS library as a home's chats use it: this crate's identity check
/// and rules, RustCrypto, and the stores given in.
pub(crate) type MemberConfig<G, K> = WithMlsRules<
    ChatRules,
    WithIdentityProvider<
        BoundIdentities,
        WithCryptoProvider<
            RustCryptoProvider,
            WithGroupStateStorage<CurrentEpochOnly<G>, WithKeyPackageRepo<K, BaseConfig>>,
        >,
    >,
>;

/// A home's chats: made, joined and opened here. One home has one of
/// these at a time for its stores (one client at a time, under a
/// lock that is the caller's).
pub struct Home<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
{
    client: Client<MemberConfig<G, K>>,
    key: Arc<ChatKey>,
    device: Device,
    counters: N,
    clock: Arc<dyn Clock>,
    open: OpenChats,
}

/// A chat just joined.
pub struct Joined<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
{
    pub chat: Chat<G, K, N>,
    /// The device whose commit added this home: the one its history is
    /// taken from ([`crate::History::from`]). If this home was let in by
    /// a device it knows, the caller checks this is that device.
    pub added_by: Device,
}

/// What every chat of a home shares with it.
pub(crate) struct HomeParts<N> {
    pub(crate) key: Arc<ChatKey>,
    pub(crate) device: Device,
    pub(crate) counters: N,
    pub(crate) clock: Arc<dyn Clock>,
}

impl<G, K, N> Home<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
    N: SentCounters + Clone,
{
    /// The home whose chat key is `key`, bound to its device as `device`
    /// says ([`ChatKey::bind`]).
    pub fn new(key: ChatKey, device: Device, stores: Stores<G, K, N>, clock: Arc<dyn Clock>) -> Result<Self, Error> {
        if *device.chat_key() != key.public() {
            return Err(Error::NotThisKey);
        }
        let client = Client::builder()
            .key_package_repo(stores.key_packages)
            .group_state_storage(CurrentEpochOnly(stores.groups))
            .crypto_provider(RustCryptoProvider::with_enabled_cipher_suites(vec![SUITE]))
            .identity_provider(BoundIdentities)
            .mls_rules(ChatRules)
            .signing_identity(device.binding().signing_identity(), key.keypair().mls_secret(), SUITE)
            .build();
        Ok(Home { client, key: Arc::new(key), device, counters: stores.counters, clock, open: OpenChats::default() })
    }

    /// This home as others in a chat see it.
    pub fn device(&self) -> &Device {
        &self.device
    }

    /// A key package: what the device that lets this home into a chat
    /// adds it with. Each is used once; its secrets are in the store
    /// before it is returned, and leave it when it is used to join.
    pub fn key_package(&self) -> Result<Vec<u8>, Error> {
        let now = Some(self.clock.now().mls());
        let package = self.client.generate_key_package_message(Default::default(), Default::default(), now);
        package.and_then(|package| package.to_bytes()).map_err(failed)
    }

    /// A new chat of this home alone, named `id`, relayed by `relay`: the
    /// only one that may ask the chat from outside to remove a device, for
    /// as long as the chat lives. Whoever relays it says what names it;
    /// one this home's store holds already is refused
    /// ([`Refusal::ChatAlreadyStored`]), so no chat takes another's place.
    pub fn create(&self, relay: &RelayIdentity, id: &ChatId) -> Result<Chat<G, K, N>, Error> {
        self.joinable(id.as_bytes())?;
        let mut context = ExtensionList::new();
        let senders = ExternalSendersExt::new(vec![relay.binding().signing_identity()]);
        context.set_from(senders).map_err(mls_failed)?;
        let now = Some(self.clock.now().mls());
        let group = self.client.create_group_with_id(id.as_bytes().to_vec(), context, Default::default(), now);
        self.opened(group.map_err(failed)?)
    }

    /// The chat a welcome lets this home into, if its relay is the
    /// machine with the device key `relay`, and the device that added
    /// this home. Every device in it and its relay are checked before
    /// anything is kept. Their key packages' lifetimes are not: a device
    /// added long ago is still in the chat.
    ///
    /// A welcome never takes the place of a chat this home has: one for
    /// an id the store holds is refused
    /// ([`Refusal::ChatAlreadyStored`]) before anything is written or
    /// the key package used. Whether a welcome is expected at all, and
    /// from whom, is the caller's to check.
    pub fn join(&self, welcome: &[u8], relay: &PublicKey) -> Result<Joined<G, K, N>, Error> {
        let welcome = MlsMessage::from_bytes(welcome).map_err(|_| Refusal::Malformed)?;
        let info = self.client.examine_welcome_message(&welcome).map_err(refused)?;
        self.joinable(&info.group_context().group_id)?;
        let (group, joined) = self.client.join_group(None, &welcome, None).map_err(refused)?;
        if relay_of(&group)?.device() != relay {
            return Err(Refusal::WrongRelay.into());
        }
        let added_by = roster::device_at(&group.roster(), joined.sender)?;
        Ok(Joined { chat: self.opened(group)?, added_by })
    }

    /// Refused unless a chat with the id `id` may be joined: one of a
    /// chat's length, that the store doesn't hold.
    fn joinable(&self, id: &[u8]) -> Result<(), Error> {
        ChatId::check_len(id)?;
        let stored = self.client.group_state_storage().state(id).map_err(|e| store_failed(e.into_any_error()))?;
        if stored.is_some() { Err(Refusal::ChatAlreadyStored.into()) } else { Ok(()) }
    }

    /// A chat of this home's from its store.
    pub fn load(&self, id: &ChatId) -> Result<Chat<G, K, N>, Error> {
        let open = self.open.open(id.clone())?;
        let group = self.client.load_group(id.as_bytes()).map_err(failed)?;
        Ok(Chat::new(group, self.parts(), open))
    }

    /// A chat made or joined just now, once its state is in the store.
    fn opened(&self, group: Group<MemberConfig<G, K>>) -> Result<Chat<G, K, N>, Error> {
        let open = self.open.open(ChatId::from_bytes(group.group_id().to_vec()))?;
        let mut chat = Chat::new(group, self.parts(), open);
        chat.write()?;
        Ok(chat)
    }

    fn parts(&self) -> HomeParts<N> {
        HomeParts {
            key: self.key.clone(),
            device: self.device,
            counters: self.counters.clone(),
            clock: self.clock.clone(),
        }
    }
}

/// The one relay a chat names.
fn relay_of<C: MlsConfig>(group: &Group<C>) -> Result<RelayIdentity, Error> {
    let senders = group.context().extensions.get_as::<ExternalSendersExt>().map_err(|_| Refusal::WrongRelay)?;
    let Some([relay]) = senders.as_ref().map(|senders| senders.allowed_senders()) else {
        return Err(Refusal::WrongRelay.into());
    };
    let binding = Binding::from_signing_identity(relay, KeyUse::Relay).map_err(Refusal::UnboundKey)?;
    Ok(RelayIdentity::bound(binding))
}
