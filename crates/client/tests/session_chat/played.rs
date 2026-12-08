//! A session's machine the test plays (`yori_client::fake`), with a chat
//! of a device of the test's own: it lets the client's home in, and then
//! says, refuses and commits as each test needs, the client's requests
//! read one by one.

use crate::support::Machine;
use std::sync::Arc;
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters, MemoryGroups};
use yori_chat::{Chat, ChatId, ChatKey, Clock, Home, MemoryStores, RelayIdentity, RelayKey, Time};
use yori_client::fake::{FakeDaemon, client_of_home, proto};
use yori_client::session_chat::{Backlog, ChatEvent, ChatStatus, SessionChat, Standing};
use yori_client::{Client, SessionId};
use yori_net::DeviceKey;

/// The watch's channel, as the daemon the test plays opens it.
const WATCH: u16 = 9;
/// The session, by its id.
const SESSION: u64 = 1;
/// The chat's id.
const CHAT: [u8; 32] = [7; 32];

type TestHome = Home<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;
type TestChat = Chat<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}

/// A device of the test's: its key and its home's chat keys.
pub fn device() -> (DeviceKey, TestHome) {
    let device_key = DeviceKey::generate().unwrap();
    let chat_key = ChatKey::generate().unwrap();
    let bound = chat_key.bind(&device_key);
    (device_key.clone(), Home::new(chat_key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap())
}

/// The client's home in the chat of the test's device, the machine played,
/// a person there having accepted the welcome that device offered: the
/// client's chat, and the machine, apart, so a test drives both at once.
pub struct Played {
    /// The client's home, its machine.
    pub studio: Machine,
    /// The client, kept for as long as its chat runs.
    pub client: Client,
    pub chat: SessionChat,
    pub machine: PlayedMachine,
}

/// The session's machine as the test plays it, with the test's device.
pub struct PlayedMachine {
    pub d: FakeDaemon,
    /// The test's device's own chat.
    pub opener: TestChat,
    devices: Vec<[u8; 32]>,
    relay: bytes::Bytes,
    /// The order the next item is passed at.
    next_order: u64,
}

impl Played {
    /// The client's home let in by the test's device, which opened the
    /// chat: in it, at epoch 1, and said so.
    pub async fn joined() -> Played {
        let studio = Machine::new();
        let machine_key = yori_net::key::make_new(&studio.home).unwrap();
        let session = SessionId::new(proto::id_address(SESSION));
        let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&machine_key).to_bytes().to_vec());
        let (client, d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
        let chat = client.chat(&session, Backlog::Nothing).unwrap();
        let (opener_key, opener_home) = device();
        let identity = RelayIdentity::from_bytes(&relay).unwrap();
        let opener = opener_home.create(&identity, &ChatId::from_bytes(CHAT.to_vec())).unwrap();
        let devices = vec![*opener_key.public().as_bytes()];
        let machine = PlayedMachine { d, opener, devices, relay, next_order: 1 };
        let mut played = Played { studio, client, chat, machine };
        played.let_in(machine_key).await;
        played
    }

    /// The test's device lets the client's home in; a person there accepts
    /// the welcome it offers (nobody the home knows) once it shows.
    async fn let_in(&mut self, home: DeviceKey) {
        let opener = self.machine.devices[0];
        self.machine.let_in(home).await;
        loop {
            match self.chat.next().await {
                Some(ChatEvent::Status(ChatStatus { standing: Standing::Offered { by, .. }, .. })) if by == opener => {
                    break;
                }
                Some(_) => {}
                None => panic!("the chat ended before its welcome was offered"),
            }
        }
        let (accepted, ()) = tokio::join!(self.chat.accept(opener), self.machine.taken_inside());
        assert_eq!(accepted, Ok(Ok(())), "the offered welcome wasn't accepted");
    }
}

impl PlayedMachine {
    async fn let_in(&mut self, home: DeviceKey) {
        let (0, proto::ClientMsg::ChatWatch { id: watch, .. }) = self.d.next().await else { panic!("no watch") };
        let status = self.status(proto::ChatStanding::Outside { key_packages: 0 });
        self.d.send(WATCH, &proto::ServerMsg::ChatWatching { id: watch, status, session: SESSION, held: 0 }).await;
        let (asked, package) = match self.next_asked().await {
            proto::ClientMsg::ChatKeyPackages { id, packages, .. } => (id, packages[0].clone()),
            other => panic!("no key packages given: {other:?}"),
        };
        self.answer_done(asked).await;
        let added = self.opener.add(&package, &home.public()).unwrap();
        self.opener.receive(&added.commit).unwrap();
        self.devices.push(*home.public().as_bytes());
        let joining = self.status(proto::ChatStanding::Joining { epoch: 1 });
        self.d.send(WATCH, &proto::ServerMsg::ChatNews(joining)).await;
        self.pass(proto::ChatPassed::Welcome(added.welcome.unwrap().into())).await;
    }

    /// The welcome said taken: answered, and the client's home told it is
    /// in the chat.
    async fn taken_inside(&mut self) {
        let proto::ClientMsg::ChatTaken { id: asked, .. } = self.next_asked().await else { panic!("not taken") };
        self.answer_done(asked).await;
        self.tell_status(proto::ChatStanding::Inside).await;
    }

    /// The chat's status as the machine tells it now, the client's home
    /// standing as `you` says.
    pub fn status(&self, you: proto::ChatStanding) -> proto::ChatStatus {
        let (id, epoch, devices) = (CHAT.to_vec().into(), self.opener.epoch(), self.devices.clone());
        let info =
            proto::ChatInfo { id, epoch, devices, waiting: vec![], held_back: vec![], you, roles: vec![], unread: 0 };
        proto::ChatStatus { chat: proto::ChatNow::Open { relay: self.relay.clone(), info } }
    }

    pub async fn tell_status(&mut self, you: proto::ChatStanding) {
        let status = self.status(you);
        self.d.send(WATCH, &proto::ServerMsg::ChatNews(status)).await;
    }

    /// The test's device commits a change the client's home is in: the add
    /// of a third device. The commit, as passed.
    pub fn commit(&mut self) -> Vec<u8> {
        let (third_key, third) = device();
        let commit = self.opener.add(&third.key_package().unwrap(), &third_key.public()).unwrap().commit;
        self.opener.receive(&commit).unwrap();
        commit
    }

    /// Pass `what` on the watch, at the next order.
    pub async fn pass(&mut self, what: proto::ChatPassed) {
        let order = self.next_order;
        self.next_order += 1;
        self.d.send(WATCH, &proto::ServerMsg::ChatItem(proto::ChatItem { order, at: order, what })).await;
    }

    pub async fn answer_done(&mut self, id: u64) {
        self.d.send(0, &proto::ServerMsg::Done { id }).await;
    }

    pub async fn refuse(&mut self, id: u64, refusal: proto::ChatRefusal) {
        self.d.send(0, &proto::ServerMsg::ChatRefused { id, refusal }).await;
    }

    /// The next thing the client asks of the chat, passing over credit
    /// and answering where it sends from (outside every terminal).
    pub async fn next_asked(&mut self) -> proto::ClientMsg {
        loop {
            match self.d.next().await {
                (_, proto::ClientMsg::Credit { .. }) => {}
                (0, proto::ClientMsg::Caller { id }) => {
                    self.d.send(0, &proto::ServerMsg::Caller { id, caller: None }).await;
                }
                (_, asked) => return asked,
            }
        }
    }
}
