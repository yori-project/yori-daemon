//! What the session's machine refused as passing, asked again only when
//! it says so, against a daemon the test plays: key
//! packages refused `NotKept` aren't given again as the chat's status
//! changes, but once the machine says a write is kept again
//! (`ChatAgain(Kept)`), paced, and then once; an item said taken, and a
//! message set aside, are said and posted again then too (the last
//! against the machine's real daemon, its disk refusing); and an item
//! said taken and refused `Restarting` is said again once the machine
//! says it carries on (`ChatAgain(Unsealed)`).

use crate::support::Machine;
use yori_chat::RelayKey;
use yori_client::SessionId;
use yori_client::fake::{FakeDaemon, client_of_home, proto};
use yori_client::session_chat::{Backlog, ChatEvent, Standing};

/// The watch's channel, as the daemon the test plays opens it.
const WATCH: u16 = 9;
/// The session, by its id.
const SESSION: u64 = 1;
/// The device whose chat it is, which this home waits to be let into.
const OPENER: [u8; 32] = [5; 32];

#[tokio::test]
async fn key_packages_refused_not_kept_are_given_again_once_the_machine_says_so_and_only_then() {
    let studio = Machine::new();
    let device_key = yori_net::key::make_new(&studio.home).unwrap();
    let session = SessionId::new(proto::id_address(SESSION));
    let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec());
    let (client, d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
    let mut chat = client.chat(&session, Backlog::Nothing).unwrap();
    let mut machine = tokio::spawn(played(d, relay));
    loop {
        tokio::select! {
            played = &mut machine => return played.unwrap(),
            event = chat.next() => match event {
                Some(ChatEvent::Status(status)) => assert_eq!(status.standing, Standing::Waiting, "{status:?}"),
                Some(_) => {}
                None => panic!("the chat stopped"),
            },
        }
    }
}

/// The session's machine, as the test plays it: the chat is another
/// device's, and this home's key packages are refused `NotKept`. The
/// status changes, then an item comes, which the client says it took
/// once it handled everything before it: no key packages are given
/// before that. The machine then says a write is kept again: they are
/// given again, once, before the next item is said taken.
async fn played(mut d: FakeDaemon, relay: bytes::Bytes) {
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch") };
    let status = |waiting| status(&relay, waiting);
    d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status: status(vec![]), session: SESSION, held: 0 }).await;
    let Asked::KeyPackages(id) = asked(&mut d).await else { panic!("no key packages given") };
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NotKept }).await;
    d.send(WATCH, &proto::ServerMsg::ChatNews(status(vec![[6; 32]]))).await;
    d.send(WATCH, &item(1)).await;
    let Asked::Taken(id, 1) = asked(&mut d).await else { panic!("asked again before the machine said so") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    d.send(WATCH, &proto::ServerMsg::ChatAgain(proto::Again::Kept)).await;
    let Asked::KeyPackages(id) = asked(&mut d).await else { panic!("not asked again once the machine said so") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    d.send(WATCH, &item(2)).await;
    let Asked::Taken(id, 2) = asked(&mut d).await else { panic!("asked again twice") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
}

#[tokio::test]
async fn an_item_said_taken_and_refused_not_kept_is_said_again_once_the_machine_says_so() {
    let studio = Machine::new();
    let device_key = yori_net::key::make_new(&studio.home).unwrap();
    let session = SessionId::new(proto::id_address(SESSION));
    let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec());
    let (client, mut d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
    let _chat = client.chat(&session, Backlog::Nothing).unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch") };
    let watching = proto::ServerMsg::ChatWatching { id, status: status(&relay, vec![]), session: SESSION, held: 0 };
    d.send(WATCH, &watching).await;
    let Asked::KeyPackages(id) = asked(&mut d).await else { panic!("no key packages given") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    d.send(WATCH, &proto::ServerMsg::ChatNews(waiting_status(&relay))).await;
    d.send(WATCH, &item(1)).await;
    let Asked::Taken(id, 1) = asked(&mut d).await else { panic!("not said taken") };
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NotKept }).await;
    d.send(WATCH, &proto::ServerMsg::ChatAgain(proto::Again::Kept)).await;
    let again = tokio::time::timeout(std::time::Duration::from_secs(10), asked(&mut d)).await;
    assert!(matches!(again, Ok(Asked::Taken(_, 1))), "not said taken again once the machine said so");
}

#[tokio::test]
async fn an_item_said_taken_and_refused_restarting_is_said_again_once_the_machine_says_it_carries_on() {
    let studio = Machine::new();
    let device_key = yori_net::key::make_new(&studio.home).unwrap();
    let session = SessionId::new(proto::id_address(SESSION));
    let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec());
    let (client, mut d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
    let _chat = client.chat(&session, Backlog::Nothing).unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch") };
    let watching = proto::ServerMsg::ChatWatching { id, status: status(&relay, vec![]), session: SESSION, held: 0 };
    d.send(WATCH, &watching).await;
    let Asked::KeyPackages(id) = asked(&mut d).await else { panic!("no key packages given") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    d.send(WATCH, &proto::ServerMsg::ChatNews(waiting_status(&relay))).await;
    d.send(WATCH, &item(1)).await;
    let Asked::Taken(id, 1) = asked(&mut d).await else { panic!("not said taken") };
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::Restarting }).await;
    // The handover failed and the daemon carries on.
    d.send(WATCH, &proto::ServerMsg::ChatAgain(proto::Again::Unsealed)).await;
    let again = tokio::time::timeout(std::time::Duration::from_secs(10), asked(&mut d)).await;
    assert!(matches!(again, Ok(Asked::Taken(_, 1))), "not said taken again once the machine said it carries on");
}

/// The chat as [`status`] tells it, this home's key packages held.
fn waiting_status(relay: &bytes::Bytes) -> proto::ChatStatus {
    let mut told = status(relay, vec![]);
    if let proto::ChatNow::Open { info, .. } = &mut told.chat {
        info.you = proto::ChatStanding::Outside { key_packages: 8 };
    }
    told
}

/// What the client asks of the chat.
enum Asked {
    KeyPackages(u64),
    /// Said taken, through this order.
    Taken(u64, u64),
}

async fn asked(d: &mut FakeDaemon) -> Asked {
    loop {
        match d.next().await {
            (_, proto::ClientMsg::Credit { .. }) => {}
            (0, proto::ClientMsg::ChatKeyPackages { id, .. }) => return Asked::KeyPackages(id),
            (0, proto::ClientMsg::ChatTaken { id, through, .. }) => return Asked::Taken(id, through),
            other => panic!("not asked of the chat: {other:?}"),
        }
    }
}

/// An item of the chat, which a home outside it can't open.
fn item(order: u64) -> proto::ServerMsg {
    let what = proto::ChatPassed::ToChat(bytes::Bytes::from_static(b"sealed for the devices in it"));
    proto::ServerMsg::ChatItem(proto::ChatItem { order, at: order, what })
}

/// The session's chat, another device's, this home outside it.
fn status(relay: &bytes::Bytes, waiting: Vec<[u8; 32]>) -> proto::ChatStatus {
    let you = proto::ChatStanding::Outside { key_packages: 0 };
    let info = proto::ChatInfo {
        id: vec![7; 32].into(),
        epoch: 1,
        devices: vec![OPENER],
        waiting,
        held_back: vec![],
        you,
        roles: vec![],
        unread: 0,
    };
    proto::ChatStatus { chat: proto::ChatNow::Open { relay: relay.clone(), info } }
}

/// The folder of the chat the studio's machine relays for its one session.
fn relayed_chat(studio: &Machine) -> std::path::PathBuf {
    let relayed = studio.home.join("state/chat-relay");
    let named = std::fs::read_dir(&relayed).unwrap().flatten().find(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit())
    });
    named.expect("the session's chat is relayed").path()
}

#[tokio::test]
async fn a_message_set_aside_and_refused_not_kept_is_posted_again_once_the_machine_says_so() {
    use super::{Chatting, session_of};
    use std::os::unix::fs::PermissionsExt as _;
    use yori_client::session_chat::Dying;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing in a folder");
        return;
    }
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut first = Chatting::open(&bob, &session);
    first.until_up_to_date_inside().await;
    first.chat.die_while_sending_for_tests("set aside", Dying::BeforePosting).await.expect("it dies sending");
    first.close().await;
    // The next client posts it again as it is up to date, and the
    // machine's disk refuses it: not kept.
    let folder = relayed_chat(&studio);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut next = Chatting::open(&bob, &session);
    next.until_up_to_date_inside().await;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The machine says a write is kept again: posted, on the same connection.
    next.until_said("set aside").await;
}
