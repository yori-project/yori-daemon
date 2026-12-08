//! A session's chat that ended, and opening the next, against a daemon the test
//! plays: the machine names the `next` the id of the chat to open begins with;
//! a home whose chat doesn't begin with it gives it up and opens a new one, its
//! own half drawn anew. Only `Done`, or a status showing its chat, makes the
//! chat it opened opened; `AlreadyOpen` deletes nothing, and the next status
//! decides.

use crate::support::Machine;
use yori_chat::RelayKey;
use yori_client::fake::{FakeDaemon, client_of_home, proto};
use yori_client::session_chat::{Backlog, ChatEvent, Entry, Happened, SessionChat};
use yori_client::{Client, SessionId};

/// The channels of the watches, as the daemon the test plays opens them.
pub(super) const WATCH: u16 = 9;
const READ_BACK: u16 = 11;
/// The session, by its id.
pub(super) const SESSION: u64 = 1;

/// The `next` the machine the test plays names, `of` its test's number.
fn next(of: u8) -> proto::chat_id::Next {
    [of; 16]
}

#[tokio::test]
async fn a_chat_that_ended_before_its_echo_was_taken_is_given_up_and_the_next_opened_keeping_both() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    let first = played.opened(&mut d).await;
    assert!(first.starts_with(&next(1)), "the session's first chat");
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    // Said and ordered first; the chat ends before its echo is taken.
    let (sent, ()) = tokio::join!(chat.send("hi"), played.orders_first(&mut d));
    assert!(sent.is_ok(), "{sent:?}");
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(None, 2))).await;

    // Told another next, the home opens a chat of it, not the one it held.
    let second = played.opened(&mut d).await;
    assert!(second.starts_with(&next(2)));
    let (sent, ()) = tokio::join!(chat.send("hi again"), played.orders_first(&mut d));
    assert!(sent.is_ok(), "{sent:?}");

    // What the home kept of both: neither in the other's place.
    drop(chat);
    let mut texts = played.read_back(&client, &mut d, second).await;
    // Each was ordered first in its chat: neither comes before the other.
    texts.sort();
    assert_eq!(texts, ["hi", "hi again"]);
}

#[tokio::test]
async fn an_open_whose_answer_was_lost_deletes_nothing_and_the_status_showing_its_chat_keeps_it() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    // Its `Done` lost, it is answered `AlreadyOpen` when it asks again.
    let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(&mut d).await else { panic!("not opened") };
    let mine = played.held();
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::AlreadyOpen }).await;
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(Some(mine.clone()), 1))).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    let (sent, ()) = tokio::join!(chat.send("in the chat it kept"), played.orders_first(&mut d));
    assert!(matches!(sent, Ok(Ok(_))), "{sent:?}");
    assert_eq!(played.held(), mine, "its own chat given up");
}

#[tokio::test]
async fn an_open_refused_already_open_for_another_chat_is_stillborn_and_waits_to_be_let_in() {
    let (played, client, mut d) = Played::start().await;
    let _chat = played.watch(&client, &mut d, 1).await;
    let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(&mut d).await else { panic!("not opened") };
    let mine = played.held();
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::AlreadyOpen }).await;
    // Another owner's device opened first: its chat, this home outside.
    let mut other = played.status(Some(vec![7; 32]), 1);
    if let proto::ChatNow::Open { info, .. } = &mut other.chat {
        info.devices = vec![[6; 32]];
        info.you = proto::ChatStanding::Outside { key_packages: 0 };
    }
    d.send(WATCH, &proto::ServerMsg::ChatNews(other)).await;
    let (0, proto::ClientMsg::ChatKeyPackages { .. }) = asked(&mut d).await else { panic!("no key packages") };
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    assert!(!played.home.join("chat/chats").join(hex(&mine)).exists(), "its never-opened chat left a trace");
}

#[tokio::test]
async fn an_open_refused_not_next_makes_the_next_one_from_the_next_status() {
    let (played, client, mut d) = Played::start().await;
    let _chat = played.watch(&client, &mut d, 1).await;
    let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(&mut d).await else { panic!("not opened") };
    let first = played.held();
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NotNext }).await;
    assert_eq!(played.held(), first, "deleted by the refusal alone");
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(None, 2))).await;
    let opened = played.opened(&mut d).await;
    assert!(opened.starts_with(&next(2)) && opened != first, "{opened:?}");
}

/// What the client asks next, its credit and the caller it asks of
/// answered.
pub(super) async fn asked(d: &mut FakeDaemon) -> (u16, proto::ClientMsg) {
    loop {
        match d.next().await {
            (_, proto::ClientMsg::Credit { .. }) => {}
            (0, proto::ClientMsg::Caller { id }) => d.send(0, &proto::ServerMsg::Caller { id, caller: None }).await,
            other => return other,
        }
    }
}

/// The session's machine, as the test plays it: no chat ever has more
/// than this home in it.
pub(super) struct Played {
    relay: bytes::Bytes,
    me: [u8; 32],
    pub(super) home: std::path::PathBuf,
    _studio: Machine,
}

impl Played {
    pub(super) async fn start() -> (Played, Client, FakeDaemon) {
        let studio = Machine::new();
        let device_key = yori_net::key::make_new(&studio.home).unwrap();
        let me = *device_key.public().as_bytes();
        let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec());
        let (client, d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
        (Played { relay, me, home: studio.home.clone(), _studio: studio }, client, d)
    }

    /// `client` watches the chat, told the session has none and its
    /// `next` the test's number `of`.
    pub(super) async fn watch(&self, client: &Client, d: &mut FakeDaemon, of: u8) -> SessionChat {
        let session = SessionId::new(proto::id_address(SESSION));
        let chat = client.chat(&session, Backlog::Nothing).unwrap();
        let (0, proto::ClientMsg::ChatWatch { id, .. }) = asked(d).await else { panic!("no watch") };
        let status = self.status(None, of);
        d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status, session: SESSION, held: 0 }).await;
        chat
    }

    /// This home opens a chat, and is in it: that chat's id.
    pub(super) async fn opened(&self, d: &mut FakeDaemon) -> Vec<u8> {
        let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(d).await else { panic!("not opened") };
        d.send(0, &proto::ServerMsg::Done { id }).await;
        let chat = self.held();
        d.send(WATCH, &proto::ServerMsg::ChatNews(self.status(Some(chat.clone()), 0))).await;
        chat
    }

    /// The message this home posts next is ordered first, its echo never
    /// passed.
    pub(super) async fn orders_first(&self, d: &mut FakeDaemon) {
        let (0, proto::ClientMsg::ChatPost { id, .. }) = asked(d).await else { panic!("not posted") };
        d.send(0, &proto::ServerMsg::ChatPosted { id, order: 1, at: 1 }).await;
    }

    /// The texts of the messages `client`'s home kept, as a new client
    /// reads them back, the session's chat now `chat`.
    async fn read_back(&self, client: &Client, d: &mut FakeDaemon, chat: Vec<u8>) -> Vec<String> {
        let mut reading = client.chat(&SessionId::new(proto::id_address(SESSION)), Backlog::All).unwrap();
        let id = loop {
            match asked(d).await {
                (0, proto::ClientMsg::ChatWatch { id, .. }) => break id,
                (_, proto::ClientMsg::Close) => {}
                other => panic!("not watched again: {other:?}"),
            }
        };
        let status = self.status(Some(chat.clone()), 0);
        d.send(READ_BACK, &proto::ServerMsg::ChatWatching { id, status, session: SESSION, held: 0 }).await;
        let mut texts = Vec::new();
        loop {
            match reading.next().await {
                Some(ChatEvent::UpToDate) => return texts,
                Some(ChatEvent::Kept(Entry { what: Happened::Message { text, .. }, .. })) => texts.push(text),
                Some(_) => {}
                None => panic!("the chat ended"),
            }
        }
    }

    /// The session's chat as `chat` is it, this home alone in it, or none,
    /// its `next` the test's number `of`.
    pub(super) fn status(&self, chat: Option<Vec<u8>>, of: u8) -> proto::ChatStatus {
        let info = |id: Vec<u8>| proto::ChatInfo {
            id: id.into(),
            epoch: 0,
            devices: vec![self.me],
            waiting: vec![],
            held_back: vec![],
            you: proto::ChatStanding::Inside,
            roles: vec![],
            unread: 0,
        };
        let relay = self.relay.clone();
        let chat = match chat {
            Some(id) => proto::ChatNow::Open { relay, info: info(id) },
            None => proto::ChatNow::None { relay, next: next(of) },
        };
        proto::ChatStatus { chat }
    }

    /// The id of the chat this home holds in the session.
    pub(super) fn held(&self) -> Vec<u8> {
        std::fs::read(self.session_folder().join("chat")).expect("the chat this home holds")
    }

    /// The session's machine's device key: this home's own.
    pub(super) fn me(&self) -> [u8; 32] {
        self.me
    }

    /// The session's folder in this home's chat folder.
    pub(super) fn session_folder(&self) -> std::path::PathBuf {
        self.folder_of(SESSION)
    }

    /// The folder of the session `session` (by its id) in this home's chat
    /// folder.
    pub(super) fn folder_of(&self, session: u64) -> std::path::PathBuf {
        let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let session = hex(proto::id_address(session).as_bytes());
        self.home.join("chat/machines").join(hex(&self.me)).join(session)
    }
}
