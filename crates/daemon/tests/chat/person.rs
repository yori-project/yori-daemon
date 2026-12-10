//! A person's device in the chat tests: its keys, its connection to the
//! daemon, and its side of the session's chat, done with `yori-chat` as
//! a client will.

use super::harness::{Link, Major, Scratch};
use std::sync::Arc;
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters, MemoryGroups};
use yori_chat::{Chat, ChatKey, Clock, Commit, History, Home, MemoryStores, OwnCommit, Proposal, Received, Text, Time};
use yori_chat::{Device, RelayIdentity, SECRET_LEN};
use yori_daemon::Daemon;
use yori_net::{DeviceKey, PublicKey, Secret};
use yori_proto::{ChatDevice, ChatItem, ChatPassed, ChatPost, ChatRefusal, ChatStatus, ClientMsg, Role, ServerMsg};

type TestHome = Home<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;
type TestChat = Chat<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

/// The machine's own clock, as the devices' too: the relay checks key
/// package lifetimes by it.
struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}

/// What a device made of one item held for it.
#[derive(Debug, PartialEq)]
pub enum Took {
    Said(String),
    Proposal(Proposal),
    Commit(Commit, OwnCommit),
    Removed,
    Joined,
    History,
    /// Its own message came back: only others can open it.
    Own,
}

/// Someone with a device: its keys, its connection to the daemon, and
/// its side of the session's chat.
pub struct Person {
    pub name: String,
    pub device_key: DeviceKey,
    pub chat_secret: Secret<[u8; SECRET_LEN]>,
    pub stores: MemoryStores,
    home: TestHome,
    pub chat: Option<TestChat>,
    pub link: Link,
    pub session: String,
    /// Its watch's channel, while it watches.
    watch: Option<u16>,
    /// The order of the last item it took.
    pub taken: u64,
    /// The id of the chat its watch told of last: what it names the items
    /// it takes by, once removed from it too.
    last_chat: Option<bytes::Bytes>,
    /// The session's `next`, as its watch told it last: what the id of the
    /// chat it opens begins with.
    next_chat: Option<yori_proto::chat_id::Next>,
    /// The messages it kept, its own too, in the order it took them.
    pub kept: Vec<yori_chat::ChatMessage>,
    history: Option<History>,
    relay: Option<RelayIdentity>,
}

impl Person {
    fn new(name: &str, device_key: DeviceKey, link: Link, session: &str) -> Person {
        let chat_secret = ChatKey::generate().unwrap().secret();
        let stores = MemoryStores::default();
        let home = home_of(&device_key, &chat_secret, stores.clone());
        Person {
            name: name.into(),
            device_key,
            chat_secret,
            stores,
            home,
            chat: None,
            link,
            session: session.into(),
            watch: None,
            taken: 0,
            last_chat: None,
            next_chat: None,
            kept: Vec::new(),
            history: None,
            relay: None,
        }
    }

    /// The machine's own user, on its socket, speaking `major`: its device
    /// key is the home's.
    pub async fn owner_in(d: &Arc<Daemon>, home: &Scratch, session: &str, major: Major) -> Person {
        let device_key = yori_net::key::load(&home.0).unwrap();
        Person::new("alice", device_key, Link::connect_in(d, "alice", None, major).await, session)
    }

    /// Someone the trust store gives `role` in `session`, over a
    /// connection that proved their key.
    pub async fn member(d: &Arc<Daemon>, name: &str, session: &str, role: Role) -> Person {
        Person::member_in(d, name, session, role, Major::Legacy).await
    }

    /// As [`Person::member`], speaking `major`.
    pub async fn member_in(d: &Arc<Daemon>, name: &str, session: &str, role: Role, major: Major) -> Person {
        let device_key = DeviceKey::generate().unwrap();
        let id = d.session_id(session).unwrap();
        d.trust_member(&device_key.public(), name, id, role).await.unwrap();
        let link = Link::connect_in(d, name, Some(d.admit(&device_key.public()).unwrap()), major).await;
        Person::new(name, device_key, link, session)
    }

    /// Another device of the machine's owner (paired, or added by `yori
    /// trust add`): an Owner of the machine, trusted by `owner`'s request,
    /// over a connection that proved its key.
    pub async fn paired(d: &Arc<Daemon>, owner: &mut Link, name: &str, session: &str) -> Person {
        let device_key = trusted_device(owner, name).await;
        let link = Link::connect(d, name, Some(d.admit(&device_key.public()).unwrap())).await;
        Person::new(name, device_key, link, session)
    }

    /// As [`Person::paired`], its own connection speaking `major`, trusted
    /// by a connection of the machine's own user in legacy, which says the
    /// trust store's requests whatever the device speaks.
    pub async fn paired_in(d: &Arc<Daemon>, name: &str, session: &str, major: Major) -> Person {
        let mut owner = Link::connect(d, "alice", None).await;
        let device_key = trusted_device(&mut owner, name).await;
        let link = Link::connect_in(d, name, Some(d.admit(&device_key.public()).unwrap()), major).await;
        Person::new(name, device_key, link, session)
    }

    /// The same person on a new connection (their client started again,
    /// or the daemon did), in the same major: the keys and the chat's
    /// state are kept.
    pub async fn reconnected(mut self, d: &Arc<Daemon>, owner: bool) -> Person {
        let admission = (!owner).then(|| d.admit(&self.device_key.public()).unwrap());
        self.link = Link::connect_in(d, &self.name, admission, self.link.major).await;
        self.watch = None;
        self
    }

    pub fn device(&self) -> ChatDevice {
        *self.device_key.public().as_bytes()
    }

    pub fn key(&self) -> PublicKey {
        self.device_key.public()
    }

    /// Its chat key bound to its device key: who it is in the chat.
    pub fn bound(&self) -> &Device {
        self.home.device()
    }

    fn session(&self) -> String {
        self.session.clone()
    }

    /// Ask the daemon: its answer.
    pub async fn ask(&mut self, ask: impl FnOnce(u64, String) -> ClientMsg) -> ServerMsg {
        let session = self.session();
        self.link.ask(|id| ask(id, session)).await.1
    }

    /// Watch the session's chat: its status now.
    pub async fn watch(&mut self) -> ChatStatus {
        let session = self.session();
        match self.link.ask(|id| ClientMsg::ChatWatch { id, session }).await {
            (channel, ServerMsg::ChatWatching { status, .. }) => {
                assert_ne!(channel, 0, "a watch has a channel of its own");
                self.watch = Some(channel);
                self.relay = Some(RelayIdentity::from_bytes(status.relay().expect("a relay")).unwrap());
                self.last_chat = status.open().map(|chat| chat.id.clone());
                self.next_chat = next_of(&status).or(self.next_chat.take());
                status
            }
            other => panic!("no watch: {other:?}"),
        }
    }

    /// Stop watching (the client closed, or looked away): what its watch
    /// had told that was never read.
    pub async fn unwatch(&mut self) -> Vec<ServerMsg> {
        let channel = self.watch.take().expect("watching");
        self.link.close(channel).await;
        let mut unread = Vec::new();
        loop {
            match self.link.told_on(channel).await {
                ServerMsg::Closed => return unread,
                told => unread.push(told),
            }
        }
    }

    /// What its watch tells next.
    pub async fn told(&mut self) -> ServerMsg {
        let told = self.link.told_on(self.watch.expect("watching")).await;
        if let ServerMsg::ChatNews(status) = &told {
            self.last_chat = status.open().map(|chat| chat.id.clone());
            self.next_chat = next_of(status).or(self.next_chat.take());
        }
        told
    }

    /// The chat's status as its watch tells it next, passing over items.
    pub async fn news(&mut self) -> ChatStatus {
        loop {
            match self.told().await {
                ServerMsg::ChatNews(status) => return status,
                ServerMsg::ChatItem(_) => {}
                other => panic!("no news: {other:?}"),
            }
        }
    }

    /// Open the session's chat: a chat of this device's making.
    pub async fn open(&mut self) -> ServerMsg {
        let relay = self.relay.as_ref().expect("watch first: the status names the relay");
        let next = self.next_chat.as_ref().expect("watch first: it names the next chat");
        let mut own = [0; 16];
        getrandom::fill(&mut own).unwrap();
        let id = yori_proto::chat_id::chat_id(next, &own);
        let chat = self.home.create(relay, &yori_chat::ChatId::from_bytes(id.to_vec())).unwrap();
        let public_state = chat.public_state().unwrap().into();
        let answer = self.ask(|id, session| ClientMsg::ChatOpen { id, session, public_state }).await;
        if matches!(answer, ServerMsg::Done { .. }) {
            self.chat = Some(chat);
        } else {
            // Not opened: its store keeps nothing of it, as a client's
            // doesn't.
            drop(chat);
            self.forget_groups();
        }
        answer
    }

    /// Give the relay `count` key packages: this device waits to be let in.
    pub async fn give_key_packages(&mut self, count: usize) -> ServerMsg {
        let packages = (0..count).map(|_| self.home.key_package().unwrap().into()).collect();
        self.ask(|id, session| ClientMsg::ChatKeyPackages { id, session, packages }).await
    }

    pub async fn post(&mut self, post: ChatPost) -> Result<(u64, u64), ChatRefusal> {
        match self.ask(|id, session| ClientMsg::ChatPost { id, session, post }).await {
            ServerMsg::ChatPosted { order, at, .. } => Ok((order, at)),
            ServerMsg::ChatRefused { refusal, .. } => Err(refusal),
            other => panic!("{other:?}"),
        }
    }

    /// Write `words` to the chat: where the relay ordered them.
    pub async fn say(&mut self, words: &str) -> u64 {
        let sent = self.chat.as_mut().expect("in the chat").send(Text::new(words).unwrap()).unwrap();
        self.kept.push(sent.message);
        self.post(ChatPost::ToChat(sent.ciphertext.into())).await.expect("posted").0
    }

    /// Take the one key package of `device`'s that this device may.
    pub async fn key_package_of(&mut self, device: &PublicKey) -> Vec<u8> {
        let device = *device.as_bytes();
        match self.ask(|id, session| ClientMsg::ChatKeyPackage { id, session, device }).await {
            ServerMsg::ChatKeyPackage { package, .. } => package.to_vec(),
            other => panic!("no key package: {other:?}"),
        }
    }

    /// Build the commit that adds `newcomer` with its key package
    /// `package`: what to post.
    pub fn adding_with(&mut self, package: &[u8], newcomer: &PublicKey) -> ChatPost {
        let change = self.chat.as_mut().expect("in the chat").add(package, newcomer).unwrap();
        ChatPost::Add { commit: change.commit.into(), welcome: change.welcome.unwrap().into() }
    }

    /// As [`Person::adding_with`], with the key package of `newcomer`'s
    /// the relay gives this device.
    pub async fn adding(&mut self, newcomer: &PublicKey) -> ChatPost {
        let package = self.key_package_of(newcomer).await;
        self.adding_with(&package, newcomer)
    }

    /// Let `newcomer` in, take the commit back, and pass it the chat kept.
    pub async fn let_in(&mut self, newcomer: &PublicKey) {
        let add = self.adding(newcomer).await;
        self.post(add).await.expect("the add is ordered");
        // Its own messages come back before its commit does.
        while !matches!(self.take().await, Took::Commit(_, OwnCommit::Applied)) {}
        let pieces = self.chat.as_ref().unwrap().seal_history(newcomer, &self.kept).unwrap();
        for piece in pieces {
            let post = ChatPost::History { to: *newcomer.as_bytes(), piece: piece.into() };
            self.post(post).await.expect("history is passed on");
        }
    }

    /// Commit what waits (a removal the relay asked for): what to post.
    pub fn committing(&mut self) -> ChatPost {
        ChatPost::ToChat(self.chat.as_mut().expect("in the chat").commit().unwrap().commit.into())
    }

    /// The next item its watch passes.
    pub async fn item(&mut self) -> ChatItem {
        loop {
            match self.told().await {
                ServerMsg::ChatItem(item) => return item,
                ServerMsg::ChatNews(_) => {}
                other => panic!("no item: {other:?}"),
            }
        }
    }

    /// Take the next item held for this device: what it was. Kept, then
    /// said taken.
    pub async fn take(&mut self) -> Took {
        let item = self.item().await;
        assert!(item.order > self.taken, "items come in order, each once");
        let took = self.apply(&item);
        self.taken = item.order;
        let through = item.order;
        let chat = self.chat_id().or(self.last_chat.clone()).expect("taken in a chat");
        let answer = self.ask(|id, session| ClientMsg::ChatTaken { id, session, chat, through }).await;
        assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
        took
    }

    fn apply(&mut self, item: &ChatItem) -> Took {
        match &item.what {
            ChatPassed::Welcome(welcome) => {
                let relay = *self.relay.as_ref().expect("watching").device();
                let joined = self.home.join(welcome, &relay).unwrap();
                self.history = Some(History::from(*joined.added_by.device()));
                self.chat = Some(joined.chat);
                Took::Joined
            }
            ChatPassed::History(piece) => {
                let history = self.history.as_mut().expect("joined");
                self.chat.as_ref().unwrap().open_history(history, piece).unwrap();
                if history.is_complete() {
                    self.kept = history.messages();
                }
                Took::History
            }
            ChatPassed::ToChat(bytes) => self.receive(bytes),
        }
    }

    fn receive(&mut self, bytes: &[u8]) -> Took {
        match self.chat.as_mut().expect("in the chat").receive(bytes) {
            Ok(Received::Message(message)) => {
                let words = message.text().as_str().to_string();
                self.kept.push(message);
                Took::Said(words)
            }
            Ok(Received::Proposal(proposal)) => Took::Proposal(proposal),
            Ok(Received::Commit { commit, own }) => Took::Commit(commit, own),
            Ok(Received::Removed(_)) => {
                self.chat = None;
                Took::Removed
            }
            Err(yori_chat::Error::Refused(yori_chat::Refusal::OwnMessage)) => Took::Own,
            Err(other) => panic!("{}: {other}", self.name),
        }
    }

    /// Take the welcome, then the chat's history until it is whole.
    pub async fn join(&mut self) {
        assert_eq!(self.take().await, Took::Joined);
        while !self.history.as_ref().is_some_and(History::is_complete) {
            assert_eq!(self.take().await, Took::History);
        }
    }

    /// Start afresh after a removal: the chat's state goes from the
    /// home's store, and what was kept of it.
    pub fn forget_chat(&mut self) {
        assert!(self.chat.is_none(), "removed first");
        self.forget_groups();
        self.kept.clear();
    }

    /// Its store keeps no chat: the key packages it gave are still its to
    /// be let in with.
    fn forget_groups(&mut self) {
        self.stores = MemoryStores { key_packages: self.stores.key_packages.clone(), ..MemoryStores::default() };
        self.home = home_of(&self.device_key, &self.chat_secret, self.stores.clone());
    }

    /// The id of the chat this device is in, if it is in one.
    pub fn chat_id(&self) -> Option<bytes::Bytes> {
        self.chat.as_ref().map(|chat| bytes::Bytes::copy_from_slice(chat.id().as_bytes()))
    }

    /// The texts this device kept, in order.
    pub fn heard(&self) -> Vec<&str> {
        self.kept.iter().map(|message| message.text().as_str()).collect()
    }
}

/// The home of `device_key` with the chat key `chat_secret` makes.
fn home_of(device_key: &DeviceKey, chat_secret: &Secret<[u8; SECRET_LEN]>, stores: MemoryStores) -> TestHome {
    let key = ChatKey::from_secret(chat_secret).unwrap();
    let bound = key.bind(device_key);
    Home::new(key, bound, stores, Arc::new(WallClock)).unwrap()
}

/// A new device, trusted as an Owner of the machine by `owner`'s request.
async fn trusted_device(owner: &mut Link, name: &str) -> DeviceKey {
    let device_key = DeviceKey::generate().unwrap();
    let (key, name) = (*device_key.public().as_bytes(), name.to_string());
    let (_, trusted) = owner.ask(|id| ClientMsg::TrustAdd { id, key, name }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    device_key
}

/// A device no machine knows: its device key, and a key package of its.
pub fn stranger() -> (PublicKey, Vec<u8>) {
    let device_key = DeviceKey::generate().unwrap();
    let key = ChatKey::generate().unwrap();
    let bound = key.bind(&device_key);
    let home: TestHome = Home::new(key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
    (device_key.public(), home.key_package().unwrap())
}

/// The `next` of the chat to open, when the status says the session has
/// none.
fn next_of(status: &ChatStatus) -> Option<yori_proto::chat_id::Next> {
    match &status.chat {
        yori_proto::ChatNow::None { next, .. } => Some(*next),
        yori_proto::ChatNow::Open { .. } | yori_proto::ChatNow::Waits { .. } => None,
    }
}
