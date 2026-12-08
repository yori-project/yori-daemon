//! A session's chat this home made and the machine never opened (the stillborn
//! rule), and the session's own record of its chats: a chat never opened goes
//! without a trace under its id, what it set aside shown as not sent at the
//! place of the session's next chat; one opened is recorded with its epoch,
//! which outlives its state.

use super::unsent::{ben_entries, maybe_not_sent, not_sent, seal};
use super::{Machine, TestHome, next};
use crate::chat::{Info, Now, Standing as ToldStanding};
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::sessions::chats_record::ChatsRecord;
use crate::session_chat::work::look::{Look, Told};
use yori_chat::RelayKey;

/// A home of a session with no chat yet, the machine's relay identity.
fn home() -> (TestHome, Vec<u8>) {
    let mut home = TestHome::new([0; 32]);
    let device_key = yori_net::key::load(&home.scratch.0).unwrap();
    home.place.machine = *device_key.public().as_bytes();
    let relay = RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec();
    (home, relay)
}

/// What `home` does about a status saying the session has no chat, its
/// `next` `of`.
fn told_none(home: &TestHome, relay: &[u8], of: u8) -> Look {
    let none = Now::None { relay: relay.to_vec(), next: next(of) };
    home.step(|step| step.look(&Told { chat: &none, dialed: None })).unwrap()
}

fn held(home: &TestHome) -> Option<Vec<u8>> {
    home.step(|step| step.held().unwrap().map(|held| held.id))
}

fn record(home: &TestHome) -> ChatsRecord {
    home.step(|step| ChatsRecord::read(&step.locked, &step.files).unwrap())
}

#[test]
fn a_chat_the_machine_says_has_ended_is_given_up_and_the_next_made_beginning_with_its_next() {
    let machine = Machine::new();
    let first = machine.chat.clone();
    assert!(first.starts_with(&next(1)) && first.len() == 32, "the machine's next, and the home's own half");
    seal(&machine.home, machine.home.place.client, "set aside as it ended");
    // Told it has none, its next the same: asked again to open it.
    let look = told_none(&machine.home, &machine.relay, 1);
    assert!(matches!(&look, Look::Open { chat, .. } if *chat == first), "{look:?}");
    // Another next: the one opened is given up, maybe sent, and a new one made.
    let look = told_none(&machine.home, &machine.relay, 3);
    let Look::Open { chat: made, .. } = look else { panic!("none made: {look:?}") };
    assert!(made.starts_with(&next(3)) && made != first);
    assert_eq!(held(&machine.home), Some(made));
    let entries = ben_entries(&machine.home);
    assert_eq!(maybe_not_sent(&entries).iter().map(|(_, text)| *text).collect::<Vec<_>>(), ["set aside as it ended"]);
}

#[test]
fn a_chat_never_opened_goes_without_a_trace_its_messages_shown_not_sent_at_the_next_chat_in_order() {
    let (home, relay) = home();
    told_none(&home, &relay, 1);
    let first = held(&home).unwrap();
    for text in ["one", "two"] {
        seal(&home, home.place.client, text);
    }
    told_none(&home, &relay, 2);
    let second = held(&home).unwrap();
    seal(&home, home.place.client, "three");
    told_none(&home, &relay, 3);
    for gone in [&first, &second] {
        assert!(!home.file(&format!("chats/{}", hex(gone))).exists(), "its own files are left");
        assert!(!home.session_folder().join("kept").join(hex(gone)).exists(), "something is kept under its id");
        assert!(record(&home).entry(gone).is_none(), "recorded");
    }
    // Shown as not sent, both chats' in the order they went, each's in the
    // order of its messages' numbers.
    let entries = ben_entries(&home);
    assert_eq!(not_sent(&entries).iter().map(|(_, text)| *text).collect::<Vec<_>>(), ["one", "two", "three"]);
}

#[test]
fn an_open_answered_done_is_recorded_at_epoch_zero_and_one_shown_by_a_status_too() {
    let (home, relay) = home();
    told_none(&home, &relay, 1);
    let chat = held(&home).unwrap();
    assert!(record(&home).entry(&chat).is_none(), "recorded before it was opened");
    home.step(|step| step.opened(&chat)).unwrap();
    assert_eq!(record(&home).entry(&chat).map(|entry| (entry.sequence(), entry.epoch)), Some((1, 0)));

    // Another home, whose `Done` was lost: the status shows its chat.
    let (other, relay) = home_of(&home);
    told_none(&other, &relay, 1);
    let mine = held(&other).unwrap();
    let info = Info {
        id: mine.clone(),
        epoch: 0,
        devices: vec![other.device()],
        waiting: vec![],
        held_back: vec![],
        you: ToldStanding::Inside,
        roles: vec![],
        unread: 0,
    };
    let shown = Now::Open { relay: relay.clone(), info };
    assert!(matches!(other.step(|step| step.look(&Told { chat: &shown, dialed: None })).unwrap(), Look::Inside));
    assert_eq!(record(&other).entry(&mine).map(|entry| entry.epoch), Some(0), "not recorded as opened");
    assert!(other.step(|step| step.states.read(&mine, |state| state.opened).unwrap()) == Some(true));
}

/// A home of the session `like` is of, on the same machine.
fn home_of(like: &TestHome) -> (TestHome, Vec<u8>) {
    let home = TestHome::new(like.place.machine);
    let device_key = yori_net::key::load(&like.scratch.0).unwrap();
    (home, RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec())
}

#[test]
fn a_chat_shown_as_another_while_this_homes_was_never_opened_is_stillborn() {
    let (home, relay) = home();
    told_none(&home, &relay, 1);
    let mine = held(&home).unwrap();
    seal(&home, home.place.client, "before another was opened");
    let info = Info {
        id: vec![7; 32],
        epoch: 1,
        devices: vec![[5; 32]],
        waiting: vec![],
        held_back: vec![],
        you: ToldStanding::Outside { key_packages: 0 },
        roles: vec![],
        unread: 0,
    };
    let other = Now::Open { relay, info };
    let look = home.step(|step| step.look(&Told { chat: &other, dialed: None })).unwrap();
    assert!(matches!(look, Look::Give(_)), "{look:?}");
    assert!(!home.file(&format!("chats/{}", hex(&mine))).exists() && record(&home).entry(&mine).is_none());
    let entries = ben_entries(&home);
    assert_eq!(not_sent(&entries).iter().map(|(_, text)| *text).collect::<Vec<_>>(), ["before another was opened"]);
}

#[test]
fn a_home_whose_state_is_moved_aside_keeps_its_chats_epoch() {
    let mut machine = Machine::new();
    let _ben = machine.let_in();
    let chat = machine.chat.clone();
    let epoch = record(&machine.home).entry(&chat).map(|entry| entry.epoch);
    assert_eq!(epoch, Some(1), "the commit that let ben in, recorded");
    // Its state reads back damaged: moved aside, and the epoch stays.
    std::fs::write(machine.home.file(&format!("chats/{}/state", hex(&chat))), b"not a state at all").unwrap();
    assert_eq!(held(&machine.home), None, "its state was had back");
    assert_eq!(record(&machine.home).entry(&chat).map(|entry| entry.epoch), Some(1));
}
