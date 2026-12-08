//! Chat through the client crate: the plumbing a
//! client's chat is built on, against a real daemon in a scratch
//! home, with the cryptography done here by `yori-chat` as a client
//! will; and against a daemon a test plays, for every refusal as a value
//! and a daemon too old to be asked.

use crate::support::{Machine, within};
use std::sync::Arc;
use yori_chat::{ChatKey, Clock, Home, MemoryStores, RelayIdentity, Text, Time};
use yori_client::chat::{End, Event, Item, Now, Passed, Post, Refusal, Standing, Status, Watch};
use yori_client::fake::{self, proto};
use yori_client::{Client, Error, Feature, SessionId, Size, StartTerminal};

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}

async fn next(watch: &mut Watch) -> Event {
    within("the chat's watch", watch.next()).await.expect("the watch ended")
}

async fn session_of(client: &Client) -> SessionId {
    let what = StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: Size { cols: 80, rows: 24 },
        keep: Some(false),
        conversation: None,
    };
    within("starting a terminal", client.start(what)).await.unwrap().session
}

#[tokio::test]
async fn a_device_opens_a_sessions_chat_posts_to_it_and_is_passed_what_is_held_until_it_takes_it() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    assert!(bob.can(Feature::Chat));
    let session = session_of(&bob).await;

    let mut watch = bob.watch_chat(&session).unwrap();
    let Event::Watching { status, session: watched, held: 0 } = next(&mut watch).await else { panic!("not watching") };
    assert_eq!(watched, session, "the session as the machine resolved it");
    let Now::None { next: first, .. } = &status.chat else { panic!("a chat already: {status:?}") };
    // This home's chat key, bound by its device key, which a client of
    // the home reads; the chat names the machine's relay identity.
    let device_key = yori_net::key::load(&studio.home).unwrap();
    let key = ChatKey::generate().unwrap();
    let bound = key.bind(&device_key);
    let home = Home::new(key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
    let relay = RelayIdentity::from_bytes(status.relay().expect("a relay")).unwrap();
    assert_eq!(*relay.device(), device_key.public(), "the relay is this machine's, signed by its device key");
    // The session's first chat, its id beginning with the machine's next.
    let id = proto::chat_id::chat_id(first, &[4; 16]);
    let mut chat = home.create(&relay, &yori_chat::ChatId::from_bytes(id.to_vec())).unwrap();

    assert_eq!(bob.open_chat(&session, chat.public_state().unwrap()).await, Ok(Ok(())));
    assert_eq!(bob.open_chat(&session, chat.public_state().unwrap()).await, Ok(Err(Refusal::AlreadyOpen)));
    let Event::News(opened) = next(&mut watch).await else { panic!("no news") };
    let info = opened.open().cloned().unwrap();
    assert_eq!((info.devices, info.you), (vec![*device_key.public().as_bytes()], Standing::Inside));

    // What it posts comes back in its place, and again on the next
    // connection until it says it took it.
    let sent = chat.send(Text::new("hello").unwrap()).unwrap();
    let posted = bob.post_chat(&session, Post::ToChat(sent.ciphertext.clone())).await.unwrap().unwrap();
    let held = Item { order: posted.order, at: posted.at, what: Passed::ToChat(sent.ciphertext) };
    assert_eq!(next(&mut watch).await, Event::Item(held.clone()));
    studio.restart();
    assert_eq!(next(&mut watch).await, Event::Away);
    // The watch says the newest item that waits for it, untaken.
    let watching = next(&mut watch).await;
    assert!(
        matches!(watching, Event::Watching { status: Status { chat: Now::Open { .. } }, held, .. } if held == posted.order),
        "{watching:?}"
    );
    assert_eq!(next(&mut watch).await, Event::Item(held));
    assert_eq!(
        within("saying it was taken", bob.chat_taken(&session, chat.id().as_bytes(), posted.order)).await,
        Ok(Ok(()))
    );

    // Key packages are for a device outside the chat to be let in with:
    // given, and one taken by each device in the chat: the same one
    // again when it asks again.
    let packages = vec![home.key_package().unwrap()];
    assert_eq!(bob.give_chat_key_packages(&session, packages.clone()).await, Ok(Ok(())));
    let device = *device_key.public().as_bytes();
    assert_eq!(bob.chat_key_package(&session, device).await, Ok(Ok(packages[0].clone())));
    assert_eq!(bob.chat_key_package(&session, device).await, Ok(Ok(packages[0].clone())));
}

#[tokio::test]
async fn a_daemon_a_test_plays_refuses_as_values_ends_a_watch_and_one_before_chat_is_never_asked() {
    let (client, mut daemon) = fake::client(proto::PROTOCOL_VERSION, 1).await.unwrap();
    let session = SessionId::new("api");
    let device = [7; 32];
    let refusals = [
        (proto::ChatRefusal::NoChat, Refusal::NoChat),
        (proto::ChatRefusal::NotInChat { device }, Refusal::NotInChat(device)),
        (proto::ChatRefusal::StaleEpoch { epoch: 4 }, Refusal::StaleEpoch(4)),
        (proto::ChatRefusal::NoRole { device }, Refusal::NoRole(device)),
        (proto::ChatRefusal::WelcomeMissing, Refusal::WelcomeMissing),
        (proto::ChatRefusal::NothingAdded, Refusal::NothingAdded),
        (proto::ChatRefusal::OutsideLifetime, Refusal::OutsideLifetime),
        (proto::ChatRefusal::TooBig { most: 8192 }, Refusal::TooBig(8192)),
        (proto::ChatRefusal::Invalid { why: "no".into() }, Refusal::Invalid("no".into())),
        (proto::ChatRefusal::NoKeyPackage, Refusal::NoKeyPackage),
        (proto::ChatRefusal::NotYoursToRemove { device }, Refusal::NotYoursToRemove(device)),
        (proto::ChatRefusal::HoldingTooMuch { most: 9 }, Refusal::HoldingTooMuch(9)),
        (proto::ChatRefusal::OwnersOnly, Refusal::OwnersOnly),
    ];
    let play = async {
        for (refusal, _) in refusals.clone() {
            let (0, proto::ClientMsg::ChatPost { id, session, post }) = daemon.next().await else { panic!("no post") };
            assert_eq!(
                (session.as_str(), post),
                ("api", proto::ChatPost::Add { commit: "c".into(), welcome: "w".into() })
            );
            daemon.send(0, &proto::ServerMsg::ChatRefused { id, refusal }).await;
        }
        // A watch refused as a value, then one that ends by itself.
        let (0, proto::ClientMsg::ChatWatch { id, .. }) = daemon.next().await else { panic!("no watch") };
        daemon.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NotThisHome }).await;
        let (0, proto::ClientMsg::ChatWatch { id, .. }) = daemon.next().await else { panic!("no watch") };
        let status = proto::ChatStatus { chat: proto::ChatNow::None { relay: "r".into(), next: [3; 16] } };
        daemon.send(5, &proto::ServerMsg::ChatWatching { id, status, session: 9, held: 0 }).await;
        daemon.send(5, &proto::ServerMsg::ChatEnded(proto::ChatEnd::NoRole)).await;
        assert_eq!(daemon.next_on(5).await, proto::ClientMsg::Close);
    };
    let ask = async {
        for (_, refusal) in refusals.clone() {
            let add = Post::Add { commit: b"c".to_vec(), welcome: b"w".to_vec() };
            assert_eq!(client.post_chat(&session, add).await, Ok(Err(refusal)));
        }
        let mut refused = client.watch_chat(&session).unwrap();
        assert_eq!(next(&mut refused).await, Event::Ended(End::Refused(Refusal::NotThisHome)));
        assert_eq!(refused.next().await, None);
        let mut watch = client.watch_chat(&session).unwrap();
        let status = Status { chat: Now::None { relay: b"r".to_vec(), next: [3; 16] } };
        assert_eq!(
            next(&mut watch).await,
            Event::Watching { session: SessionId::new(proto::id_address(9)), status, held: 0 }
        );
        assert_eq!(next(&mut watch).await, Event::Ended(End::NoRole));
        assert_eq!(watch.next().await, None);
    };
    within("every request", async { tokio::join!(ask, play) }).await;

    // A daemon of the version before says no "chat": never asked.
    let (older, _daemon) = fake::client(proto::CHAT_SINCE - 1, 1).await.unwrap();
    assert!(!older.can(Feature::Chat));
    assert!(matches!(older.watch_chat(&session), Err(Error::NotAnswered(_))));
    let asked = older.chat_taken(&session, b"a chat", 1).await;
    assert!(matches!(&asked, Err(Error::NotAnswered(why)) if why.contains("too old for chat")), "{asked:?}");
}
