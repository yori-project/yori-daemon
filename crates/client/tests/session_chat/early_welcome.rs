//! A welcome that comes before the status saying this home joins with it,
//! against a daemon the test plays: kept until a status does, and let go once a
//! status names another chat, so it is never taken against the chat that status
//! names.

use super::played::device;
use crate::support::{Machine, WAIT};
use yori_chat::{ChatId, RelayIdentity, RelayKey};
use yori_client::SessionId;
use yori_client::fake::{FakeDaemon, client_of_home, proto};
use yori_client::session_chat::{Backlog, ChatEvent, ChatStatus, Standing};

/// The watch's channel, as the daemon the test plays opens it.
const WATCH: u16 = 9;
/// The session, by its id.
const SESSION: u64 = 1;
/// The session's chat, then the one it started over as.
const FIRST: [u8; 32] = [7; 32];
const NEXT: [u8; 32] = [8; 32];

#[tokio::test]
async fn a_welcome_come_before_its_status_is_let_go_once_a_status_names_another_chat() {
    let studio = Machine::new();
    let home_key = yori_net::key::make_new(&studio.home).unwrap();
    let relay = bytes::Bytes::from(RelayKey::generate().unwrap().bind(&home_key).to_bytes().to_vec());
    let identity = RelayIdentity::from_bytes(&relay).unwrap();
    let (client, mut d) = client_of_home(studio.home.clone(), proto::PROTOCOL_VERSION, 1).await.unwrap();
    let mut chat = client.chat(&SessionId::new(proto::id_address(SESSION)), Backlog::Nothing).unwrap();
    let ((first_key, first_home), (next_key, next_home)) = (device(), device());
    let mut first = first_home.create(&identity, &ChatId::from_bytes(FIRST.to_vec())).unwrap();
    let mut next = next_home.create(&identity, &ChatId::from_bytes(NEXT.to_vec())).unwrap();
    let (first_device, next_device) = (*first_key.public().as_bytes(), *next_key.public().as_bytes());
    let me = *home_key.public().as_bytes();

    let (0, proto::ClientMsg::ChatWatch { id, .. }) = asked(&mut d).await else { panic!("no watch") };
    let outside = proto::ChatStanding::Outside { key_packages: 0 };
    let told = status(&relay, FIRST, vec![first_device], outside);
    d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status: told, session: SESSION, held: 0 }).await;
    let (0, proto::ClientMsg::ChatKeyPackages { id, packages, .. }) = asked(&mut d).await else { panic!("none given") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    // The first chat's device adds this home: its welcome comes before
    // any status says this home joins.
    let added = first.add(&packages[0], &home_key.public()).unwrap();
    d.send(WATCH, &item(1, added.welcome.unwrap())).await;
    // The chat started over, its next device adding this home there.
    let waiting = proto::ChatStanding::Outside { key_packages: 8 };
    d.send(WATCH, &proto::ServerMsg::ChatNews(status(&relay, NEXT, vec![next_device], waiting))).await;
    let added = next.add(&packages[1], &home_key.public()).unwrap();
    let joining = proto::ChatStanding::Joining { epoch: 1 };
    d.send(WATCH, &proto::ServerMsg::ChatNews(status(&relay, NEXT, vec![next_device, me], joining))).await;
    d.send(WATCH, &item(2, added.welcome.unwrap())).await;

    // Its welcome is offered (nobody this home knows), and accepted.
    let accepting = async {
        let offered = tokio::time::timeout(WAIT, async {
            loop {
                match chat.next().await {
                    Some(ChatEvent::Status(ChatStatus { standing: Standing::Offered { by, .. }, .. }))
                        if by == next_device =>
                    {
                        return;
                    }
                    Some(_) => {}
                    None => panic!("the chat ended"),
                }
            }
        });
        offered.await.expect("the next chat's welcome was never offered");
        chat.accept(next_device).await
    };
    let answering = async {
        let (_, first) = asked(&mut d).await;
        if let proto::ClientMsg::ChatTaken { id, .. } = first {
            d.send(0, &proto::ServerMsg::Done { id }).await;
        }
        first
    };
    let (accepted, first_asked) = tokio::join!(accepting, answering);
    assert!(matches!(first_asked, proto::ClientMsg::ChatTaken { through: 2, .. }), "asked first: {first_asked:?}");
    assert_eq!(accepted, Ok(Ok(())));
}

/// What the client asks next, its credit and the caller it asks of
/// answered.
async fn asked(d: &mut FakeDaemon) -> (u16, proto::ClientMsg) {
    loop {
        match d.next().await {
            (_, proto::ClientMsg::Credit { .. }) => {}
            (0, proto::ClientMsg::Caller { id }) => d.send(0, &proto::ServerMsg::Caller { id, caller: None }).await,
            other => return other,
        }
    }
}

fn item(order: u64, welcome: Vec<u8>) -> proto::ServerMsg {
    let what = proto::ChatPassed::Welcome(welcome.into());
    proto::ServerMsg::ChatItem(proto::ChatItem { order, at: order, what })
}

/// The chat `id`, `devices` in it, this home standing as `you` says.
fn status(relay: &bytes::Bytes, id: [u8; 32], devices: Vec<[u8; 32]>, you: proto::ChatStanding) -> proto::ChatStatus {
    let (id, epoch) = (id.to_vec().into(), u64::from(matches!(you, proto::ChatStanding::Joining { .. })));
    let info =
        proto::ChatInfo { id, epoch, devices, waiting: vec![], held_back: vec![], you, roles: vec![], unread: 0 };
    proto::ChatStatus { chat: proto::ChatNow::Open { relay: relay.clone(), info } }
}
