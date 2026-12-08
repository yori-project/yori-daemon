//! No message is kept twice, so a reader of the kept chat
//! tells each as it reads it and remembers no message: a newcomer is
//! passed what was ordered before the commit that let it in (what came
//! after reaches it as items), and a home let in again keeps of the
//! history only what it didn't keep already.

use super::unsent::{seal, told_out};
use super::{Machine, TestHome};
use crate::chat::{Info, Passed, Standing as ToldStanding};
use crate::session_chat::events::{Entry, Happened, Placed};
use crate::session_chat::folder::kept_chat::kept_reader::KeptReader;
use crate::session_chat::work::change::Due;
use crate::session_chat::work::look::{Look, Told};
use crate::session_chat::work::say::Sealed;
use yori_chat::Text;

/// `from` seals `text`; the machine's home takes it back, and so does
/// each of `also`.
fn said(machine: &mut Machine, from: &TestHome, text: &str, also: &[&TestHome]) {
    let sealed = from.step(|step| step.seal(Text::new(text).unwrap(), None)).unwrap();
    let Sealed::Ciphertext(sealed) = sealed else { panic!("not sealed") };
    let ciphertext = sealed.ciphertext().to_vec();
    machine.pass_back(&ciphertext);
    for home in also {
        let order = machine.order();
        assert_eq!(home.take(order, Passed::ToChat(ciphertext.clone()), &machine.chat), None);
    }
}

/// The texts `home` keeps, in the order told.
fn texts(home: &TestHome) -> Vec<String> {
    let (entries, _) = home.step(|step| step.kept_next(&mut KeptReader::default(), usize::MAX)).unwrap();
    let text = |entry: &crate::session_chat::events::Entry| match &entry.what {
        Happened::Message { text, .. } => Some(text.clone()),
        _ => None,
    };
    entries.iter().filter_map(text).collect()
}

/// The machine's home passes the history to `newcomer`, which it added,
/// and the newcomer takes it.
fn pass(machine: &mut Machine, newcomer: &TestHome, info: &Info) {
    let due = machine.home.step(|step| step.due(info, &[])).unwrap();
    let Due::Pass { pieces, .. } = due else { panic!("no pass: {due:?}") };
    for piece in pieces {
        let order = machine.order();
        assert_eq!(newcomer.take(order, Passed::History(piece), &machine.chat), None);
    }
}

#[test]
fn a_newcomer_is_passed_what_was_ordered_before_the_commit_that_let_it_in() {
    let mut machine = Machine::new();
    let cy = machine.let_in();
    said(&mut machine, &cy, "before ben", &[]);
    let (ben, packages) = machine.newcomer();
    let (commit, welcome) = machine.add(ben.device(), packages[0].clone());
    let order = machine.next - 1;
    assert_eq!(cy.take(order, commit, &machine.chat), None);
    let order = machine.order();
    assert_eq!(ben.join(order, welcome, &machine.chat, machine.epoch()), None);
    // Ordered after the commit, and kept by the machine's home before it
    // passes the history: ben is owed it as an item, not in the history.
    said(&mut machine, &cy, "after ben", &[&ben]);
    let info = machine.info(vec![machine.home.device(), cy.device(), ben.device()], vec![], ToldStanding::Inside);
    pass(&mut machine, &ben, &info);
    assert_eq!(texts(&ben), ["before ben", "after ben"]);
}

#[test]
fn a_home_let_in_again_keeps_of_the_history_only_what_it_didnt_keep_already() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sealed = machine.home.step(|step| step.seal(Text::new("kept by both").unwrap(), None)).unwrap();
    let Sealed::Ciphertext(sealed) = sealed else { panic!("not sealed") };
    let ciphertext = sealed.ciphertext().to_vec();
    machine.pass_back(&ciphertext);
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(ciphertext), &machine.chat), None);
    // Ben is taken out, and waits again.
    let removal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.remove(&yori_net::PublicKey::from_bytes(ben.device()).unwrap()).unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&removal);
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(removal), &machine.chat), None);
    let outside = machine.info(vec![machine.home.device()], vec![], ToldStanding::Outside { key_packages: 0 });
    let look = ben
        .step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: outside.clone() },
                dialed: None,
            })
        })
        .unwrap();
    let Look::Give(packages) = look else { panic!("no key packages: {look:?}") };

    // Let in again, it is passed the chat, "kept by both" among it.
    let (_, welcome) = machine.add(ben.device(), packages[0].clone());
    let order = machine.order();
    assert_eq!(ben.join(order, welcome, &machine.chat, machine.epoch()), None);
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    pass(&mut machine, &ben, &info);
    assert_eq!(texts(&ben), ["kept by both"], "kept once");
}

/// Ben's home seals `text`, and the machine's home takes it: ben's own
/// home never sees it ordered.
fn said_unseen(machine: &mut Machine, ben: &TestHome, text: &str) {
    let sealed = ben.step(|step| step.seal(Text::new(text).unwrap(), None)).unwrap();
    let Sealed::Ciphertext(sealed) = sealed else { panic!("not sealed") };
    let order = machine.order();
    assert_eq!(machine.home.take(order, Passed::ToChat(sealed.ciphertext().to_vec()), &machine.chat), None);
}

/// Ben's home waits to be let in again, and is, and passed the chat.
fn let_in_again(machine: &mut Machine, ben: &TestHome) {
    let outside = machine.info(vec![machine.home.device()], vec![], ToldStanding::Outside { key_packages: 0 });
    let look = ben
        .step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: outside.clone() },
                dialed: None,
            })
        })
        .unwrap();
    let Look::Give(packages) = look else { panic!("no key packages: {look:?}") };
    let (_, welcome) = machine.add(ben.device(), packages[0].clone());
    let order = machine.order();
    assert_eq!(ben.join(order, welcome, &machine.chat, machine.epoch()), None);
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    pass(machine, ben, &info);
}

/// How `home` keeps what said `text`: each entry's place and whether it
/// is a message.
fn kept_as(home: &TestHome, text: &str) -> Vec<(Placed, bool)> {
    let (entries, _) = home.step(|step| step.kept_next(&mut KeptReader::default(), usize::MAX)).unwrap();
    let says = |entry: &&Entry| match &entry.what {
        Happened::Message { text: said, .. }
        | Happened::NotSent { text: said, .. }
        | Happened::MaybeNotSent { text: said, .. } => said == text,
        _ => false,
    };
    entries.iter().filter(says).map(|entry| (entry.placed, matches!(entry.what, Happened::Message { .. }))).collect()
}

#[test]
fn a_message_a_home_gave_up_as_maybe_not_sent_that_its_history_shows_sent_is_kept_once_as_passed_on() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    said_unseen(&mut machine, &ben, "sent before ben was out");
    let after = seal(&machine.home, machine.home.place.client, "said after it");
    machine.pass_back(after.ciphertext());
    let removal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.remove(&yori_net::PublicKey::from_bytes(ben.device()).unwrap()).unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&removal);
    // Ben is told it is out before it took its echo or its removal.
    told_out(&machine, &ben);
    let_in_again(&mut machine, &ben);
    let by = machine.home.device();
    assert_eq!(kept_as(&ben, "sent before ben was out"), [(Placed::PassedOn { by }, true)]);
    assert_eq!(texts(&ben), ["sent before ben was out", "said after it"], "in the history's order");
}

#[test]
fn a_message_given_up_with_a_new_device_key_that_the_history_shows_sent_is_kept_once_as_passed_on() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    said_unseen(&mut machine, &ben, "sent by the old key");
    yori_net::key::make_new(&ben.scratch.0).unwrap();
    ben.step(|_| ());
    let_in_again(&mut machine, &ben);
    let by = machine.home.device();
    assert_eq!(kept_as(&ben, "sent by the old key"), [(Placed::PassedOn { by }, true)]);
}
