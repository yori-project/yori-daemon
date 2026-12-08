//! Who gets into a chat and who is put out: a device
//! is added only by a device that let it in, with a chat key its device
//! key signed; the relay can ask for a removal and never for an add.

use crate::support::rogue::{Rogue, rogue_relay};
use crate::support::{Person, Room, say, text};
use mls_rs::MlsMessage;
use yori_chat::{BindingError, Error, OwnCommit, Proposal, ProposedChange, Proposer, Received, Refusal, Removal};
use yori_chat::{RuleBreak, Taken};

#[test]
fn a_removed_device_reads_nothing_sent_after_the_removal() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    let before = room.ana_chat.send(text("cy can still read this")).unwrap();

    let change = room.ana_chat.remove(&cy.key()).unwrap();
    assert_eq!(change.welcome, None);
    let Ok(Taken::Commit { commit, .. }) = room.relay.take(&change.commit) else { panic!("the relay orders it") };
    let by_ana = Removal { device: *cy.home.device(), asked_by: Proposer::Device(*room.ana.home.device()) };
    assert_eq!(commit.removed, std::slice::from_ref(&by_ana));
    assert!(matches!(room.ana_chat.receive(&change.commit), Ok(Received::Commit { own: OwnCommit::Applied, .. })));
    assert!(matches!(ben_chat.receive(&change.commit), Ok(Received::Commit { own: OwnCommit::NoneWaiting, .. })));

    // What was sealed before the removal still opens; the removal says
    // who asked; nothing after it opens, now or after a restart.
    assert_eq!(cy_chat.receive(&before.ciphertext), Ok(Received::Message(before.message)));
    let Ok(Received::Removed(seen)) = cy_chat.receive(&change.commit) else { panic!("cy learns it is out") };
    assert_eq!(seen.removed, [by_ana]);
    let after = room.ana_chat.send(text("cy must not read this")).unwrap();
    assert_eq!(ben_chat.receive(&after.ciphertext), Ok(Received::Message(after.message)));
    assert_eq!(cy_chat.receive(&after.ciphertext), Err(Error::Refused(Refusal::Unreadable)));
    let id = cy_chat.id().clone();
    drop(cy_chat);
    let cy = cy.restarted();
    let mut cy_chat = cy.home.load(&id).unwrap();
    assert_eq!(cy_chat.receive(&after.ciphertext), Err(Error::Refused(Refusal::Unreadable)));
    assert_eq!(room.ana_chat.devices().unwrap(), [*room.ana.home.device(), *ben.home.device()]);
}

#[test]
fn a_chat_key_its_device_did_not_sign_is_refused_on_add() {
    let mut room = Room::new();
    let victim = Person::new();
    let forged = Rogue::key_package_naming(&victim.key());
    let refused = room.ana_chat.add(&forged, &victim.key());
    assert_eq!(refused, Err(Error::Refused(Refusal::UnboundKey(BindingError::NotSigned))));
    // Nothing is left waiting: the next change builds.
    assert_eq!(room.ana_chat.devices().unwrap().len(), 1);
    room.let_in(&victim, &mut []);
}

#[test]
fn only_the_device_that_was_let_in_is_added() {
    let mut room = Room::new();
    let (let_in, another) = (Person::new(), Person::new());
    let package = another.home.key_package().unwrap();
    assert_eq!(room.ana_chat.add(&package, &let_in.key()), Err(Error::Refused(Refusal::NotTheDeviceLetIn)));
    assert_eq!(room.ana_chat.add(b"no key package", &let_in.key()), Err(Error::Refused(Refusal::Malformed)));
}

#[test]
fn a_commit_adding_an_unbound_chat_key_is_refused_by_devices_and_relay() {
    let mut room = Room::new();
    let (ben, victim) = (Person::new(), Person::new());
    let ben_chat = room.let_in(&ben, &mut []);
    // Ben's client, changed to check nothing, adds a key that claims to
    // be the victim's.
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let rogue = Rogue::with_keys_of(&ben);
    let mut rogue_ben = rogue.load(&id);
    let forged = MlsMessage::from_bytes(&Rogue::key_package_naming(&victim.key())).unwrap();
    let commit = rogue_ben.commit_builder().add_member(forged).unwrap().build().unwrap();
    let commit = commit.commit_message.to_bytes().unwrap();

    let unbound = Some(Error::Refused(Refusal::UnboundKey(BindingError::NotSigned)));
    let epoch = room.ana_chat.epoch();
    assert_eq!(room.relay.take(&commit).err(), unbound);
    assert_eq!(room.ana_chat.receive(&commit).err(), unbound);
    assert_eq!((room.ana_chat.epoch(), room.relay.epoch()), (epoch, epoch));
    assert_eq!(room.ana_chat.devices().unwrap().len(), 2);
}

#[test]
fn the_relay_asks_for_a_removal_and_a_device_commits_it() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);

    let ask = room.relay.ask_removal(&cy.key()).unwrap().request;
    let asked = Proposal { by: Proposer::Relay, change: ProposedChange::Remove(*cy.home.device()) };
    for chat in [&mut room.ana_chat, &mut ben_chat, &mut cy_chat] {
        assert_eq!(chat.receive(&ask), Ok(Received::Proposal(asked.clone())));
    }
    // A waiting proposal stops everyone sending until it is committed.
    assert_eq!(room.ana_chat.send(text("too early")), Err(Error::CommitRequired));

    let change = ben_chat.commit().unwrap();
    assert_eq!(change.left_out, []);
    let Ok(Taken::Commit { commit, .. }) = room.relay.take(&change.commit) else { panic!("the relay orders it") };
    assert_eq!(commit.by, *ben.home.device());
    assert_eq!(commit.removed, [Removal { device: *cy.home.device(), asked_by: Proposer::Relay }]);
    room.ana_chat.receive(&change.commit).unwrap();
    ben_chat.receive(&change.commit).unwrap();
    assert!(matches!(cy_chat.receive(&change.commit), Ok(Received::Removed(_))));
    assert_eq!(room.relay.devices().unwrap(), [*room.ana.home.device(), *ben.home.device()]);
    let after = say(&mut room.ana_chat, &mut room.relay, "without cy", &mut [&mut ben_chat]);
    assert_eq!(after.text().as_str(), "without cy");
    assert_eq!(room.relay.ask_removal(&cy.key()).err(), Some(Error::NotInChat));
}

#[test]
fn an_add_the_relay_asks_for_is_left_out_of_a_commit() {
    let mut room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut bad_relay = rogue_relay(&room.relay_side, &room.ana_chat.public_state().unwrap());
    let package = MlsMessage::from_bytes(&mallory.home.key_package().unwrap()).unwrap();
    let ask = bad_relay.propose_add(package, Vec::new()).unwrap().to_bytes().unwrap();

    let asked = Proposal { by: Proposer::Relay, change: ProposedChange::Add(*mallory.home.device()) };
    let Ok(Taken::Proposal { proposal, .. }) = room.relay.take(&ask) else { panic!("the relay passes it on") };
    assert_eq!(proposal, asked);
    assert_eq!(room.ana_chat.receive(&ask), Ok(Received::Proposal(asked.clone())));
    assert_eq!(ben_chat.receive(&ask), Ok(Received::Proposal(asked.clone())));

    let change = ben_chat.commit().unwrap();
    assert_eq!(change.left_out, [asked]);
    assert_eq!(change.welcome, None, "nobody is welcomed");
    let Ok(Taken::Commit { commit, .. }) = room.relay.take(&change.commit) else { panic!("the relay orders it") };
    assert_eq!(commit.added, []);
    room.ana_chat.receive(&change.commit).unwrap();
    ben_chat.receive(&change.commit).unwrap();
    assert_eq!(room.ana_chat.devices().unwrap(), [*room.ana.home.device(), *ben.home.device()]);
    say(&mut room.ana_chat, &mut room.relay, "still two", &mut [&mut ben_chat]);
}

#[test]
fn a_commit_carrying_the_relays_add_is_refused_by_devices_and_relay() {
    let mut room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let ben_chat = room.let_in(&ben, &mut []);
    let mut bad_relay = rogue_relay(&room.relay_side, &room.ana_chat.public_state().unwrap());
    let package = MlsMessage::from_bytes(&mallory.home.key_package().unwrap()).unwrap();
    let ask = bad_relay.propose_add(package, Vec::new()).unwrap();
    room.relay.take(&ask.to_bytes().unwrap()).unwrap();
    room.ana_chat.receive(&ask.to_bytes().unwrap()).unwrap();

    // Ben's client, changed to the library's default rules, commits it.
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let mut rogue_ben = Rogue::with_keys_of(&ben).load(&id);
    rogue_ben.process_incoming_message(ask).unwrap();
    let commit = rogue_ben.commit(Vec::new()).unwrap();
    assert_eq!(commit.welcome_messages.len(), 1, "the default rules welcome the relay's device");
    let commit = commit.commit_message.to_bytes().unwrap();

    let broken = Some(Error::Refused(Refusal::RuleBroken(RuleBreak::AddNotByMember)));
    assert_eq!(room.relay.take(&commit).err(), broken);
    assert_eq!(room.ana_chat.receive(&commit).err(), broken);
    assert_eq!(room.ana_chat.devices().unwrap().len(), 2);
}

#[test]
fn a_device_is_in_a_chat_once() {
    let mut room = Room::new();
    let ben = Person::new();
    let _ben_chat = room.let_in(&ben, &mut []);
    let again = room.ana_chat.add(&ben.home.key_package().unwrap(), &ben.key());
    assert!(matches!(again, Err(Error::Refused(Refusal::Invalid(_)))), "{again:?}");
}

#[test]
fn a_message_that_arrives_after_its_sender_was_removed_is_refused() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    let late = ben_chat.send(text("on my way out")).unwrap();
    let removal = room.ana_chat.remove(&ben.key()).unwrap();
    room.relay.take(&removal.commit).unwrap();
    cy_chat.receive(&removal.commit).unwrap();
    // Sealed in the epoch before: the relay orders it no more, and no
    // device keeps that epoch's keys to open it.
    assert_eq!(room.relay.take(&late.ciphertext), Err(Error::Refused(Refusal::StaleEpoch)));
    assert_eq!(cy_chat.receive(&late.ciphertext), Err(Error::Refused(Refusal::Unreadable)));
    say(&mut cy_chat, &mut room.relay, "still fine", &mut []);
}
