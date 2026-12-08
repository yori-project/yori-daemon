//! A chat's state lives in the stores given in: a client
//! that stops and starts reads on, and nothing sealed leaves a chat
//! before the state that sealed it is stored.

use crate::support::{Person, Room, say, text};
use yori_chat::store::GroupStateStorage;
use yori_chat::{ChatId, Error, Failure, OwnCommit, Received, Taken};

#[test]
fn a_device_reloaded_from_its_store_reads_and_writes_on() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    say(&mut ben_chat, &mut room.relay, "before the restart", &mut [&mut room.ana_chat]);
    drop(ben_chat);

    let ben = ben.restarted();
    let mut ben_chat = ben.home.load(&id).unwrap();
    assert_eq!(ben_chat.devices().unwrap().len(), 2);
    say(&mut room.ana_chat, &mut room.relay, "are you back?", &mut [&mut ben_chat]);
    let reply = say(&mut ben_chat, &mut room.relay, "I am", &mut [&mut room.ana_chat]);
    assert_eq!(reply.counter(), 1, "its counter went on from the store's");
    // And it commits: its keys are renewed from the stored state.
    let renewal = ben_chat.commit().unwrap();
    assert!(matches!(room.relay.take(&renewal.commit), Ok(Taken::Commit { .. })));
    ben_chat.receive(&renewal.commit).unwrap();
    room.ana_chat.receive(&renewal.commit).unwrap();
    say(&mut ben_chat, &mut room.relay, "renewed", &mut [&mut room.ana_chat]);
}

#[test]
fn a_key_package_made_before_a_restart_still_joins() {
    let mut room = Room::new();
    let ben = Person::new();
    let package = ben.home.key_package().unwrap();
    let ben = ben.restarted();
    let change = room.ana_chat.add(&package, &ben.key()).unwrap();
    room.relay.take(&change.commit).unwrap();
    room.ana_chat.receive(&change.commit).unwrap();
    let relay = room.relay_side.device_key.public();
    let mut ben_chat = ben.home.join(&change.welcome.clone().unwrap(), &relay).unwrap().chat;
    say(&mut room.ana_chat, &mut room.relay, "welcome", &mut [&mut ben_chat]);
    // Its secrets left the store when it was used.
    drop(ben_chat);
    assert!(ben.home.join(&change.welcome.unwrap(), &relay).is_err());
}

#[test]
fn a_commit_that_waits_survives_a_restart_and_is_applied_when_handed_back() {
    let mut room = Room::new();
    let ben = Person::new();
    let change = room.ana_chat.add(&ben.home.key_package().unwrap(), &ben.key()).unwrap();
    let id = room.ana_chat.id().clone();
    drop(room.ana_chat);

    let ana = room.ana.restarted();
    let mut ana_chat = ana.home.load(&id).unwrap();
    assert_eq!(ana_chat.commit(), Err(Error::CommitWaiting));
    assert!(matches!(room.relay.take(&change.commit), Ok(Taken::Commit { .. })));
    assert!(matches!(ana_chat.receive(&change.commit), Ok(Received::Commit { own: OwnCommit::Applied, .. })));
    assert_eq!(ana_chat.devices().unwrap().len(), 2);
}

#[test]
fn what_was_sealed_is_stored_before_it_is_handed_out() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let id = room.ana_chat.id().clone();

    // Ana's client seals a message and stops at once. Started again from
    // its store it seals the next with the next key: were the state
    // stored only later, both would be sealed with one key and Ben
    // would refuse the second.
    let first = room.ana_chat.send(text("first")).unwrap();
    drop(room.ana_chat);
    let ana = room.ana.restarted();
    let mut ana_chat = ana.home.load(&id).unwrap();
    let second = ana_chat.send(text("second")).unwrap();
    assert_eq!((first.message.counter(), second.message.counter()), (0, 1));
    assert_eq!(ben_chat.receive(&first.ciphertext), Ok(Received::Message(first.message)));
    assert_eq!(ben_chat.receive(&second.ciphertext), Ok(Received::Message(second.message)));
}

#[test]
fn nothing_leaves_a_chat_whose_store_refused_the_state_and_it_is_loaded_again() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let id = room.ana_chat.id().clone();

    room.ana.stores.groups.set_broken(true);
    let failed = Error::Failed(Failure::Store("no space left".into()));
    assert_eq!(room.ana_chat.send(text("lost")), Err(failed), "no ciphertext comes back");
    // The chat in memory is ahead of its store: it does nothing more,
    // even with the store back.
    room.ana.stores.groups.set_broken(false);
    assert_eq!(room.ana_chat.send(text("lost too")), Err(Error::StoreBehind));
    assert_eq!(room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key()), Err(Error::StoreBehind));
    assert_eq!(room.ana_chat.commit(), Err(Error::StoreBehind));
    assert_eq!(room.ana_chat.receive(b"anything"), Err(Error::StoreBehind));

    // Loaded again, the message that never left took no counter, and
    // Ben reads what comes next.
    drop(room.ana_chat);
    room.ana_chat = room.ana.home.load(&id).unwrap();
    let read = say(&mut room.ana_chat, &mut room.relay, "kept", &mut [&mut ben_chat]);
    assert_eq!(read.counter(), 0);
}

#[test]
fn a_commit_the_store_refused_leaves_none_waiting() {
    let mut room = Room::new();
    let cy = Person::new();
    let id = room.ana_chat.id().clone();
    room.ana.stores.groups.set_broken(true);
    let refused = room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key());
    assert_eq!(refused, Err(Error::Failed(Failure::Store("no space left".into()))), "no commit comes back");
    room.ana.stores.groups.set_broken(false);
    drop(room.ana_chat);
    room.ana_chat = room.ana.home.load(&id).unwrap();
    let mut cy_chat = room.let_in(&cy, &mut []);
    say(&mut cy_chat, &mut room.relay, "in", &mut [&mut room.ana_chat]);
}

#[test]
fn a_commit_taken_while_the_store_fails_is_told_after_a_reload() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    let change = room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key()).unwrap();
    room.relay.take(&change.commit).unwrap();

    ben.stores.groups.set_broken(true);
    let failed = Error::Failed(Failure::Store("no space left".into()));
    assert_eq!(ben_chat.receive(&change.commit), Err(failed));
    ben.stores.groups.set_broken(false);
    // Ben was never told Cy came in: this copy of the chat answers
    // nothing more, so nothing it knows and Ben doesn't is acted on.
    assert_eq!(ben_chat.receive(&change.commit), Err(Error::StoreBehind));
    assert_eq!(ben_chat.send(text("to whom?")), Err(Error::StoreBehind));
    drop(ben_chat);
    let mut ben_chat = ben.home.load(&id).unwrap();
    assert_eq!(ben_chat.devices().unwrap().len(), 2);
    let Ok(Received::Commit { commit, .. }) = ben_chat.receive(&change.commit) else { panic!("it is taken now") };
    assert_eq!(commit.added, [*cy.home.device()]);
    assert_eq!(ben_chat.devices().unwrap().len(), 3);
}

#[test]
fn a_message_taken_while_the_store_fails_is_read_after_a_reload() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    let sent = room.ana_chat.send(text("twice lucky")).unwrap();

    ben.stores.groups.set_broken(true);
    assert_eq!(ben_chat.receive(&sent.ciphertext), Err(Error::Failed(Failure::Store("no space left".into()))));
    ben.stores.groups.set_broken(false);
    drop(ben_chat);
    let mut ben_chat = ben.home.load(&id).unwrap();
    assert_eq!(ben_chat.receive(&sent.ciphertext), Ok(Received::Message(sent.message)));
}

#[test]
fn a_chat_is_open_once_in_a_home() {
    let room = Room::new();
    let id = room.ana_chat.id().clone();
    // A second copy of the state would seal with the first copy's keys.
    assert_eq!(room.ana.home.load(&id).err(), Some(Error::ChatOpen));
    drop(room.ana_chat);
    let again = room.ana.home.load(&id).unwrap();
    assert_eq!(again.id(), &id);

    let unknown = ChatId::from_bytes(vec![7; 32]);
    assert_eq!(room.ana.home.load(&unknown).err(), Some(Error::NoSuchChat));
    assert_eq!(room.ana.home.load(&unknown).err(), Some(Error::NoSuchChat), "a failed load holds nothing open");
}

#[test]
fn the_store_a_home_is_given_is_never_handed_a_past_epoch() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let renewal = ben_chat.commit().unwrap();
    room.relay.take(&renewal.commit).unwrap();
    ben_chat.receive(&renewal.commit).unwrap();
    room.ana_chat.receive(&renewal.commit).unwrap();
    // The test stores keep whatever they are given: a past epoch's keys
    // never reach them, every caller's store alike.
    let id = ben_chat.id().as_bytes().to_vec();
    for groups in [&room.ana.stores.groups, &ben.stores.groups] {
        assert!(groups.state(&id).unwrap().is_some());
        assert_eq!(groups.max_epoch_id(&id).unwrap(), None);
    }
}
