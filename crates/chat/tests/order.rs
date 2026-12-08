//! What the relay orders: one
//! commit to an epoch, first come; the rest are refused with a reason
//! and their authors build again.

use crate::support::rogue::{Rogue, leaf_of};
use crate::support::{Person, RelaySide, Room, say, text};
use mls_rs::mls_rules::{DefaultMlsRules, EncryptionOptions};
use yori_chat::{ChatRelay, Error, OwnCommit, Received, Refusal, Taken};

#[test]
fn of_two_commits_in_one_epoch_one_is_ordered_and_the_other_author_builds_again() {
    let mut room = Room::new();
    let (ben, cy, dee) = (Person::new(), Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let epoch = room.relay.epoch();

    // Ana adds Cy and Ben adds Dee, each before seeing the other's.
    let anas = room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key()).unwrap();
    let dees_package = dee.home.key_package().unwrap();
    let bens = ben_chat.add(&dees_package, &dee.key()).unwrap();
    assert!(matches!(room.relay.take(&anas.commit), Ok(Taken::Commit { .. })));
    assert_eq!(room.relay.take(&bens.commit), Err(Error::Refused(Refusal::StaleEpoch)));
    assert_eq!(room.relay.epoch(), epoch + 1);

    // Each takes the one that was ordered; Ben's own is dropped.
    assert!(matches!(room.ana_chat.receive(&anas.commit), Ok(Received::Commit { own: OwnCommit::Applied, .. })));
    assert!(matches!(ben_chat.receive(&anas.commit), Ok(Received::Commit { own: OwnCommit::Dropped, .. })));
    let mut cy_chat = cy.home.join(&anas.welcome.unwrap(), &room.relay_side.device_key.public()).unwrap().chat;
    assert_eq!(ben_chat.devices().unwrap().len(), 3);

    // Ben builds his change again in the new epoch, and it is ordered.
    let again = ben_chat.add(&dees_package, &dee.key()).unwrap();
    assert!(matches!(room.relay.take(&again.commit), Ok(Taken::Commit { .. })));
    assert!(matches!(ben_chat.receive(&again.commit), Ok(Received::Commit { own: OwnCommit::Applied, .. })));
    room.ana_chat.receive(&again.commit).unwrap();
    cy_chat.receive(&again.commit).unwrap();
    let mut dee_chat = dee.home.join(&again.welcome.unwrap(), &room.relay_side.device_key.public()).unwrap().chat;
    say(&mut dee_chat, &mut room.relay, "all four", &mut [&mut room.ana_chat, &mut ben_chat, &mut cy_chat]);
}

#[test]
fn a_second_commit_waits_for_the_first_or_its_withdrawal() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let first = room.ana_chat.add(&ben.home.key_package().unwrap(), &ben.key()).unwrap();
    let package = cy.home.key_package().unwrap();
    assert_eq!(room.ana_chat.add(&package, &cy.key()), Err(Error::CommitWaiting));
    assert_eq!(room.ana_chat.commit(), Err(Error::CommitWaiting));

    // The relay refused the first for good: withdrawn, it never happens.
    room.ana_chat.withdraw().unwrap();
    let second = room.ana_chat.add(&package, &cy.key()).unwrap();
    assert!(matches!(room.relay.take(&second.commit), Ok(Taken::Commit { .. })));
    assert!(matches!(room.ana_chat.receive(&second.commit), Ok(Received::Commit { own: OwnCommit::Applied, .. })));
    assert_eq!(room.ana_chat.receive(&first.commit), Err(Error::Refused(Refusal::StaleEpoch)));
    assert_eq!(room.ana_chat.devices().unwrap(), [*room.ana.home.device(), *cy.home.device()]);
}

#[test]
fn a_request_dies_with_its_epoch_and_the_relay_asks_again() {
    let mut room = Room::new();
    let (ben, cy, dee) = (Person::new(), Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);

    // The relay asks in one epoch; a commit made without the request is
    // ordered before any device took it.
    let stale = room.relay.ask_removal(&cy.key()).unwrap().request;
    let mut dee_chat = room.let_in(&dee, &mut [&mut ben_chat, &mut cy_chat]);
    assert_eq!(ben_chat.receive(&stale), Err(Error::Refused(Refusal::StaleEpoch)));

    let again = room.relay.ask_removal(&cy.key()).unwrap().request;
    for chat in [&mut room.ana_chat, &mut ben_chat, &mut cy_chat, &mut dee_chat] {
        assert!(matches!(chat.receive(&again), Ok(Received::Proposal(_))));
    }
    let change = dee_chat.commit().unwrap();
    assert!(matches!(room.relay.take(&change.commit), Ok(Taken::Commit { .. })));
    assert_eq!(room.relay.devices().unwrap().len(), 3);
}

#[test]
fn the_relay_goes_on_from_the_state_each_step_told_it_to_keep() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let change = room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key()).unwrap();
    let Ok(Taken::Commit { state, .. }) = room.relay.take(&change.commit) else { panic!("the relay orders it") };
    let side = &room.relay_side;
    let restore = |state: &[u8]| ChatRelay::restore(&side.key, &side.identity, state, side.clock.clone());
    let mut relay = restore(&state).unwrap();
    assert_eq!((relay.id(), relay.epoch()), (room.ana_chat.id().clone(), 2));
    assert_eq!(relay.devices().unwrap().len(), 3);
    room.ana_chat.receive(&change.commit).unwrap();
    ben_chat.receive(&change.commit).unwrap();

    // Its own request is in the state it is handed with it: restored
    // from that, it takes the commit that carries the request. Restored
    // from the state before, it wouldn't know the request.
    let asked = relay.ask_removal(&ben.key()).unwrap();
    room.ana_chat.receive(&asked.request).unwrap();
    let removal = room.ana_chat.commit().unwrap();
    let Ok(Taken::Commit { commit, .. }) = restore(&asked.state).unwrap().take(&removal.commit) else {
        panic!("the relay orders it")
    };
    assert_eq!(commit.removed.len(), 1);
    assert!(matches!(restore(&state).unwrap().take(&removal.commit), Err(Error::Refused(Refusal::Invalid(_)))));
    assert_eq!(restore(b"not a state").err(), Some(Error::Refused(Refusal::Malformed)));
}

#[test]
fn a_chat_is_joined_and_followed_only_with_the_relay_it_names() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let elsewhere = RelaySide::new();
    let change = room.ana_chat.add(&ben.home.key_package().unwrap(), &ben.key()).unwrap();
    room.relay.take(&change.commit).unwrap();
    room.ana_chat.receive(&change.commit).unwrap();
    let welcome = change.welcome.unwrap();
    let joined = ben.home.join(&welcome, &elsewhere.device_key.public());
    assert_eq!(joined.err(), Some(Error::Refused(Refusal::WrongRelay)));
    // A welcome is for the one it was made for.
    assert!(matches!(cy.home.join(&welcome, &room.relay_side.device_key.public()), Err(Error::Refused(_))));

    let state = room.ana_chat.public_state().unwrap();
    let other = ChatRelay::observe(&elsewhere.key, &elsewhere.identity, &state, elsewhere.clock.clone());
    assert_eq!(other.err(), Some(Error::Refused(Refusal::WrongRelay)));
}

#[test]
fn a_change_sealed_so_the_relay_cannot_check_it_is_refused() {
    let mut room = Room::new();
    let ben = Person::new();
    let ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let sealing = DefaultMlsRules::new().with_encryption_options(EncryptionOptions::new(true, Default::default()));
    let mut rogue_ben = Rogue::with_rules_and_keys_of(sealing, &ben).load(&id);
    let ana_leaf = leaf_of(&rogue_ben, &room.ana.key());
    let hidden = rogue_ben.propose_remove(ana_leaf, Vec::new()).unwrap().to_bytes().unwrap();
    assert_eq!(room.relay.take(&hidden), Err(Error::Refused(Refusal::SealedChange)));
    assert_eq!(room.relay.epoch(), room.ana_chat.epoch());
    let after = room.ana_chat.send(text("unchanged")).unwrap();
    assert_eq!(room.relay.take(&after.ciphertext), Ok(Taken::Message));
}

#[test]
fn a_change_the_callers_rules_refuse_leaves_the_relay_as_it_was_and_may_be_taken_after() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let epoch = room.relay.epoch();
    let renewal = ben_chat.commit().unwrap();
    let refused = room.relay.take_if(&renewal.commit, |taken| match taken {
        Taken::Commit { .. } => Err("not by this machine's rules"),
        other => Ok(other),
    });
    assert_eq!(refused, Ok(Err("not by this machine's rules")));
    assert_eq!(room.relay.epoch(), epoch, "the relay is as it was");
    // So the same commit is the first of its epoch still.
    assert!(matches!(room.relay.take(&renewal.commit), Ok(Taken::Commit { .. })));
    assert_eq!(room.relay.epoch(), epoch + 1);
}

#[test]
fn a_commit_a_device_must_take_to_follow_the_chat_is_known_by_its_header_taken_or_not() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let renewal = room.ana_chat.commit().unwrap().commit;
    assert!(matches!(room.relay.take(&renewal), Ok(Taken::Commit { .. })));
    room.ana_chat.receive(&renewal).unwrap();
    // Damaged on its way: refused, and still the change ben must take.
    let mut damaged = renewal.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 0xff;
    assert!(ben_chat.receive(&damaged).is_err());
    assert!(ben_chat.is_current_commit(&damaged) && ben_chat.is_current_commit(&renewal));
    // Taken, it is past; a message is no commit.
    ben_chat.receive(&renewal).unwrap();
    assert!(!ben_chat.is_current_commit(&renewal));
    let sent = room.ana_chat.send(text("hello")).unwrap();
    assert!(!ben_chat.is_current_commit(&sent.ciphertext));
}

#[test]
fn a_commit_of_another_chat_is_no_change_this_device_must_take() {
    let mut room = Room::new();
    let ben = Person::new();
    let ben_chat = room.let_in(&ben, &mut []);
    // Another chat of the same devices, a commit or two on.
    let mut other = Room::new();
    let mut renewals = Vec::new();
    for _ in 0..2 {
        let renewal = other.ana_chat.commit().unwrap().commit;
        other.relay.take(&renewal).unwrap();
        other.ana_chat.receive(&renewal).unwrap();
        renewals.push(renewal);
    }
    assert!(renewals.iter().all(|renewal| !ben_chat.is_current_commit(renewal)));
}

#[test]
fn something_of_a_later_epoch_than_a_devices_is_known_by_its_header_and_nothing_of_its_own() {
    let mut room = Room::new();
    let ben = Person::new();
    let ben_chat = room.let_in(&ben, &mut []);
    let now = room.ana_chat.send(text("in ben's epoch")).unwrap();
    assert!(!ben_chat.is_of_a_later_epoch(&now.ciphertext));
    // Ben misses a commit: what is sealed after it is of a later epoch.
    let renewal = room.ana_chat.commit().unwrap().commit;
    room.relay.take(&renewal).unwrap();
    room.ana_chat.receive(&renewal).unwrap();
    let later = room.ana_chat.send(text("after the commit ben missed")).unwrap();
    assert!(ben_chat.is_of_a_later_epoch(&later.ciphertext));
    assert!(!ben_chat.is_of_a_later_epoch(&renewal), "the commit of ben's own epoch");
    assert!(!ben_chat.is_of_a_later_epoch(b"not a message"));
}
