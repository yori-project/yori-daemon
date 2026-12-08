//! A message set aside when its chat's state goes: kept
//! as one entry under its message id, which says what became of it once
//! that is known, whichever client learns it and whichever dies when.
//! None is lost, none is kept twice, and none is said not sent unless it
//! surely wasn't.

use super::unsent::{ben_entries, maybe_not_sent, not_sent, seal, told_of, told_out};
use super::{Machine, TestHome};
use crate::chat::{Passed, Posted};
use crate::session_chat::events::{Entry, Happened, Placed};
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::clients::{ClientId, ClientMark};
use crate::session_chat::folder::kept_chat::given_up::{self, GivenUpKept};
use crate::session_chat::folder::kept_chat::kept::{self, Kept, KeptAt, KeptMessage, KeptNumbers};
use crate::session_chat::folder::kept_chat::kept_reader::{KeptReader, kept_messages};
use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
use yori_chat::{ChatId, ChatMessage, MessageId};

/// Each message kept at its place: its order, the machine's time, and
/// what it said.
fn ordered(entries: &[Entry]) -> Vec<(u64, u64, &str)> {
    entries.iter().filter_map(at_place).collect()
}

fn at_place(entry: &Entry) -> Option<(u64, u64, &str)> {
    match (&entry.placed, &entry.what) {
        (Placed::Ordered { order, at }, Happened::Message { text, .. }) => Some((*order, *at, text.as_str())),
        _ => None,
    }
}

/// The last item ben's home took of the chat.
fn taken(machine: &Machine, ben: &TestHome) -> u64 {
    ben.step(|step| step.states.read(&machine.chat, |state| state.taken).unwrap().unwrap())
}

/// A client of ben's home keeps what is set aside as its chat is given
/// up `how`, and dies before the chat's state goes.
fn gave_up_and_died(machine: &Machine, ben: &TestHome, how: GivenUp) {
    let chat = machine.chat.clone();
    ben.step(|step| unsent::keep_given_up(&step.locked, &step.states, step.in_chat(&chat), how)).unwrap();
    assert!(ben.holds_state(&machine.chat), "the state is still there");
}

#[test]
fn a_running_client_that_hears_its_message_was_posted_after_its_session_went_keeps_it_at_its_place() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "posted as the role went");
    // Another client of the home hears the role is gone before the
    // running one hears back: the machine may have taken the message.
    ben.step(|step| step.session_gone()).unwrap();
    assert_eq!(not_sent(&ben_entries(&ben)), [], "not said not sent: it may have been");
    let posted = Posted { order: 40, at: 41 };
    ben.step_as(running.id(), |step| step.ordered(&sent, posted)).unwrap();
    assert_eq!(ordered(&ben_entries(&ben)), [(40, 41, "posted as the role went")]);
    assert_eq!(told_of(&ben, "posted as the role went"), 1);
}

#[test]
fn a_message_whose_echo_was_kept_before_its_chat_was_given_up_is_kept_once_whatever_its_client_hears() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let answered = seal(&ben, running.id(), "echoed, then answered");
    let refused = seal(&ben, running.id(), "echoed, then refused");
    let mut echoes = Vec::new();
    for sent in [&answered, &refused] {
        let order = machine.order();
        assert_eq!(ben.take(order, Passed::ToChat(sent.ciphertext().to_vec()), &machine.chat), None);
        echoes.push((order, order, sent));
    }
    told_out(&machine, &ben);
    let (order, at, _) = echoes[0];
    ben.step_as(running.id(), |step| step.ordered(&answered, Posted { order, at })).unwrap();
    assert!(
        !ben.step_as(running.id(), |step| step.refused_as_stale(&refused, machine.epoch())).unwrap(),
        "not sealed again"
    );
    let entries = ben_entries(&ben);
    let echoed: Vec<_> = echoes.iter().map(|(order, at, _)| (*order, *at)).collect();
    let kept: Vec<_> = ordered(&entries).iter().map(|(order, at, _)| (*order, *at)).collect();
    assert_eq!(kept, echoed, "{entries:?}");
    assert_eq!((not_sent(&entries), maybe_not_sent(&entries)), (vec![], vec![]));
}

#[test]
fn a_message_given_up_by_a_client_that_died_before_the_state_went_is_kept_once_however_it_leaves() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let answered = seal(&ben, running.id(), "answered");
    let echoed = seal(&ben, running.id(), "echoed");
    let refused = seal(&ben, running.id(), "refused when first posted");
    let refused_for_good = seal(&ben, running.id(), "refused for good");
    seal(&ben, ben.place.client, "put out of reach");
    let ending = ClientMark::take(&ben.place.home).unwrap();
    seal(&ben, ending.id(), "out of reach once its client ended");
    let taken = taken(&machine, &ben);
    gave_up_and_died(&machine, &ben, GivenUp::MaybeSent);

    // The chat goes on: each leaves what was set aside its own way.
    let posted = Posted { order: machine.order(), at: 77 };
    ben.step_as(running.id(), |step| step.ordered(&answered, posted)).unwrap();
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(echoed.ciphertext().to_vec()), &machine.chat), None);
    assert!(
        !ben.step_as(running.id(), |step| step.refused_as_stale(&refused, machine.epoch())).unwrap(),
        "kept already: not sealed again"
    );
    ben.step_as(running.id(), |step| step.refused(&refused_for_good)).unwrap();
    let renewal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&renewal);
    let commit = machine.order();
    assert_eq!(ben.take(commit, Passed::ToChat(renewal), &machine.chat), None);
    // A running client's is its own to settle until it ends: then the next
    // client up to date does.
    drop(ending);
    assert!(ben.step(|step| step.settle_unordered()).unwrap().is_empty());

    // Each entry says what became of it, in place, where it was given up.
    let entries = ben_entries(&ben);
    let mut at_place = ordered(&entries);
    at_place.sort();
    assert_eq!(at_place, [(posted.order, 77, "answered"), (order, order, "echoed")]);
    let mut never = not_sent(&entries);
    never.sort();
    let expected = [
        (taken, "out of reach once its client ended"),
        (taken, "put out of reach"),
        (taken, "refused for good"),
        (taken, "refused when first posted"),
    ];
    assert_eq!(never, expected);
    assert_eq!(maybe_not_sent(&entries), []);
    for (_, text) in expected {
        assert_eq!(told_of(&ben, text), 1, "{text} kept once");
    }
    for text in ["answered", "echoed"] {
        assert_eq!(told_of(&ben, text), 1, "{text} kept once");
    }
}

#[test]
fn a_message_given_up_again_after_a_client_died_giving_it_up_is_kept_once_and_as_sure_as_this_home_is_now() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    seal(&ben, ClientId::for_tests(9), "given up twice");
    let first = taken(&machine, &ben);
    gave_up_and_died(&machine, &ben, GivenUp::MaybeSent);
    seal(&ben, ClientId::for_tests(9), "never sent, for sure");
    // The chat goes on, and ben takes a message of the machine's home.
    let said = seal(&machine.home, machine.home.place.client, "later");
    machine.pass_back(said.ciphertext());
    let order = machine.next - 1;
    assert_eq!(ben.take(order, Passed::ToChat(said.ciphertext().to_vec()), &machine.chat), None);
    // Given up again for sure (it took the commit that removed it, and
    // every item before): what was maybe not sent wasn't.
    gave_up_and_died(&machine, &ben, GivenUp::NeverSent);
    // Then it is told it is out: given up again, as maybe sent, after a
    // later item: what is sure stays sure.
    told_out(&machine, &ben);
    let entries = ben_entries(&ben);
    let mut never = not_sent(&entries);
    never.sort();
    assert_eq!(never, [(first, "given up twice"), (order, "never sent, for sure")]);
    assert_eq!(maybe_not_sent(&entries), []);
    assert_eq!(told_of(&ben, "given up twice"), 1);
}

#[test]
fn a_client_that_fails_to_write_what_became_of_a_message_leaves_it_as_it_was_and_tells_no_reader_again() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "answered as the write failed");
    let taken = taken(&machine, &ben);
    told_out(&machine, &ben);
    let mut following = KeptReader::default();
    let mut follow = || ben.step(|step| step.kept_next(&mut following, usize::MAX)).unwrap().0;
    assert_eq!(maybe_not_sent(&follow()), [(taken, "answered as the write failed")]);

    // The answer's file can't be written: a folder stands where its write
    // would go.
    let id = hex(MessageId::of(sent.ciphertext()).as_bytes());
    let kept = ben.session_folder().join("kept").join(hex(&machine.chat));
    let blocked = kept.join(format!(".{:020}a{id}.{}.tmp", 50, std::process::id())).join("in the way");
    std::fs::create_dir_all(&blocked).unwrap();
    let posted = Posted { order: 50, at: 51 };
    assert!(ben.step_as(running.id(), |step| step.ordered(&sent, posted)).is_err());
    assert_eq!(follow(), [], "nothing new to tell");
    assert_eq!(maybe_not_sent(&ben_entries(&ben)), [(taken, "answered as the write failed")]);

    std::fs::remove_dir_all(blocked.parent().unwrap()).unwrap();
    ben.step_as(running.id(), |step| step.ordered(&sent, posted)).unwrap();
    assert_eq!(ordered(&follow()), [(50, 51, "answered as the write failed")]);
    assert_eq!(told_of(&ben, "answered as the write failed"), 1);
}

#[test]
fn a_reader_told_what_became_of_a_message_given_up_is_told_it_by_the_number_it_was_told_by() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let answered = seal(&ben, running.id(), "answered");
    seal(&ben, running.id(), "never answered");
    told_out(&machine, &ben);
    let mut following = KeptReader::default();
    let mut follow = || ben.step(|step| step.kept_next(&mut following, usize::MAX)).unwrap().0;
    let given_up = follow();
    let number_of = |text: &str| {
        let entry = given_up
            .iter()
            .find(|entry| matches!(&entry.what, Happened::MaybeNotSent { text: said, .. } if said == text));
        entry.and_then(Entry::number).cloned().unwrap()
    };
    let (first, other) = (number_of("answered"), number_of("never answered"));
    assert_ne!(first, other);
    assert_eq!((first.chat.as_slice(), first.sender), (machine.chat.as_slice(), ben.device()));

    let posted = Posted { order: 60, at: 61 };
    ben.step_as(running.id(), |step| step.ordered(&answered, posted)).unwrap();
    let became = follow();
    assert_eq!(ordered(&became), [(60, 61, "answered")]);
    assert_eq!(became[0].number(), Some(&first), "it takes the place of what was told");
}

#[test]
fn a_client_that_dies_after_saying_what_became_of_a_message_before_its_state_is_written_keeps_it_once() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sent = seal(&ben, ben.place.client, "echoed as a client died");
    gave_up_and_died(&machine, &ben, GivenUp::MaybeSent);
    let order = machine.order();
    let item = || crate::chat::Item { order, at: order, what: Passed::ToChat(sent.ciphertext().to_vec()) };
    // Its echo is taken: what was kept of it says so, and the client dies
    // before the chat's state is written, the message still set aside there.
    let chat = machine.chat.clone();
    ben.step(|step| {
        let left = step.take_set_aside(&chat, sent.ciphertext()).unwrap().unwrap();
        let posted = Posted { order, at: order };
        assert!(unsent::settle(&step.locked, step.in_chat(&chat), &left, unsent::Became::Ordered(posted)).unwrap());
    });
    assert_eq!(ordered(&ben_entries(&ben)), [(order, order, "echoed as a client died")]);
    // The next takes the echo again, and is told the chat is given up.
    assert_eq!(
        ben.step(|step| step.take(
            &item(),
            Some(&crate::session_chat::work::take::ItemTold {
                chat: &chat,
                epoch: 0,
                you: crate::chat::Standing::Inside,
                admits: crate::session_chat::work::take::Admits::default(),
            })
        ))
        .unwrap(),
        crate::session_chat::work::take::Took::Taken
    );
    told_out(&machine, &ben);
    assert_eq!(told_of(&ben, "echoed as a client died"), 1);
}

#[test]
fn what_became_of_a_message_written_by_a_client_that_died_before_its_first_entry_went_is_all_a_reader_is_told() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sent = seal(&ben, ben.place.client, "answered as a client died");
    told_out(&machine, &ben);
    let kept = ben.session_folder().join("kept").join(hex(&machine.chat));
    let first = kept.join(format!("g{}", hex(MessageId::of(sent.ciphertext()).as_bytes())));
    let given_up = std::fs::read(&first).unwrap();
    ben.step(|step| step.ordered(&sent, Posted { order: 30, at: 31 })).unwrap();
    // As a client that died between the two writes would leave it.
    std::fs::write(&first, given_up).unwrap();
    let entries = ben_entries(&ben);
    assert_eq!(ordered(&entries), [(30, 31, "answered as a client died")]);
    assert_eq!(entries.len(), 2, "its join, and the message: {entries:?}");
    ben.step(|step| step.ordered(&sent, Posted { order: 30, at: 31 })).unwrap();
    assert_eq!(told_of(&ben, "answered as a client died"), 1);
}

#[test]
fn a_message_kept_at_its_place_by_a_client_that_died_before_writing_the_state_is_kept_once_as_the_chat_is_given_up() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sent = seal(&ben, ben.place.client, "kept, then its client died");
    // Ordered at 40: kept there, and the client dies before the chat's
    // state is written, so it is still set aside there.
    let chat = machine.chat.clone();
    ben.step(|step| {
        let message = ChatMessage::from_bytes(&ChatId::from_bytes(chat.clone()), &sent.sent.message).unwrap();
        let kept = Kept::Message { order: 40, at: 41, message: KeptMessage::of(&message) };
        kept::keep(&step.locked, &step.files, &chat, KeptAt::Item(40), &[kept]).unwrap();
    });
    told_out(&machine, &ben);
    let entries = ben_entries(&ben);
    assert_eq!(ordered(&entries), [(40, 41, "kept, then its client died")]);
    assert_eq!(told_of(&ben, "kept, then its client died"), 1, "{entries:?}");
}

#[test]
fn a_machine_reached_no_more_gives_up_its_chats_keeping_what_was_set_aside_and_one_forgotten_deletes_them() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    seal(&ben, ben.place.client, "set aside as the machine got a new key");
    let ben_taken = taken(&machine, &ben);
    ben.step(|step| step.machine_gone()).unwrap();
    assert!(!ben.holds_state(&machine.chat), "its state goes");
    assert_eq!(maybe_not_sent(&ben_entries(&ben)), [(ben_taken, "set aside as the machine got a new key")]);

    // Forgotten (`yori machines rm`): deleted at once, what was set
    // aside among it.
    let cy = machine.let_in();
    seal(&cy, cy.place.client, "set aside as the machine was forgotten");
    crate::session_chat::forget_machine_chats(&cy.scratch.0, &cy.place.machine).unwrap();
    assert!(!cy.holds_state(&machine.chat));
    assert!(!cy.session_folder().exists(), "the session's chat is kept after the machine was forgotten");
}

#[test]
fn a_message_given_up_and_then_ordered_is_passed_on_in_its_place_among_the_rest() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "ordered at 50");
    told_out(&machine, &ben);
    ben.step_as(running.id(), |step| step.ordered(&sent, Posted { order: 50, at: 51 })).unwrap();
    let chat = machine.chat.clone();
    let other = |order: u64| {
        let message = KeptMessage {
            sender: [3; 32],
            sent_at: order,
            counter: order,
            text: format!("{order}"),
            terminal: None,
            signed: vec![],
        };
        Kept::Message { order, at: order, message }
    };
    ben.step(|step| {
        for order in [40, 60] {
            kept::keep(&step.locked, &step.files, &chat, KeptAt::Item(order), &[other(order)]).unwrap();
        }
    });
    let texts: Vec<String> = ben
        .step(|step| kept_messages(&step.locked, &step.files, &chat, u64::MAX).unwrap())
        .into_iter()
        .map(|message| message.text)
        .collect();
    assert_eq!(texts, ["40", "ordered at 50", "60"], "in the order the machine gave them");
}

#[test]
fn a_message_kept_in_a_history_by_a_client_that_died_before_settling_its_entry_is_kept_once_whatever_comes_after() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "passed on, then its client died");
    told_out(&machine, &ben);
    // Let in again, its history holds the message, and the client keeping
    // it dies before it settles the entry given up.
    let chat = machine.chat.clone();
    ben.step(|step| {
        let message = ChatMessage::from_bytes(&ChatId::from_bytes(chat.clone()), &sent.sent.message).unwrap();
        let history =
            Kept::History { added_by: machine.home.device(), messages: vec![KeptMessage::of(&message)], holes: vec![] };
        kept::keep(&step.locked, &step.files, &chat, KeptAt::History(90), &[history]).unwrap();
    });
    // Its client, still running, hears back after all.
    ben.step_as(running.id(), |step| step.ordered(&sent, Posted { order: 30, at: 31 })).unwrap();
    assert_eq!(told_of(&ben, "passed on, then its client died"), 1, "{:?}", ben_entries(&ben));
    // Settled so, its entry is emptied: no longer found kept elsewhere.
    let id = MessageId::of(sent.ciphertext());
    let found = ben.step(|step| {
        let mut kept = KeptNumbers::of(&step.files, &chat);
        given_up::given_up(&step.locked, step.in_chat(&chat), &id, &mut kept).unwrap()
    });
    assert_eq!(found, Some(GivenUpKept::Settled), "its entry still says maybe");
}

#[test]
fn a_message_kept_in_a_history_by_a_client_that_died_before_settling_its_entry_is_told_once_as_passed_on() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sent = seal(&ben, ben.place.client, "passed on, and nothing after");
    told_out(&machine, &ben);
    let mut following = KeptReader::default();
    let mut follow = || ben.step(|step| step.kept_next(&mut following, usize::MAX)).unwrap().0;
    assert_eq!(maybe_not_sent(&follow()).len(), 1, "told as maybe not sent first");
    // Let in again, its history holds the message, and the client keeping
    // it dies before it settles the entry given up. Nothing comes after.
    let chat = machine.chat.clone();
    ben.step(|step| {
        let message = ChatMessage::from_bytes(&ChatId::from_bytes(chat.clone()), &sent.sent.message).unwrap();
        let history =
            Kept::History { added_by: machine.home.device(), messages: vec![KeptMessage::of(&message)], holes: vec![] };
        kept::keep(&step.locked, &step.files, &chat, KeptAt::History(90), &[history]).unwrap();
    });
    // A reader that follows is told it as passed on, by the same number.
    let told = follow();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(matches!(told[0].placed, Placed::PassedOn { .. }));
    // A fresh reader is told it once, as passed on.
    let entries = ben_entries(&ben);
    let said: Vec<_> = entries
        .iter()
        .filter(|entry| entry.number() == told[0].number())
        .map(|entry| matches!(entry.placed, Placed::PassedOn { .. }))
        .collect();
    assert_eq!(said, [true], "{entries:?}");
}
