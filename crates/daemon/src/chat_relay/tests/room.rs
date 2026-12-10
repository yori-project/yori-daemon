//! What the relay's tests share: a machine's relays in a scratch home,
//! with its clock and its roles in the test's hands, and devices that
//! chat through them.

use crate::chat_relay::disk::{Disk, OnDisk};
use crate::chat_relay::held::Window;
use crate::chat_relay::{Bounds, ChatRelays, Look, Roles, SessionNow, Setup, store};
use crate::log::Log;
use crate::worktrees::scratch::Scratch;
use bytes::Bytes;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters, MemoryGroups};
use yori_chat::{Chat, ChatKey, Clock, Home, MemoryStores, Received, RelayIdentity, Text, Time};
use yori_net::DeviceKey;
use yori_proto::{CannotFollow, ChatDevice, ChatPassed, ChatPost, ChatRefusal, ChatStanding, WhyWaits};

type TestHome = Home<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;
type TestChat = Chat<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

pub const DAY: u64 = 24 * 60 * 60 * 1000;
pub const SESSION: u64 = 7;

/// Bounds no test reaches but the one that names its own.
pub const ROOMY: Bounds = Bounds {
    chat_bytes: 1 << 20,
    chat_items: 100,
    poster_bytes: 1 << 20,
    chat_floor: 0,
    machine_bytes: 4 << 20,
    held_for: 30 * DAY,
    window: Window { items: 64, bytes: 1 << 20 },
    waiting: Bounds::REAL.waiting,
};

pub struct TestClock(AtomicU64);

/// Who has a role, as the test sets it: `None` while it can't be read.
type SharedRoles = Arc<Mutex<Option<Roles>>>;

/// What a machine's relays said in the log, line by line.
type Logged = Arc<Mutex<Vec<String>>>;

/// Each session as its chat goes by, as the test sets it: one not in it
/// lives.
type SessionsNow = Arc<Mutex<BTreeMap<u64, SessionNow>>>;

/// What a machine's relays go by, in the test's hands.
struct Parts {
    clock: Arc<TestClock>,
    roles: SharedRoles,
    sessions: SessionsNow,
    logged: Logged,
}

impl TestClock {
    pub fn advance(&self, millis: u64) {
        self.0.fetch_add(millis, Ordering::SeqCst);
    }

    /// The clock jumps back, as a machine's can.
    pub fn go_back(&self, millis: u64) {
        self.0.fetch_sub(millis, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Time {
        Time::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

/// A machine's relays in a scratch home, the clock they go by, and who
/// has a role (in every session alike), as the test says.
pub struct Machine {
    pub scratch: Scratch,
    /// What its relays said in the log.
    pub logged: Logged,
    device_key: DeviceKey,
    pub clock: Arc<TestClock>,
    /// `None`: the trust store can't be read.
    pub roles: SharedRoles,
    /// Each session that ended or may be there, not held: every other
    /// lives.
    sessions: SessionsNow,
    pub relays: Arc<ChatRelays>,
    /// Where its relays write.
    disk: Arc<dyn Disk>,
}

impl Machine {
    pub fn new(bounds: Bounds) -> Machine {
        Machine::on(Arc::new(OnDisk), bounds)
    }

    /// A machine whose relays write to `disk`.
    pub fn on(disk: Arc<dyn Disk>, bounds: Bounds) -> Machine {
        Machine::in_home(Scratch::new(), disk, bounds)
    }

    /// A machine in `scratch`, whose relays write to `disk`.
    pub fn in_home(scratch: Scratch, disk: Arc<dyn Disk>, bounds: Bounds) -> Machine {
        scratch.folder("state");
        let device_key = DeviceKey::generate().unwrap();
        let clock = Arc::new(TestClock(AtomicU64::new(1_794_873_600_000)));
        let roles = Arc::new(Mutex::new(Some(Roles::default())));
        let logged = Arc::new(Mutex::new(Vec::new()));
        let sessions = SessionsNow::default();
        let parts =
            Parts { clock: clock.clone(), roles: roles.clone(), sessions: sessions.clone(), logged: logged.clone() };
        let relays = Machine::load(&scratch, Ok(device_key.clone()), (parts, disk.clone()), bounds);
        Machine { scratch, logged, device_key, clock, roles, sessions, relays, disk }
    }

    /// What its relays go by, kept across restarts.
    fn parts(&self) -> Parts {
        Parts {
            clock: self.clock.clone(),
            roles: self.roles.clone(),
            sessions: self.sessions.clone(),
            logged: self.logged.clone(),
        }
    }

    /// Relays that read what `scratch` keeps, then put every chat in
    /// order, as a daemon does as it starts.
    fn load(
        scratch: &Scratch,
        device_key: Result<DeviceKey, String>,
        (parts, disk): (Parts, Arc<dyn Disk>),
        bounds: Bounds,
    ) -> Arc<ChatRelays> {
        let relays = Machine::read(scratch, device_key, (parts, disk), bounds);
        relays.tend();
        relays
    }

    /// Relays that read what `scratch` keeps, and have done nothing else.
    fn read(
        scratch: &Scratch,
        device_key: Result<DeviceKey, String>,
        (parts, disk): (Parts, Arc<dyn Disk>),
        bounds: Bounds,
    ) -> Arc<ChatRelays> {
        let Parts { clock, roles, sessions, logged } = parts;
        let roles = Arc::new(move |_| roles.lock().unwrap().clone());
        let session_now =
            Arc::new(move |session| sessions.lock().unwrap().get(&session).copied().unwrap_or(SessionNow::Lives));
        let log = Log::to(move |line| logged.lock().unwrap().push(line.to_string()));
        let setup = Setup { clock, bounds, roles, session_now, log, disk };
        let relays = ChatRelays::new(Some(scratch.path()), device_key.clone(), setup);
        relays.load(device_key);
        relays
    }

    /// The same home read by the next daemon.
    pub fn restarted(self, bounds: Bounds) -> Machine {
        let disk = self.disk.clone();
        self.restarted_on(disk, bounds)
    }

    /// The same home read by the next daemon, from `disk`.
    pub fn restarted_on(self, disk: Arc<dyn Disk>, bounds: Bounds) -> Machine {
        self.relays.seal();
        let relays = Machine::load(&self.scratch, Ok(self.device_key.clone()), (self.parts(), disk.clone()), bounds);
        Machine { relays, disk, ..self }
    }

    /// The same home read by the next daemon, which has answered nobody
    /// and put nothing in order yet.
    pub fn restarted_unanswered(self) -> Machine {
        self.relays.seal();
        let parts = (self.parts(), self.disk.clone());
        let relays = Machine::read(&self.scratch, Ok(self.device_key.clone()), parts, ROOMY);
        Machine { relays, ..self }
    }

    /// The same home read by the next daemon, which can't read its device
    /// key: it relays no chat.
    pub fn restarted_without_its_device_key(self) -> Machine {
        self.relays.seal();
        let parts = (self.parts(), self.disk.clone());
        let relays = Machine::load(&self.scratch, Err("it can't be read".into()), parts, ROOMY);
        Machine { relays, ..self }
    }

    /// The machine's device key: what its relay identity names.
    pub fn device_key(&self) -> &DeviceKey {
        &self.device_key
    }

    /// `device` has a role from now on; an owner's device of the machine
    /// with `owner`.
    pub fn give_role(&self, device: ChatDevice, owner: bool) {
        let mut roles = self.roles.lock().unwrap();
        let roles = roles.as_mut().expect("the roles are known");
        let role = if owner { yori_proto::Role::Owner } else { yori_proto::Role::Editor };
        roles.with_a_role.insert(device, role);
        if owner {
            roles.owners.insert(device);
        }
    }

    /// `session`'s last terminal ends: it is removed, then its chat goes.
    pub fn session_ends(&self, session: u64) {
        self.sessions.lock().unwrap().insert(session, SessionNow::Ended);
        self.relays.session_ended(session);
    }

    /// `session` is no longer held, but may be there still: a later
    /// release's, as the sessions file says.
    pub fn session_may_be_there(&self, session: u64) {
        self.sessions.lock().unwrap().insert(session, SessionNow::MayBeThere(WhyWaits::NewerBuild));
    }

    pub fn take_role(&self, device: &ChatDevice) {
        let mut roles = self.roles.lock().unwrap();
        let roles = roles.as_mut().expect("the roles are known");
        roles.with_a_role.remove(device);
        roles.owners.remove(device);
    }

    pub fn look(&self, session: u64, device: &ChatDevice) -> Look {
        self.relays.look(session, device, 0).unwrap().expect("its session lives")
    }

    fn relay_identity(&self) -> RelayIdentity {
        RelayIdentity::from_bytes(self.look(SESSION, &[0; 32]).status.relay().expect("a relay")).unwrap()
    }

    /// The `next` of `session`, as a status of it with no chat says.
    pub fn next(&self, session: u64) -> yori_proto::chat_id::Next {
        next_of(&self.look(session, &[0; 32]).status)
    }

    /// An id a device opens `session`'s next chat with: its `next`, then
    /// 16 random bytes of the device's own.
    pub fn next_chat_id(&self, session: u64) -> yori_chat::ChatId {
        let mut own = [0; 16];
        getrandom::fill(&mut own).unwrap();
        yori_chat::ChatId::from_bytes(yori_proto::chat_id::chat_id(&self.next(session), &own).to_vec())
    }

    /// The id of `session`'s chat now: what a device names it by.
    pub fn chat_id(&self, session: u64) -> Vec<u8> {
        let status = self.look(session, &[0; 32]).status;
        status.open().cloned().expect("the session has a chat").id.to_vec()
    }

    /// The epoch of `session`'s chat now: the one the next commit is made
    /// in.
    pub fn epoch(&self, session: u64) -> u64 {
        self.look(session, &[0; 32]).status.open().expect("the session has a chat").epoch
    }

    /// `device` says it can't follow `session`'s chat, as `why` says, at
    /// `epoch`: how the relay answered.
    pub fn report(&self, device: &ChatDevice, epoch: u64, why: CannotFollow) -> Result<(), ChatRefusal> {
        let chat = self.chat_id(SESSION);
        self.relays.cannot_follow(SESSION, device, &chat, (epoch, why)).unwrap()
    }

    /// Where `device` stands in `session`'s chat; `None` with no chat.
    pub fn standing(&self, session: u64, device: &ChatDevice) -> Option<ChatStanding> {
        self.look(session, device).status.open().map(|chat| chat.you.clone())
    }

    pub fn folder(&self, session: u64) -> PathBuf {
        store::dir(self.scratch.path()).join(format!("{session:016x}"))
    }

    /// The names of the files kept of `session`'s chat.
    pub fn files(&self, session: u64) -> Vec<String> {
        let Ok(folder) = std::fs::read_dir(self.folder(session)) else { return Vec::new() };
        let mut names: Vec<String> = folder.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

/// A device with a role: its home, and its side of a session's chat.
pub struct Device {
    pub key: ChatDevice,
    device_key: DeviceKey,
    home: TestHome,
    pub chat: Option<TestChat>,
    /// The order of the last item it took.
    taken: u64,
}

impl Device {
    /// A device with a role on `machine`, an owner's with `owner`.
    pub fn new(machine: &Machine, owner: bool) -> Device {
        let device_key = DeviceKey::generate().unwrap();
        let chat_key = ChatKey::generate().unwrap();
        let bound = chat_key.bind(&device_key);
        let home = Home::new(chat_key, bound, MemoryStores::default(), machine.clock.clone()).unwrap();
        let key = *device_key.public().as_bytes();
        machine.give_role(key, owner);
        Device { key, device_key, home, chat: None, taken: 0 }
    }

    /// The same device, its client having given the chat up: it holds
    /// nothing of it, and is let in again as a newcomer is.
    pub fn afresh(&self, machine: &Machine) -> Device {
        let chat_key = ChatKey::generate().unwrap();
        let bound = chat_key.bind(&self.device_key);
        let home = Home::new(chat_key, bound, MemoryStores::default(), machine.clock.clone()).unwrap();
        Device { key: self.key, device_key: self.device_key.clone(), home, chat: None, taken: self.taken }
    }

    /// A key package of this device's, to be let in with.
    pub fn key_package(&self) -> Vec<u8> {
        self.home.key_package().unwrap()
    }

    /// A new chat of this device's alone, naming the machine's relay: its
    /// public state, to open with.
    pub fn home_create(&mut self, machine: &Machine) -> Vec<u8> {
        self.make(machine, machine.next_chat_id(SESSION))
    }

    /// A new chat of this device's alone named `id`: its public state.
    pub fn home_create_as(&mut self, machine: &Machine, id: yori_chat::ChatId) -> Vec<u8> {
        self.make(machine, id)
    }

    fn make(&mut self, machine: &Machine, id: yori_chat::ChatId) -> Vec<u8> {
        let chat = self.home.create(&machine.relay_identity(), &id).unwrap();
        let public_state = chat.public_state().unwrap();
        self.chat = Some(chat);
        public_state
    }

    /// A device of an owner of the machine that opened `session`'s chat:
    /// only an owner's may.
    pub fn opening(machine: &Machine, session: u64) -> Device {
        let mut device = Device::new(machine, true);
        let chat = device.home.create(&machine.relay_identity(), &machine.next_chat_id(session)).unwrap();
        assert_eq!(machine.relays.open(session, device.key, &chat.public_state().unwrap()).unwrap(), Ok(()));
        device.chat = Some(chat);
        device
    }

    pub fn post(&self, machine: &Machine, session: u64, post: ChatPost) -> Result<u64, ChatRefusal> {
        machine.relays.post(session, &self.key, post).unwrap().map(|posted| posted.order)
    }

    /// Post a message: its order.
    pub fn say(&mut self, machine: &Machine, session: u64, words: &str) -> u64 {
        let sealed = self.seal(words);
        self.post(machine, session, ChatPost::ToChat(sealed)).expect("posted")
    }

    /// A message sealed in this device's epoch, not posted.
    pub fn seal(&mut self, words: &str) -> Bytes {
        Bytes::from(self.chat.as_mut().unwrap().send(Text::new(words).unwrap()).unwrap().ciphertext)
    }

    /// Let `newcomer` in, which joins with the welcome held for it.
    pub fn let_in(&mut self, machine: &Machine, session: u64, newcomer: &mut Device) {
        let add = self.adding(newcomer);
        self.post(machine, session, add).expect("the add is ordered");
        self.take_all(machine, session);
        newcomer.take_all(machine, session);
    }

    /// The add of `newcomer`, with a key package it gave this device.
    pub fn adding(&mut self, newcomer: &Device) -> ChatPost {
        let package = newcomer.home.key_package().unwrap();
        self.adding_with(&package, newcomer)
    }

    /// The add of `newcomer`, with `package`, one of its key packages.
    pub fn adding_with(&mut self, package: &[u8], newcomer: &Device) -> ChatPost {
        let change = self.chat.as_mut().unwrap().add(package, &newcomer.device_key.public()).unwrap();
        ChatPost::Add { commit: change.commit.into(), welcome: change.welcome.unwrap().into() }
    }

    /// Take everything held for this device, and say so: what each was.
    pub fn take_all(&mut self, machine: &Machine, session: u64) -> Vec<Received> {
        let mut took = Vec::new();
        for item in machine.look(session, &self.key).items {
            match &item.what {
                ChatPassed::Welcome(welcome) => {
                    let relay = *machine.relay_identity().device();
                    self.chat = Some(self.home.join(welcome, &relay).unwrap().chat);
                }
                ChatPassed::ToChat(bytes) => took.extend(self.chat.as_mut().unwrap().receive(bytes).ok()),
                ChatPassed::History(_) => {}
            }
            self.taken = item.order;
        }
        machine.relays.taken(session, &self.key, &machine.chat_id(session), self.taken).unwrap().unwrap();
        took
    }

    /// The removal of `device`, which an owner's device may commit.
    pub fn removing(&mut self, device: &ChatDevice) -> ChatPost {
        let key = yori_net::PublicKey::from_bytes(*device).unwrap();
        ChatPost::ToChat(self.chat.as_mut().unwrap().remove(&key).unwrap().commit.into())
    }

    /// Commit what waits (a removal the relay asked for).
    pub fn commit(&mut self, machine: &Machine, session: u64) -> Result<u64, ChatRefusal> {
        let change = self.chat.as_mut().unwrap().commit().unwrap();
        self.post(machine, session, ChatPost::ToChat(change.commit.into()))
    }
}

/// The `next` a session's next chat's id begins with, as a status of a
/// session with none says.
pub fn next_of(status: &yori_proto::ChatStatus) -> yori_proto::chat_id::Next {
    match &status.chat {
        yori_proto::ChatNow::None { next, .. } => *next,
        other => panic!("the session has a chat, or it waits: {other:?}"),
    }
}

pub fn orders(look: &Look) -> Vec<u64> {
    look.items.iter().map(|item| item.order).collect()
}
