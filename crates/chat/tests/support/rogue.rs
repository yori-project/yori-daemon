//! Devices and a relay that don't play by the chat's rules: the MLS
//! library used directly, with an identity check that checks nothing
//! and the library's default rules, as a changed client or a compromised
//! machine could. They speak this crate's formats, written out here by
//! hand: a credential is the device key then its signature, a key is its
//! secret then its public half, a piece of history as `piece.rs` signs
//! it.

use super::flaky::FlakyGroups;
use super::lax::LaxIdentities;
use super::{Person, RelaySide, START};
use ed25519_dalek::{Signer as _, SigningKey};
use mls_rs::client_builder::{
    BaseConfig, ClientBuilder, WithCryptoProvider, WithGroupStateStorage, WithIdentityProvider, WithMlsRules,
};
use mls_rs::extension::built_in::ExternalSendersExt;
use mls_rs::external_client::builder::{self as external, ExternalBaseConfig};
use mls_rs::external_client::{ExternalClient, ExternalGroup};
use mls_rs::identity::SigningIdentity;
use mls_rs::identity::basic::BasicCredential;
use mls_rs::mls_rs_codec::MlsEncode as _;
use mls_rs::mls_rules::DefaultMlsRules;
use mls_rs::time::MlsTime;
use mls_rs::{CipherSuite, Client, ExtensionList, Group, MlsMessage};
use mls_rs_crypto_rustcrypto::RustCryptoProvider;
use yori_chat::{ChatId, ChatKey};
use yori_net::{DeviceKey, PublicKey, Secret};

pub type RogueConfig = WithMlsRules<
    DefaultMlsRules,
    WithIdentityProvider<
        LaxIdentities,
        WithCryptoProvider<RustCryptoProvider, WithGroupStateStorage<FlakyGroups, BaseConfig>>,
    >,
>;
pub type RogueGroup = Group<RogueConfig>;
type RogueRelayConfig =
    external::WithIdentityProvider<LaxIdentities, external::WithCryptoProvider<RustCryptoProvider, ExternalBaseConfig>>;
pub type RogueRelayGroup = ExternalGroup<RogueRelayConfig>;

const SUITE: CipherSuite = CipherSuite::CURVE25519_CHACHA;

/// A device whose client checks nothing.
pub struct Rogue {
    client: Client<RogueConfig>,
}

impl Rogue {
    /// A rogue with the keys of `person`: their client, changed to
    /// check nothing and to follow the library's default rules.
    pub fn with_keys_of(person: &Person) -> Rogue {
        Rogue::with_rules_and_keys_of(DefaultMlsRules::new(), person)
    }

    /// The same, with rules of the rogue's choosing.
    pub fn with_rules_and_keys_of(rules: DefaultMlsRules, person: &Person) -> Rogue {
        let chat_key = ChatKey::from_secret(&person.chat_secret).unwrap();
        let bound = person.home.device().to_bytes();
        let identity = identity(&bound[..32], &bound[64..], &chat_key.public());
        Rogue { client: client(identity, &chat_key, person.stores.groups.clone()).mls_rules(rules).build() }
    }

    /// A key package that names `victim`'s device, with a chat key of
    /// the rogue's own that `victim`'s device key never signed: the
    /// signature in it is another device's.
    pub fn key_package_naming(victim: &PublicKey) -> Vec<u8> {
        let chat_key = ChatKey::generate().unwrap();
        let other_device = DeviceKey::generate().unwrap();
        let bound = chat_key.bind(&other_device).to_bytes();
        let forged = identity(victim.as_bytes(), &bound[64..], &chat_key.public());
        let client = client(forged, &chat_key, FlakyGroups::default()).build();
        // Made at the tests' time, so only its binding is wrong.
        let now = Some(MlsTime::from(START / 1000));
        let package = client.generate_key_package_message(Default::default(), Default::default(), now);
        package.unwrap().to_bytes().unwrap()
    }

    /// A chat of the rogue's own making with an id of its choosing,
    /// naming `relay` as its relay.
    pub fn start_chat(&self, id: &ChatId, relay: &RelaySide) -> RogueGroup {
        let mut context = ExtensionList::new();
        context.set_from(ExternalSendersExt::new(vec![relay_identity(relay)])).unwrap();
        self.client.create_group_with_id(id.as_bytes().to_vec(), context, Default::default(), None).unwrap()
    }

    /// Itself as a newcomer nobody proposed, from a chat's public state.
    pub fn commit_from_outside(&self, public_state: &[u8]) -> Vec<u8> {
        let info = MlsMessage::from_bytes(public_state).unwrap();
        self.client.commit_external(info).unwrap().1.to_bytes().unwrap()
    }

    /// Its own request to be added, from a chat's public state.
    pub fn ask_to_be_added(&self, public_state: &[u8]) -> Vec<u8> {
        let info = MlsMessage::from_bytes(public_state).unwrap();
        let now = Some(MlsTime::from(START / 1000));
        let ask =
            self.client.external_add_proposal(&info, None, Vec::new(), Default::default(), Default::default(), now);
        ask.unwrap().to_bytes().unwrap()
    }

    /// The chat as the person's honest client left it in their store.
    pub fn load(&self, id: &ChatId) -> RogueGroup {
        self.client.load_group(id.as_bytes()).unwrap()
    }
}

/// What history is sealed under, as `seal.rs` has it.
const HISTORY_COMPONENT: u32 = 0x00F0_0001;

/// A piece of history as someone signs it, written out by hand: who
/// signs, which device the piece names as its sealer, and where it says
/// it goes.
pub struct PieceBy<'a> {
    pub signer: &'a Person,
    pub named: PublicKey,
    pub newcomer: PublicKey,
    pub epoch: u64,
    pub index: u16,
    pub total: u16,
}

/// The piece, signed, before it is sealed: `messages` are kept messages'
/// bytes.
pub fn piece(by: &PieceBy<'_>, id: &ChatId, messages: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = messages.iter().flat_map(|m| [&(m.len() as u16).to_be_bytes()[..], m].concat()).collect();
    let place = [&by.epoch.to_be_bytes()[..], &by.index.to_be_bytes(), &by.total.to_be_bytes()].concat();
    let id_len = (id.as_bytes().len() as u64).to_be_bytes();
    let signed: [&[u8]; 7] = [
        b"yori chat history piece v1\0",
        &id_len,
        id.as_bytes(),
        by.named.as_bytes(),
        by.newcomer.as_bytes(),
        &place,
        &body,
    ];
    let signature = SigningKey::from_bytes(by.signer.chat_secret.expose()).sign(&signed.concat());
    [&by.named.as_bytes()[..], &place, &signature.to_bytes(), &body].concat()
}

/// `plain` sealed to the device `to`, as history is.
pub fn seal_to(group: &RogueGroup, to: &PublicKey, id: &ChatId, plain: &[u8]) -> Vec<u8> {
    let sealed =
        group.safe_encrypt_with_context_to_recipient(leaf_of(group, to), HISTORY_COMPONENT, id.as_bytes(), None, plain);
    sealed.unwrap().mls_encode_to_vec().unwrap()
}

/// A relay as a chat names it.
pub fn relay_identity(relay: &RelaySide) -> SigningIdentity {
    let bound = relay.identity.to_bytes();
    identity(&bound[..32], &bound[64..], &relay.key.public())
}

/// The relay's machine, compromised: its relay key used with the
/// library directly.
pub fn rogue_relay(relay: &RelaySide, public_state: &[u8]) -> RogueRelayGroup {
    let identity = relay_identity(relay);
    let client = ExternalClient::builder()
        .crypto_provider(RustCryptoProvider::new())
        .identity_provider(LaxIdentities)
        .cache_proposals(true)
        .signer(mls_secret(&relay.key.secret(), &relay.key.public()), identity)
        .build();
    client.observe_group(MlsMessage::from_bytes(public_state).unwrap(), None, None).unwrap()
}

/// The leaf of the device with this device key.
pub fn leaf_of(group: &RogueGroup, device: &PublicKey) -> u32 {
    let named = |identity: &SigningIdentity| {
        identity.credential.as_basic().unwrap().identifier()[..32] == device.as_bytes()[..]
    };
    group.roster().members_iter().find(|member| named(&member.signing_identity)).unwrap().index
}

fn client(identity: SigningIdentity, chat_key: &ChatKey, groups: FlakyGroups) -> ClientBuilder<RogueConfig> {
    Client::builder()
        .group_state_storage(groups)
        .crypto_provider(RustCryptoProvider::new())
        .identity_provider(LaxIdentities)
        .mls_rules(DefaultMlsRules::new())
        .signing_identity(identity, mls_secret(&chat_key.secret(), &chat_key.public()), SUITE)
}

fn identity(device: &[u8], signature: &[u8], key: &PublicKey) -> SigningIdentity {
    let credential = BasicCredential::new([device, signature].concat()).into_credential();
    SigningIdentity::new(credential, key.as_bytes().to_vec().into())
}

fn mls_secret(secret: &Secret<[u8; 32]>, public: &PublicKey) -> mls_rs::crypto::SignatureSecretKey {
    [&secret.expose()[..], public.as_bytes()].concat().into()
}
