//! The chat's rules against changes from outside it: no
//! commit by a device that isn't in the chat, no add a newcomer asks
//! for itself, and no change to the chat but adds, removals and renewed
//! keys.

use crate::support::rogue::Rogue;
use crate::support::{Person, RelaySide, Room, say};
use mls_rs::ExtensionList;
use mls_rs::extension::built_in::ExternalSendersExt;
use yori_chat::{Error, Proposal, ProposedChange, Proposer, Received, Refusal, RuleBreak, Taken};

fn broken(rule: RuleBreak) -> Option<Error> {
    Some(Error::Refused(Refusal::RuleBroken(rule)))
}

#[test]
fn a_commit_from_outside_the_chat_is_refused_by_devices_and_relay() {
    let mut room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let ben_chat = room.let_in(&ben, &mut []);
    // Ben's client, changed, hands out what a commit from outside needs;
    // Mallory, whose chat key is properly bound, commits herself in.
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let rogue_ben = Rogue::with_keys_of(&ben).load(&id);
    let door = rogue_ben.group_info_message_allowing_ext_commit(true).unwrap().to_bytes().unwrap();
    let commit = Rogue::with_keys_of(&mallory).commit_from_outside(&door);

    assert_eq!(room.relay.take(&commit).err(), broken(RuleBreak::CommitFromOutside));
    assert_eq!(room.ana_chat.receive(&commit).err(), broken(RuleBreak::CommitFromOutside));
    assert_eq!(room.ana_chat.devices().unwrap().len(), 2);
    assert_eq!(room.relay.epoch(), room.ana_chat.epoch());
}

#[test]
fn an_add_a_newcomer_asks_for_itself_is_left_out_and_a_commit_carrying_it_refused() {
    let mut room = Room::new();
    let (ben, mallory) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let outsider = Rogue::with_keys_of(&mallory);
    let asked = Proposal { by: Proposer::Newcomer, change: ProposedChange::Add(*mallory.home.device()) };

    let ask = outsider.ask_to_be_added(&room.ana_chat.public_state().unwrap());
    assert!(matches!(room.relay.take(&ask), Ok(Taken::Proposal { proposal, .. }) if proposal == asked));
    assert_eq!(room.ana_chat.receive(&ask), Ok(Received::Proposal(asked.clone())));
    assert_eq!(ben_chat.receive(&ask), Ok(Received::Proposal(asked.clone())));
    let change = room.ana_chat.commit().unwrap();
    assert_eq!((change.left_out, change.welcome), (vec![asked], None));
    room.relay.take(&change.commit).unwrap();
    room.ana_chat.receive(&change.commit).unwrap();
    ben_chat.receive(&change.commit).unwrap();
    assert_eq!(room.ana_chat.devices().unwrap().len(), 2);

    // She asks again, and Ben's client, changed to the library's default
    // rules, commits it.
    let ask = outsider.ask_to_be_added(&room.ana_chat.public_state().unwrap());
    room.relay.take(&ask).unwrap();
    room.ana_chat.receive(&ask).unwrap();
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let mut rogue_ben = Rogue::with_keys_of(&ben).load(&id);
    rogue_ben.process_incoming_message(mls_rs::MlsMessage::from_bytes(&ask).unwrap()).unwrap();
    let commit = rogue_ben.commit(Vec::new()).unwrap();
    assert_eq!(commit.welcome_messages.len(), 1, "the default rules welcome her");
    let commit = commit.commit_message.to_bytes().unwrap();
    assert_eq!(room.relay.take(&commit).err(), broken(RuleBreak::AddNotByMember));
    assert_eq!(room.ana_chat.receive(&commit).err(), broken(RuleBreak::AddNotByMember));
}

#[test]
fn a_commit_that_changes_the_chats_relay_is_refused_by_devices_and_relay() {
    let mut room = Room::new();
    let ben = Person::new();
    let ben_chat = room.let_in(&ben, &mut []);
    let id = ben_chat.id().clone();
    drop(ben_chat);
    // Ben's client, changed, names a relay of its own choosing.
    let mut rogue_ben = Rogue::with_keys_of(&ben).load(&id);
    let other = RelaySide::new();
    let mut context = ExtensionList::new();
    context.set_from(ExternalSendersExt::new(vec![crate::support::rogue::relay_identity(&other)])).unwrap();
    let commit = rogue_ben.commit_builder().set_group_context_ext(context).unwrap().build().unwrap();
    let commit = commit.commit_message.to_bytes().unwrap();

    assert_eq!(room.relay.take(&commit).err(), broken(RuleBreak::NotAChatChange));
    assert_eq!(room.ana_chat.receive(&commit).err(), broken(RuleBreak::NotAChatChange));
    let mut ana_only: [&mut crate::support::TestChat; 0] = [];
    say(&mut room.ana_chat, &mut room.relay, "same relay", &mut ana_only);
}
