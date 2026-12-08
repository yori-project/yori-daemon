//! What the chat tests share: people with in-memory homes, a relay, and
//! the steps that carry bytes between them as a session's machine would.

pub mod flaky;
pub mod lax;
pub mod rogue;

use flaky::FlakyGroups;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters};
use yori_chat::{
    Chat, ChatId, ChatKey, ChatMessage, ChatRelay, Clock, Home, Received, RelayIdentity, RelayKey, Stores, Taken,
};
use yori_chat::{Text, Time};
use yori_net::{DeviceKey, PublicKey, Secret};

pub type TestStores = Stores<FlakyGroups, InMemoryKeyPackageStorage, MemoryCounters>;
pub type TestHome = Home<FlakyGroups, InMemoryKeyPackageStorage, MemoryCounters>;
pub type TestChat = Chat<FlakyGroups, InMemoryKeyPackageStorage, MemoryCounters>;

/// 2026-11-17, in milliseconds: where every test's clock starts.
pub const START: u64 = 1_794_873_600_000;

/// A clock that moves only when a test moves it.
pub struct TestClock(AtomicU64);

impl TestClock {
    pub fn new() -> Arc<TestClock> {
        Arc::new(TestClock(AtomicU64::new(START)))
    }

    pub fn advance_days(&self, days: u64) {
        self.0.fetch_add(days * 24 * 60 * 60 * 1000, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Time {
        Time::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

/// Someone with a home: a device key, a chat key and stores in memory.
pub struct Person {
    pub device_key: DeviceKey,
    pub chat_secret: Secret<[u8; 32]>,
    pub stores: TestStores,
    pub clock: Arc<TestClock>,
    pub home: TestHome,
}

impl Person {
    pub fn new() -> Person {
        let device_key = DeviceKey::generate().unwrap();
        let chat_secret = ChatKey::generate().unwrap().secret();
        Person::with(device_key, chat_secret, TestStores::default(), TestClock::new())
    }

    fn with(device_key: DeviceKey, chat_secret: Secret<[u8; 32]>, stores: TestStores, clock: Arc<TestClock>) -> Person {
        let key = ChatKey::from_secret(&chat_secret).unwrap();
        let device = key.bind(&device_key);
        let home = Home::new(key, device, stores.clone(), clock.clone()).unwrap();
        Person { device_key, chat_secret, stores, clock, home }
    }

    /// The same person after their client stopped and started: nothing
    /// is left but the keys and what the stores hold.
    pub fn restarted(self) -> Person {
        let Person { device_key, chat_secret, stores, clock, home } = self;
        drop(home);
        Person::with(device_key, chat_secret, stores, clock)
    }

    /// The device key: who this is.
    pub fn key(&self) -> PublicKey {
        self.device_key.public()
    }
}

/// The machine that relays: its device key and its relay key.
pub struct RelaySide {
    pub device_key: DeviceKey,
    pub key: RelayKey,
    pub identity: RelayIdentity,
    pub clock: Arc<TestClock>,
}

impl RelaySide {
    pub fn new() -> RelaySide {
        let device_key = DeviceKey::generate().unwrap();
        let key = RelayKey::generate().unwrap();
        let identity = key.bind(&device_key);
        RelaySide { device_key, key, identity, clock: TestClock::new() }
    }

    pub fn observe(&self, chat: &TestChat) -> ChatRelay {
        ChatRelay::observe(&self.key, &self.identity, &chat.public_state().unwrap(), self.clock.clone()).unwrap()
    }
}

/// An id no other chat of the tests' is made with: whoever relays a chat
/// says what names it.
pub fn new_chat_id() -> ChatId {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let made = MADE.fetch_add(1, Ordering::Relaxed);
    ChatId::from_bytes([&[0xc4; 24][..], &made.to_be_bytes()].concat())
}

/// A chat `ana` made, followed by its relay.
pub struct Room {
    pub relay_side: RelaySide,
    pub relay: ChatRelay,
    pub ana: Person,
    pub ana_chat: TestChat,
}

impl Room {
    pub fn new() -> Room {
        let relay_side = RelaySide::new();
        let ana = Person::new();
        let ana_chat = ana.home.create(&relay_side.identity, &new_chat_id()).unwrap();
        let relay = relay_side.observe(&ana_chat);
        Room { relay_side, relay, ana, ana_chat }
    }

    /// Ana lets `newcomer` in: its key package, her commit through the
    /// relay to `others`, and the welcome.
    pub fn let_in(&mut self, newcomer: &Person, others: &mut [&mut TestChat]) -> TestChat {
        let change = self.ana_chat.add(&newcomer.home.key_package().unwrap(), &newcomer.key()).unwrap();
        assert!(matches!(self.relay.take(&change.commit), Ok(Taken::Commit { .. })));
        self.ana_chat.receive(&change.commit).unwrap();
        for other in others {
            other.receive(&change.commit).unwrap();
        }
        let joined = newcomer.home.join(&change.welcome.unwrap(), &self.relay_side.device_key.public()).unwrap();
        assert_eq!(joined.added_by, *self.ana.home.device());
        joined.chat
    }
}

pub fn text(words: &str) -> Text {
    Text::new(words).unwrap()
}

/// `from` says `words`: through the relay to each of `to`, who must
/// read exactly what was sent.
pub fn say(from: &mut TestChat, relay: &mut ChatRelay, words: &str, to: &mut [&mut TestChat]) -> ChatMessage {
    let sent = from.send(text(words)).unwrap();
    assert_eq!(relay.take(&sent.ciphertext), Ok(Taken::Message));
    for reader in to {
        assert_eq!(reader.receive(&sent.ciphertext), Ok(Received::Message(sent.message.clone())));
    }
    sent.message
}
