//! People in a session chat through its machine: two
//! devices both ways, then three, a Viewer among them; each thing posted
//! reaches every device in the chat in one order, a welcome and the
//! chat's history only the newcomer.

use super::harness::{Room, Took};
use yori_chat::OwnCommit;
use yori_proto::{ChatStanding, Role, ServerMsg};

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_chat_both_ways_through_the_sessions_machine() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;

    let hello = room.alice.say("hello ben").await;
    assert_eq!(ben.take().await, Took::Said("hello ben".into()));
    assert_eq!(ben.taken, hello, "everyone is told the order the machine gave it");
    let reply = ben.say("hello alice").await;
    assert!(reply > hello);
    // Her own comes back to her too, in its place: one order for all.
    assert_eq!(room.alice.take().await, Took::Own);
    assert_eq!(room.alice.taken, hello);
    assert_eq!(room.alice.take().await, Took::Said("hello alice".into()));
    assert_eq!(room.alice.taken, reply);
    assert_eq!(room.alice.heard(), ["hello ben", "hello alice"]);
    assert_eq!(ben.heard(), ["hello ben", "hello alice"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_third_makes_it_a_group_and_a_viewer_chats_too() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    room.alice.say("before cy").await;
    assert_eq!(ben.take().await, Took::Said("before cy".into()));

    // Cy is a Viewer. Ben is passed the commit that adds Cy, never
    // the welcome or the history, which are for Cy alone.
    let mut cy = room.joined("cy", Role::Viewer).await;
    let Took::Commit(commit, OwnCommit::NoneWaiting) = ben.take().await else { panic!("no commit") };
    assert_eq!(commit.added.iter().map(|device| *device.device()).collect::<Vec<_>>(), [cy.key()]);
    assert_eq!(cy.heard(), ["before cy"], "the newcomer has the chat's history");

    cy.say("from cy").await;
    assert_eq!(ben.take().await, Took::Said("from cy".into()));
    ben.say("from ben").await;
    assert_eq!(cy.take().await, Took::Own);
    assert_eq!(cy.take().await, Took::Said("from ben".into()));
    assert_eq!(cy.heard(), ["before cy", "from cy", "from ben"]);
    assert_eq!(ben.heard(), ["before cy", "from cy", "from ben"]);

    // What the machine says of the chat: who is in it, nobody waiting.
    cy.unwatch().await;
    let chat = cy.watch().await.open().cloned().unwrap();
    assert_eq!(chat.devices, [room.alice.device(), ben.device(), cy.device()]);
    assert_eq!((chat.waiting, chat.you), (vec![], ChatStanding::Inside));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_has_one_chat_the_first_opened_and_the_rest_wait_to_be_let_in() {
    let mut room = Room::unopened().await;
    let mut cy = super::harness::Person::member(&room.d, "cy", "api", Role::Editor).await;
    let mut ben = super::harness::Person::paired(&room.d, &mut room.alice.link, "ben", "api").await;
    let before = room.alice.watch().await;
    assert_eq!(before.open(), None);
    assert_eq!(ben.watch().await.relay(), before.relay(), "everyone is told the one relay identity");

    // A member doesn't open it: a chat starts with
    // a device that can let others in, one of an owner of the machine.
    cy.watch().await;
    let members = cy.open().await;
    assert!(
        matches!(members, ServerMsg::ChatRefused { refusal: yori_proto::ChatRefusal::OwnersOnly, .. }),
        "{members:?}"
    );
    assert!(matches!(ben.open().await, ServerMsg::Done { .. }), "the first owner's device to open it");
    let refused = room.alice.open().await;
    let ServerMsg::ChatRefused { refusal, .. } = refused else { panic!("{refused:?}") };
    assert_eq!(refusal, yori_proto::ChatRefusal::AlreadyOpen);

    // Both watches are told the chat exists; alice gives key packages and
    // is told to be waiting, to ben too.
    let opened = room.alice.news().await.open().cloned().unwrap();
    assert_eq!((opened.devices.clone(), opened.you), (vec![ben.device()], ChatStanding::Outside { key_packages: 0 }));
    assert_eq!(ben.news().await.open().cloned().unwrap().you, ChatStanding::Inside);
    assert!(matches!(room.alice.give_key_packages(3).await, ServerMsg::Done { .. }));
    assert_eq!(room.alice.news().await.open().cloned().unwrap().you, ChatStanding::Outside { key_packages: 3 });
    assert_eq!(ben.news().await.open().cloned().unwrap().waiting, [room.alice.device()]);

    ben.let_in(&room.alice.key()).await;
    assert_eq!(room.alice.take().await, Took::Joined);
    room.alice.unwatch().await;
    let now = room.alice.watch().await.open().cloned().unwrap();
    assert_eq!((now.waiting, now.you), (vec![], ChatStanding::Inside));
}
