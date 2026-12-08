//! A message this home sealed and the chat relay never took: the client that
//! sealed it stopped before posting it, or never heard back. The relay orders a
//! message in the epoch it was sealed in alone, so once the chat has moved past
//! that epoch it can never be sent: a message of a client that ended, or of the
//! client looking, is kept as not sent then, for this home's people to see; one
//! a running client of the home sealed is that client's to seal again. Until
//! then, the next client up to date posts it again.

use super::Machine;
use crate::chat::Passed;
use crate::chat::Posted;
use crate::session_chat::events::{Entry, Happened, Placed};
use crate::session_chat::folder::clients::{ClientId, ClientMark};
use crate::session_chat::folder::kept_chat::kept_reader::KeptReader;
use crate::session_chat::work::say::{InFlight, Sealed};
use yori_chat::Text;

#[test]
fn what_a_client_that_ended_or_this_one_sealed_is_kept_as_not_sent_once_its_epoch_is_over_and_a_running_ones_is_left_to_it()
 {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    // A client of the home that ended: no mark of its is held.
    let ended = ClientId::for_tests(9);
    let seal = |client: ClientId, text: &str| {
        let sealed = ben.step_as(client, |step| step.seal(Text::new(text).unwrap(), None)).unwrap();
        let Sealed::Ciphertext(in_flight) = sealed else { panic!("not sealed") };
        in_flight
    };
    let ciphertexts = |in_flight: Vec<InFlight>| -> Vec<Vec<u8>> {
        in_flight.iter().map(|sent| sent.ciphertext().to_vec()).collect()
    };
    let lost = seal(ended, "lost as it left");
    let mine = seal(ben.place.client, "never heard back");
    let theirs = seal(running.id(), "still being sent");
    // Of its epoch still: the next client up to date posts each of its own
    // and the ended one's again; the running one's is that one's.
    let to_post = ben.step(|step| step.settle_unordered()).unwrap();
    assert_eq!(ciphertexts(to_post), ciphertexts(vec![lost.clone(), mine.clone()]));

    // A change: none of them can be sent as it is.
    let renewal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&renewal);
    let last = machine.order();
    assert_eq!(ben.take(last, Passed::ToChat(renewal), &machine.chat), None);
    let entries = ben_entries(&ben);
    assert_eq!(not_sent(&entries), [(last, "lost as it left"), (last, "never heard back")]);
    // A client still sending one it learns is gone isn't sealed again.
    assert!(!ben.step(|step| step.refused_as_stale(&lost, machine.epoch())).unwrap());

    // The running one ends without settling its own: the next client up to
    // date keeps it as not sent, after the last item it took.
    drop(running);
    assert_eq!(ciphertexts(ben.step(|step| step.settle_unordered()).unwrap()), [] as [Vec<u8>; 0]);
    let entries = ben_entries(&ben);
    assert_eq!(not_sent(&entries).last(), Some(&(last, "still being sent")));
    assert!(!ben.step(|step| step.refused_as_stale(&theirs, machine.epoch())).unwrap());
}

pub(super) fn ben_entries(ben: &super::TestHome) -> Vec<Entry> {
    ben.step(|step| step.kept_next(&mut KeptReader::default(), usize::MAX)).unwrap().0
}

/// Each message kept as not sent: where, and what it said.
pub(super) fn not_sent(entries: &[Entry]) -> Vec<(u64, &str)> {
    unsent(entries, |what| match what {
        Happened::NotSent { text, .. } => Some(text.as_str()),
        _ => None,
    })
}

/// Each message kept as maybe not sent: where, and what it said.
pub(super) fn maybe_not_sent(entries: &[Entry]) -> Vec<(u64, &str)> {
    unsent(entries, |what| match what {
        Happened::MaybeNotSent { text, .. } => Some(text.as_str()),
        _ => None,
    })
}

fn unsent<'e>(entries: &'e [Entry], text: impl Fn(&'e Happened) -> Option<&'e str>) -> Vec<(u64, &'e str)> {
    let place = |entry: &Entry| match entry.placed {
        Placed::NotOrdered { after } => after,
        _ => unreachable!(),
    };
    entries.iter().filter_map(|entry| text(&entry.what).map(|text| (place(entry), text))).collect()
}

#[test]
fn what_was_set_aside_is_kept_as_not_sent_when_the_home_is_removed_or_its_state_let_go() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    // Its client sealed it and died; then ben is taken out of the chat.
    let sealed = ben.step_as(ClientId::for_tests(9), |step| step.seal(Text::new("sealed, then out").unwrap(), None));
    let Sealed::Ciphertext(_) = sealed.unwrap() else { panic!("not sealed") };
    let removal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.remove(&yori_net::PublicKey::from_bytes(ben.device()).unwrap()).unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&removal);
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(removal), &machine.chat), None);
    assert!(ben.step(|step| step.held().unwrap()).is_none(), "its state is gone");
    let entries = ben_entries(&ben);
    assert_eq!(not_sent(&entries), [(order, "sealed, then out")]);
}

/// Ben's home, told it is out of the chat in a later epoch: its state
/// goes, as a client giving the chat up lets it go.
pub(super) fn told_out(machine: &Machine, ben: &super::TestHome) {
    let joined_in = ben.step(|step| step.held().unwrap().unwrap().chat.epoch());
    let mut out = machine.info(vec![machine.home.device()], vec![], crate::chat::Standing::Outside { key_packages: 0 });
    out.epoch = joined_in + 1;
    let told = crate::session_chat::work::look::Told {
        chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: out.clone() },
        dialed: None,
    };
    ben.step(|step| step.look(&told)).unwrap();
    assert!(ben.step(|step| step.held().unwrap()).is_none());
}

pub(super) fn seal(ben: &super::TestHome, client: ClientId, text: &str) -> InFlight {
    let sealed = ben.step_as(client, |step| step.seal(Text::new(text).unwrap(), None)).unwrap();
    let Sealed::Ciphertext(in_flight) = sealed else { panic!("not sealed") };
    in_flight
}

/// How many entries a reader reading the kept chat afresh is told of
/// what says `text`.
pub(super) fn told_of(ben: &super::TestHome, text: &str) -> usize {
    let says = |what: &Happened| match what {
        Happened::Message { text: said, .. }
        | Happened::NotSent { text: said, .. }
        | Happened::MaybeNotSent { text: said, .. } => said == text,
        _ => false,
    };
    ben_entries(ben).iter().filter(|entry| says(&entry.what)).count()
}

#[test]
fn what_was_set_aside_is_kept_as_maybe_not_sent_when_told_the_home_is_out_a_running_clients_too() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    seal(&ben, ben.place.client, "then the chat went");
    seal(&ben, ClientId::for_tests(9), "its client ended");
    seal(&ben, running.id(), "in flight as its client died");
    let taken = ben.step(|step| step.states.read(&machine.chat, |state| state.taken).unwrap().unwrap());
    told_out(&machine, &ben);
    // Each is kept as maybe sent, the running client's too while it runs:
    // this home may have missed their echoes, so none is said not sent.
    let entries = ben_entries(&ben);
    assert_eq!(not_sent(&entries), []);
    let mut maybe = maybe_not_sent(&entries);
    maybe.sort();
    let died = (taken, "in flight as its client died");
    assert_eq!(maybe, [died, (taken, "its client ended"), (taken, "then the chat went")]);
    // The running client dies before it hears back: what was kept of its
    // message is what stays, and the next client up to date keeps nothing
    // of it again.
    drop(running);
    assert!(ben.step(|step| step.settle_unordered()).unwrap().is_empty());
    assert_eq!(ben_entries(&ben), entries);
}

#[test]
fn a_running_client_that_hears_back_after_the_chat_was_given_up_changes_what_was_kept_and_keeps_nothing_twice() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let answered = seal(&ben, running.id(), "posted as the chat went");
    seal(&ben, running.id(), "not answered as the chat went");
    let refused = seal(&ben, running.id(), "refused as the chat went");
    let taken = ben.step(|step| step.states.read(&machine.chat, |state| state.taken).unwrap().unwrap());
    told_out(&machine, &ben);
    // A reader that follows the chat, as a running client's does.
    let mut following = KeptReader::default();
    let mut follow = || ben.step(|step| step.kept_next(&mut following, usize::MAX)).unwrap().0;
    let given_up = follow();
    let mut maybe = maybe_not_sent(&given_up);
    maybe.sort();
    let all = [
        (taken, "not answered as the chat went"),
        (taken, "posted as the chat went"),
        (taken, "refused as the chat went"),
    ];
    assert_eq!(maybe, all, "each kept as maybe sent by the client giving the chat up");

    // The running client hears back, its chat's state gone: what was kept
    // of each changes as the answer says, however often it is told. One
    // it never hears back of stays as it is.
    let posted = Posted { order: taken + 5, at: 77 };
    for _ in 0..2 {
        ben.step_as(running.id(), |step| step.ordered(&answered, posted)).unwrap();
        assert!(
            !ben.step_as(running.id(), |step| step.refused_as_stale(&refused, machine.epoch())).unwrap(),
            "never sealed again"
        );
    }
    let entries = ben_entries(&ben);
    let messages: Vec<_> = entries
        .iter()
        .filter_map(|entry| match (&entry.placed, &entry.what) {
            (Placed::Ordered { order, at }, Happened::Message { text, .. }) => Some((*order, *at, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(messages, [(taken + 5, 77, "posted as the chat went")]);
    assert_eq!(not_sent(&entries), [(taken, "refused as the chat went")]);
    assert_eq!(maybe_not_sent(&entries), [(taken, "not answered as the chat went")]);
    for (_, text) in all {
        assert_eq!(told_of(&ben, text), 1, "{text} kept once");
    }
    // The reader that told them as maybe sent is told what two became.
    let changed = follow();
    assert_eq!(not_sent(&changed), [(taken, "refused as the chat went")]);
    assert!(
        changed
            .iter()
            .any(|entry| matches!(&entry.what, Happened::Message { text, .. } if text == "posted as the chat went"))
    );
    assert_eq!(changed.len(), 2, "{changed:?}");
}

#[test]
fn what_was_set_aside_is_kept_as_maybe_not_sent_when_the_home_is_given_a_new_device_key() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sealed = ben.step(|step| step.seal(Text::new("before the new key").unwrap(), None)).unwrap();
    let Sealed::Ciphertext(_) = sealed else { panic!("not sealed") };
    let taken = ben.step(|step| step.states.read(&machine.chat, |state| state.taken).unwrap().unwrap());
    yori_net::key::make_new(&ben.scratch.0).unwrap();
    ben.step(|_| ());
    assert!(!ben.holds_state(&machine.chat));
    assert_eq!(maybe_not_sent(&ben_entries(&ben)), [(taken, "before the new key")]);
}
