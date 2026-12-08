//! A device's client, changed to use the MLS library directly, as anyone
//! could change theirs: on its own chat state, chat key and bound
//! identity, with rules of its choosing and an identity check that takes
//! any credential, it makes what an honest client never posts. It
//! speaks `yori-chat`'s formats, written out here by hand: a credential
//! is the device key then its signature, a key is its secret then its
//! public half.

use super::person::Person;
use mls_rs::client_builder::{
    BaseConfig, WithCryptoProvider, WithGroupStateStorage, WithIdentityProvider, WithMlsRules,
};
use mls_rs::extension::built_in::ExternalSendersExt;
use mls_rs::identity::SigningIdentity;
use mls_rs::identity::basic::{BasicCredential, BasicIdentityProvider};
use mls_rs::mls_rules::DefaultMlsRules;
use mls_rs::{CipherSuite, Client, ExtensionList, Group};
use mls_rs_crypto_rustcrypto::RustCryptoProvider;
use yori_chat::store::MemoryGroups;
use yori_chat::{ChatKey, RelayIdentity};
use yori_net::PublicKey;

type RogueConfig = WithMlsRules<
    DefaultMlsRules,
    WithIdentityProvider<
        BasicIdentityProvider,
        WithCryptoProvider<RustCryptoProvider, WithGroupStateStorage<MemoryGroups, BaseConfig>>,
    >,
>;
pub type RogueGroup = Group<RogueConfig>;

/// The suite every chat is made with.
const SUITE: CipherSuite = CipherSuite::CURVE25519_CHACHA;

/// `person`'s chat as their honest client last stored it, in their
/// client changed to follow `rules`. What it does stays in its memory:
/// nothing writes it back to the store, so the honest client goes on
/// from where it was.
pub fn rogue_chat(person: &Person, rules: DefaultMlsRules) -> RogueGroup {
    let id = person.chat.as_ref().expect("in the chat").id();
    let bound = person.bound().to_bytes();
    let chat_key = ChatKey::from_secret(&person.chat_secret).unwrap();
    let secret = [&chat_key.secret().expose()[..], chat_key.public().as_bytes()].concat();
    let client = Client::builder()
        .group_state_storage(person.stores.groups.clone())
        .crypto_provider(RustCryptoProvider::new())
        .identity_provider(BasicIdentityProvider::new())
        .mls_rules(rules)
        .signing_identity(identity(&bound[..32], &bound[64..], &chat_key.public()), secret.into(), SUITE)
        .build();
    client.load_group(id.as_bytes()).unwrap()
}

/// The leaf of the device with this device key.
pub fn leaf_of(group: &RogueGroup, device: &PublicKey) -> u32 {
    let named = |identity: &SigningIdentity| {
        identity.credential.as_basic().unwrap().identifier()[..32] == device.as_bytes()[..]
    };
    group.roster().members_iter().find(|member| named(&member.signing_identity)).unwrap().index
}

/// A chat's extensions with `relay` as the one that may ask for changes.
pub fn naming_relay(relay: &RelayIdentity) -> ExtensionList {
    let bound = relay.to_bytes();
    let sender = identity(&bound[..32], &bound[64..], relay.relay_key());
    let mut extensions = ExtensionList::new();
    extensions.set_from(ExternalSendersExt::new(vec![sender])).unwrap();
    extensions
}

fn identity(device: &[u8], signature: &[u8], key: &PublicKey) -> SigningIdentity {
    let credential = BasicCredential::new([device, signature].concat()).into_credential();
    SigningIdentity::new(credential, key.as_bytes().to_vec().into())
}
