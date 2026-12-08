//! What the session's machine orders and refuses: one
//! commit to an epoch, the rest refused with the epoch to build for; no
//! device added without a role in the session, or without its welcome;
//! and a refusal leaves the chat as it was.

use super::harness::{Person, Room, Took, stranger};
use bytes::Bytes;
use yori_chat::OwnCommit;
use yori_proto::chat::MAX_CHAT_CHANGE;
use yori_proto::{ChatPost, ChatRefusal, Role, ServerMsg};

/// Someone with a role in the session who gave key packages and waits.
async fn waiting(room: &Room, name: &str) -> Person {
    let mut person = Person::member(&room.d, name, "api", Role::Editor).await;
    person.watch().await;
    assert!(matches!(person.give_key_packages(2).await, ServerMsg::Done { .. }));
    person
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_commits_for_one_epoch_the_first_is_ordered_and_the_other_is_told_to_build_again() {
    let mut room = Room::new().await;
    // Another device of the owner's: only an owner's device adds.
    let mut ben = room.paired("ben").await;
    let (cy, dee) = (waiting(&room, "cy").await, waiting(&room, "dee").await);
    let epoch = ben.chat.as_ref().unwrap().epoch();

    // Alice adds Cy and Ben adds Dee, each before seeing the other's.
    let alices = room.alice.adding(&cy.key()).await;
    let dees = ben.key_package_of(&dee.key()).await;
    let bens = ben.adding_with(&dees, &dee.key());
    let ordered = room.alice.post(alices).await.unwrap().0;
    assert_eq!(ben.post(bens).await, Err(ChatRefusal::StaleEpoch { epoch: epoch + 1 }));

    // Ben takes the one that was ordered, which drops his own, and builds
    // his change again for the epoch he was told.
    let Took::Commit(_, own) = ben.take().await else { panic!("no commit") };
    assert_eq!((own, ben.taken), (OwnCommit::Dropped, ordered));
    assert_eq!(ben.chat.as_ref().unwrap().epoch(), epoch + 1);
    // With the key package he has: the relay gives him no second of Dee's.
    let again = ben.adding_with(&dees, &dee.key());
    assert!(ben.post(again).await.is_ok());
    assert!(matches!(ben.take().await, Took::Commit(_, OwnCommit::Applied)));
    assert!(matches!(room.alice.take().await, Took::Commit(_, OwnCommit::Applied)));
    assert!(matches!(room.alice.take().await, Took::Commit(_, OwnCommit::NoneWaiting)));
    assert_eq!(room.alice.chat.as_ref().unwrap().devices().unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_that_adds_a_device_with_no_role_is_refused_and_the_chat_is_as_it_was() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    let (eve, package) = stranger();
    let chat = room.alice.chat.as_mut().unwrap();
    let epoch = chat.epoch();
    let change = chat.add(&package, &eve).unwrap();
    let add = ChatPost::Add { commit: change.commit.into(), welcome: change.welcome.unwrap().into() };
    assert_eq!(room.alice.post(add).await, Err(ChatRefusal::NoRole { device: *eve.as_bytes() }));

    // Nothing was passed on, and the relay is where it was: the chat goes
    // on in the same epoch.
    room.alice.chat.as_mut().unwrap().withdraw().unwrap();
    room.alice.say("still two of us").await;
    assert_eq!(ben.take().await, Took::Said("still two of us".into()));
    ben.unwatch().await;
    let status = ben.watch().await.open().cloned().unwrap();
    assert_eq!((status.epoch, status.devices), (epoch, vec![room.alice.device(), ben.device()]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_add_goes_with_its_welcome_and_a_welcome_only_with_an_add() {
    let mut room = Room::new().await;
    let cy = waiting(&room, "cy").await;
    let ChatPost::Add { commit, welcome } = room.alice.adding(&cy.key()).await else { panic!("no add") };
    // The commit alone would leave Cy in the chat with no way in.
    assert_eq!(room.alice.post(ChatPost::ToChat(commit.clone())).await, Err(ChatRefusal::WelcomeMissing));
    // A welcome with something that adds nobody.
    let sent = room.alice.chat.as_mut().unwrap().send(yori_chat::Text::new("no add").unwrap()).unwrap();
    let not_an_add = ChatPost::Add { commit: sent.ciphertext.into(), welcome: welcome.clone() };
    assert_eq!(room.alice.post(not_an_add).await, Err(ChatRefusal::NothingAdded));
    // Neither refusal moved the chat: the add itself is still ordered.
    assert!(room.alice.post(ChatPost::Add { commit, welcome }).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_too_big_or_not_the_chats_is_refused_saying_which() {
    let mut room = Room::new().await;
    let big = ChatPost::ToChat(Bytes::from(vec![0; MAX_CHAT_CHANGE + 1]));
    assert_eq!(room.alice.post(big).await, Err(ChatRefusal::TooBig { most: MAX_CHAT_CHANGE as u32 }));
    let noise = ChatPost::ToChat(Bytes::from_static(b"not from this chat"));
    assert!(matches!(room.alice.post(noise).await, Err(ChatRefusal::Invalid { .. })));
    let history = ChatPost::History { to: room.alice.device(), piece: Bytes::from(vec![0; 97 << 10]) };
    assert_eq!(room.alice.post(history).await, Err(ChatRefusal::TooBig { most: 96 << 10 }));
    // The chat goes on.
    room.alice.say("still here").await;
    assert_eq!(room.alice.take().await, Took::Own);
}
