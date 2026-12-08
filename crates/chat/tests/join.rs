//! Joining a chat by a welcome: what it says of who added
//! this device, and that it never replaces a chat the home has.

use crate::support::rogue::Rogue;
use crate::support::{Person, Room, say};
use mls_rs::MlsMessage;
use yori_chat::{ChatId, ChatRelay, Error, MAX_CHAT_ID, Refusal};

#[test]
fn a_welcome_never_takes_the_place_of_a_stored_chat() {
    let mut room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    let relay = room.relay_side.device_key.public();

    // Mallory makes a group of her own with the chat's id and its relay,
    // and adds Ben with a key package of his that he handed out.
    let mut fake = Rogue::with_keys_of(&mallory).start_chat(&id, &room.relay_side);
    let package = MlsMessage::from_bytes(&ben.home.key_package().unwrap()).unwrap();
    let commit = fake.commit_builder().add_member(package).unwrap().build().unwrap();
    let welcome = commit.welcome_messages[0].to_bytes().unwrap();

    let stored = Some(Error::Refused(Refusal::ChatAlreadyStored));
    assert_eq!(ben.home.join(&welcome, &relay).err(), stored, "while the chat is open");
    drop(ben_chat);
    assert_eq!(ben.home.join(&welcome, &relay).err(), stored, "and while it is closed");

    // Ben's chat is the one he had, after a restart too.
    let ben = ben.restarted();
    let mut ben_chat = ben.home.load(&id).unwrap();
    assert_eq!(ben_chat.devices().unwrap(), [*room.ana.home.device(), *ben.home.device()]);
    say(&mut room.ana_chat, &mut room.relay, "only us", &mut [&mut ben_chat]);
    say(&mut ben_chat, &mut room.relay, "as before", &mut [&mut room.ana_chat]);
}

#[test]
fn joining_says_which_device_added_this_one() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let change = ben_chat.add(&cy.home.key_package().unwrap(), &cy.key()).unwrap();
    room.relay.take(&change.commit).unwrap();
    ben_chat.receive(&change.commit).unwrap();
    let joined = cy.home.join(&change.welcome.unwrap(), &room.relay_side.device_key.public()).unwrap();
    assert_eq!(joined.added_by, *ben.home.device());
    assert_eq!(joined.chat.devices().unwrap().len(), 3);
}

#[test]
fn a_chat_whose_id_is_longer_than_a_chats_is_refused_by_a_device_and_its_relay() {
    let room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let long = ChatId::from_bytes(vec![7; MAX_CHAT_ID + 1]);
    let mut made = Rogue::with_keys_of(&mallory).start_chat(&long, &room.relay_side);
    let package = MlsMessage::from_bytes(&ben.home.key_package().unwrap()).unwrap();
    let commit = made.commit_builder().add_member(package).unwrap().build().unwrap();
    made.apply_pending_commit().unwrap();
    let welcome = commit.welcome_messages[0].to_bytes().unwrap();
    let too_long = Some(Error::Refused(Refusal::IdTooLong));
    assert_eq!(ben.home.join(&welcome, &room.relay_side.device_key.public()).err(), too_long);
    let public_state = made.group_info_message(true).unwrap().to_bytes().unwrap();
    let side = &room.relay_side;
    let observed = ChatRelay::observe(&side.key, &side.identity, &public_state, side.clock.clone());
    assert_eq!(observed.err(), too_long, "the relay follows no such chat either");
    // One of a chat's length is joined as ever.
    let fits = ChatId::from_bytes(vec![7; MAX_CHAT_ID]);
    let mut made = Rogue::with_keys_of(&mallory).start_chat(&fits, &room.relay_side);
    let package = MlsMessage::from_bytes(&ben.home.key_package().unwrap()).unwrap();
    let commit = made.commit_builder().add_member(package).unwrap().build().unwrap();
    let welcome = commit.welcome_messages[0].to_bytes().unwrap();
    assert!(ben.home.join(&welcome, &room.relay_side.device_key.public()).is_ok());
}

#[test]
fn a_chat_is_made_with_the_id_it_is_given_and_never_over_one_the_store_holds() {
    let room = Room::new();
    let made_again = room.ana.home.create(&room.relay_side.identity, room.ana_chat.id());
    assert_eq!(made_again.err(), Some(Error::Refused(Refusal::ChatAlreadyStored)));
    let id = crate::support::new_chat_id();
    let other = room.ana.home.create(&room.relay_side.identity, &id).unwrap();
    assert_eq!(other.id(), &id);
    let too_long = room.ana.home.create(&room.relay_side.identity, &ChatId::from_bytes(vec![3; MAX_CHAT_ID + 1]));
    assert_eq!(too_long.err(), Some(Error::Refused(Refusal::IdTooLong)));
}
