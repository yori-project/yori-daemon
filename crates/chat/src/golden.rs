//! This crate's own signed layouts as 0.1.1 makes them, kept as they are
//! (a change is a new label, never these bytes), held to golden bytes
//! (`golden/0.1.1/`): a key bound for each use, a message with an origin
//! and one without, and a piece of history holding both, each made from
//! fixed keys (Ed25519 signs alike every time) and read back. And a key
//! package and its secrets, the group library's own encoding, which no
//! fixed key makes alike (the library draws its keys anew): captured once
//! and read back by the library to the same bytes, and a new one held to
//! the same layout, so a library that encodes them otherwise is caught.

use crate::binding::{Binding, KeyUse};
use crate::home::SUITE;
use crate::message::{ChatMessage, Draft};
use crate::piece::{self, Place, Sealing};
use crate::store::{key_package_from_bytes, key_package_to_bytes};
use crate::{ChatId, ChatKey, Clock, Device, Home, MemoryStores, Origin, Text, Time};
use mls_rs::{CipherSuite, MlsMessage, ProtocolVersion, WireFormat};
use std::sync::Arc;
use yori_golden::GoldenFolder;
use yori_net::{DeviceKey, PublicKey, Secret};

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

#[test]
fn as_is_a_key_bound_for_each_use() {
    let (device_key, key) = (device_key(), chat_key());
    for (key_use, file) in [(KeyUse::Chat, "binding/chat.bin"), (KeyUse::Relay, "binding/relay.bin")] {
        let binding = Binding::sign(&device_key, key.public(), key_use);
        golden().check(file, &binding.to_bytes());
        let read = Binding::from_bytes(&golden().read(file), key_use).expect("a binding");
        assert!(read == binding, "{file}: read otherwise");
    }
}

#[test]
fn as_is_a_message_with_and_without_an_origin() {
    let chat = chat();
    for (file, message) in
        [("message/with-origin.bin", messages()[0].clone()), ("message/without-origin.bin", messages()[1].clone())]
    {
        golden().check(file, &message.to_bytes());
        assert_eq!(ChatMessage::from_bytes(&chat, &golden().read(file)), Ok(message), "{file}: read otherwise");
    }
}

#[test]
fn as_is_a_piece_of_history() {
    const FILE: &str = "piece/piece.bin";
    let (chat, key, sealer, newcomer) = (chat(), chat_key(), device(), newcomer());
    let sealing = Sealing { chat: &chat, sealer: &sealer, newcomer: &newcomer };
    let [body] = &piece::bodies(&messages())[..] else { panic!("one piece") };
    let place = Place { epoch: u64::MAX - 1, index: u16::MAX - 1, total: u16::MAX };
    golden().check(FILE, &piece::signed(&sealing, key.keypair(), place, body));
    let read = piece::read(&chat, &newcomer, &[sealer], &golden().read(FILE)).expect("the piece");
    assert_eq!((read.sealed_by, read.place, read.messages), (sealer, place, messages()), "read otherwise");
}

/// The key package as it is sent, and its secrets as a home keeps them:
/// each read back by the library and encoded again to the same bytes.
#[test]
fn as_is_a_key_package_and_its_secrets() {
    let package = golden().read(PACKAGE_FILE);
    let read = MlsMessage::from_bytes(&package).expect("a key package message");
    let key_package = read.as_key_package().expect("a key package");
    assert_eq!((key_package.version(), key_package.cipher_suite()), (ProtocolVersion::MLS_10, SUITE), "another kind");
    assert_eq!(read.to_bytes().expect("encoding"), package, "the library encodes the key package otherwise");
    let secrets = golden().read(SECRETS_FILE);
    let read = key_package_from_bytes(&secrets).expect("its secrets");
    assert_eq!(key_package_to_bytes(&read).expect("encoding"), secrets, "the library encodes the secrets otherwise");
}

/// A key package made now, and its secrets: written as the golden files
/// with `YORI_GOLDEN=write`, else laid out as they are.
#[test]
fn release_makes_a_key_package() {
    let stores = MemoryStores::default();
    let home = Home::new(chat_key(), device(), stores.clone(), Arc::new(Fixed)).expect("a home");
    let package = home.key_package().expect("a key package");
    let [(_, secrets)] = &stores.key_packages.key_packages()[..] else { panic!("one key package's secrets") };
    let secrets = key_package_to_bytes(secrets).expect("encoding");
    golden().check_layout(PACKAGE_FILE, &package, package_layout);
    golden().check_layout(SECRETS_FILE, &secrets, <[u8]>::len);
}

const PACKAGE_FILE: &str = "key-package/package.bin";
const SECRETS_FILE: &str = "key-package/secrets.bin";

/// What every key package of one home shares: its length, how it is
/// sent, its protocol version and its cipher suite.
fn package_layout(bytes: &[u8]) -> (usize, WireFormat, ProtocolVersion, CipherSuite) {
    let message = MlsMessage::from_bytes(bytes).expect("a key package message");
    let package = message.as_key_package().expect("a key package");
    (bytes.len(), message.wire_format(), package.version(), package.cipher_suite())
}

/// The device key the bindings are made with: a fixed one, as
/// `device.key` holds it.
const DEVICE_KEY: &str = "-----BEGIN PRIVATE KEY-----
MFECAQEwBQYDK2VwBCIEIAUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUF
gSEAbnoc3Smwt4/ROvTFWY/v9O8qlxZuPKby5Pv8zYBQW/E=
-----END PRIVATE KEY-----
";

fn device_key() -> DeviceKey {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let home = std::env::temp_dir().join(format!("yori-chat-golden-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&home).expect("a scratch home");
    std::fs::write(yori_net::key::key_file(&home), DEVICE_KEY).expect("writing device.key");
    let key = yori_net::key::load(&home).expect("the fixed device key");
    std::fs::remove_dir_all(&home).expect("removing the scratch home");
    key
}

fn chat_key() -> ChatKey {
    ChatKey::from_secret(&Secret::new([7; 32])).expect("the fixed chat key")
}

fn device() -> Device {
    chat_key().bind(&device_key())
}

/// The device a piece is sealed for.
fn newcomer() -> PublicKey {
    ChatKey::from_secret(&Secret::new([9; 32])).expect("a key").public()
}

fn chat() -> ChatId {
    ChatId::from_bytes(vec![0xc4; 32])
}

/// A message with an origin, then one without.
fn messages() -> Vec<ChatMessage> {
    let (chat, key) = (chat(), chat_key());
    let draft = |counter, origin| Draft {
        counter,
        sent_at: Time::from_unix_millis(1_765_000_000_000),
        text: Text::new("cargo test passes").expect("a text"),
        origin,
    };
    let sign = |draft| ChatMessage::sign(&chat, key.keypair(), device(), draft);
    vec![sign(draft(u64::MAX - 1, Origin::new("api/1"))), sign(draft(u64::MAX, None))]
}

/// A clock at a fixed time.
struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> Time {
        Time::from_unix_millis(1_765_000_000_000)
    }
}
