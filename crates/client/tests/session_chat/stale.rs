//! A message the session's machine refuses as sealed for an epoch past
//! (`StaleEpoch`), against a daemon the test plays: the
//! client holds it, to seal again once this home's state reaches the
//! epoch the machine said, and every look at the chat meanwhile is no try,
//! so the caller is never told the chat was busy for want of changes it
//! hasn't taken yet.

use crate::support::Machine;
use std::sync::Arc;
use yori_chat::{ChatKey, Clock, Home, MemoryStores, RelayKey, Time};
use yori_client::SessionId;
use yori_client::fake::{FakeDaemon, client_of_home, proto};
use yori_client::session_chat::{Backlog, ChatEvent, LetIn, let_in};

/// The watch's channel, as the daemon the test plays opens it.
const WATCH: u16 = 9;
/// The session, by its id.
const SESSION: u64 = 1;
/// The machine's epoch when it refuses the send: two changes on.
const RELAY_EPOCH: u64 = 2;
/// What the machine passes last, which opens nothing: the client says it
/// took it only once it handled everything passed before.
const LAST: &[u8] = b"opens nothing";

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}

#[tokio::test]
async fn a_send_refused_as_stale_waits_for_the_epoch_the_machine_said_however_often_the_chat_moves_or_is_looked_at() {
    let studio = Machine::new();
    let device_key = yori_net::key::make_new(&studio.home).unwrap();
    let me = *device_key.public().as_bytes();
    let session = SessionId::new(proto::id_address(SESSION));
    let (newcomer, package) = newcomer();
    // A device this home let in: it adds it once it waits, one change.
    let_in(&studio.home, LetIn::into_session(me, &session, newcomer)).unwrap();
    let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec());
    let (client, d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
    let mut chat = client.chat(&session, Backlog::Nothing).unwrap();
    let played = Played { relay, me, home: studio.home.clone(), chat: Vec::new(), next: 1 };
    let machine = tokio::spawn(played.run(d, newcomer, package));

    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    // Refused as stale; then this home takes one change (its own add),
    // still before the machine's epoch, and the chat is looked at again
    // and again; the machine counts what is posted meanwhile.
    tokio::select! {
        answered = chat.send("sealed two changes behind") => {
            panic!("answered before this home reached the machine's epoch: {answered:?}")
        }
        posted_again = machine => {
            assert_eq!(posted_again.unwrap(), 0, "sealed again and posted before this home reached the machine's epoch");
        }
    }
}

/// A device's key and a key package of its, as its own client would make.
fn newcomer() -> ([u8; 32], bytes::Bytes) {
    let device_key = yori_net::DeviceKey::generate().unwrap();
    let key = ChatKey::generate().unwrap();
    let bound = key.bind(&device_key);
    let home = Home::new(key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
    (*device_key.public().as_bytes(), home.key_package().unwrap().into())
}

/// The session's machine, as the test plays it.
struct Played {
    relay: bytes::Bytes,
    me: [u8; 32],
    home: std::path::PathBuf,
    chat: Vec<u8>,
    /// The order of the next item.
    next: u64,
}

impl Played {
    /// The machine's side, in order: how many messages the client posted
    /// to the chat after the one refused as stale, until it took the last
    /// item passed.
    async fn run(mut self, mut d: FakeDaemon, newcomer: [u8; 32], package: bytes::Bytes) -> usize {
        self.open(&mut d).await;
        self.refuse_as_stale(&mut d).await;
        d.send(WATCH, &proto::ServerMsg::ChatNews(self.status(vec![newcomer]))).await;
        let commit = self.adds(&mut d, package).await;
        d.send(WATCH, &self.item(commit)).await;
        for _ in 0..20 {
            d.send(WATCH, &proto::ServerMsg::ChatNews(self.status(vec![]))).await;
        }
        let last = self.next;
        self.next += 1;
        d.send(WATCH, &self.item(bytes::Bytes::from_static(LAST))).await;
        self.answer_until_taken(&mut d, last).await
    }

    /// The item ordered last, passing `bytes` to the chat.
    fn item(&self, bytes: bytes::Bytes) -> proto::ServerMsg {
        let (order, what) = (self.next - 1, proto::ChatPassed::ToChat(bytes));
        proto::ServerMsg::ChatItem(proto::ChatItem { order, at: order, what })
    }

    /// The session has no chat: this home opens one, and is in it.
    async fn open(&mut self, d: &mut FakeDaemon) {
        let (0, proto::ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch") };
        let status = proto::ChatStatus { chat: proto::ChatNow::None { relay: self.relay.clone(), next: [3; 16] } };
        d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status, session: SESSION, held: 0 }).await;
        let (0, proto::ClientMsg::ChatOpen { id, .. }) = d.next().await else { panic!("not opened") };
        d.send(0, &proto::ServerMsg::Done { id }).await;
        self.chat = opened(&self.home, &self.me);
        d.send(WATCH, &proto::ServerMsg::ChatNews(self.status(vec![]))).await;
    }

    /// The client's caller asked of, then its post refused as made for an
    /// epoch past.
    async fn refuse_as_stale(&self, d: &mut FakeDaemon) {
        loop {
            match d.next().await {
                (0, proto::ClientMsg::Caller { id }) => {
                    d.send(0, &proto::ServerMsg::Caller { id, caller: None }).await;
                }
                (0, proto::ClientMsg::ChatPost { id, .. }) => {
                    let refusal = proto::ChatRefusal::StaleEpoch { epoch: RELAY_EPOCH };
                    return d.send(0, &proto::ServerMsg::ChatRefused { id, refusal }).await;
                }
                (_, proto::ClientMsg::Credit { .. }) => {}
                other => panic!("not a send: {other:?}"),
            }
        }
    }

    /// The chat, this home in it, `waiting` waiting.
    fn status(&self, waiting: Vec<[u8; 32]>) -> proto::ChatStatus {
        let you = proto::ChatStanding::Inside;
        let epoch = RELAY_EPOCH;
        let info = proto::ChatInfo {
            id: self.chat.clone().into(),
            epoch,
            devices: vec![self.me],
            waiting,
            held_back: vec![],
            you,
            roles: vec![],
            unread: 0,
        };
        proto::ChatStatus { chat: proto::ChatNow::Open { relay: self.relay.clone(), info } }
    }

    /// This home adds the device whose key package is `package`: the
    /// commit it posted.
    async fn adds(&mut self, d: &mut FakeDaemon, package: bytes::Bytes) -> bytes::Bytes {
        let (0, proto::ClientMsg::ChatKeyPackage { id, .. }) = d.next().await else { panic!("no key package asked") };
        d.send(0, &proto::ServerMsg::ChatKeyPackage { id, package }).await;
        let (0, proto::ClientMsg::ChatPost { id, post: proto::ChatPost::Add { commit, .. }, .. }) = d.next().await
        else {
            panic!("no add posted")
        };
        d.send(0, &self.posted(id)).await;
        commit
    }

    fn posted(&mut self, id: u64) -> proto::ServerMsg {
        self.next += 1;
        proto::ServerMsg::ChatPosted { id, order: self.next - 1, at: self.next - 1 }
    }

    /// Answers what the client asks until it says it took the item of
    /// order `last`: how many messages it posted to the chat meanwhile.
    async fn answer_until_taken(&mut self, d: &mut FakeDaemon, last: u64) -> usize {
        let mut posted = 0;
        loop {
            match d.next().await {
                (_, proto::ClientMsg::Credit { .. }) => {}
                (0, proto::ClientMsg::ChatTaken { id, through, .. }) => {
                    d.send(0, &proto::ServerMsg::Done { id }).await;
                    if through == last {
                        return posted;
                    }
                }
                // Let in, its key packages went (the status the client
                // still acts on may say it waits).
                (0, proto::ClientMsg::ChatKeyPackage { id, .. }) => {
                    let refusal = proto::ChatRefusal::NoKeyPackage;
                    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal }).await;
                }
                (0, proto::ClientMsg::ChatPost { id, post, .. }) => {
                    posted += usize::from(matches!(post, proto::ChatPost::ToChat(_)));
                    let answer = self.posted(id);
                    d.send(0, &answer).await;
                }
                other => panic!("not asked of a chat: {other:?}"),
            }
        }
    }
}

/// The id of the chat this home opened in `home`.
fn opened(home: &std::path::Path, me: &[u8; 32]) -> Vec<u8> {
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let session = hex(proto::id_address(SESSION).as_bytes());
    let held = home.join("chat/machines").join(hex(me)).join(session).join("chat");
    std::fs::read(held).expect("the chat this home opened")
}
