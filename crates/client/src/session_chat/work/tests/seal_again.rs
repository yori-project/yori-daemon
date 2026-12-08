//! A message the chat relay refused as sealed for an epoch past: it never took
//! it, and the message is sealed again in the epoch after, in its place. Until
//! then it stays set aside, so a client that dies in between loses nothing: the
//! next client of the home seals it again and sends it, once.

use super::unsent::{ben_entries, not_sent, seal, told_of, told_out};
use super::{Machine, TestHome};
use crate::chat::{CannotFollow, Passed, Posted, Standing as ToldStanding};
use crate::session_chat::folder::clients::ClientMark;
use crate::session_chat::folder::sessions::session_files::CannotFollowMark;
use crate::session_chat::status::Standing;
use crate::session_chat::work::change::Due;
use crate::session_chat::work::look::{Look, Told};
use crate::session_chat::work::say::Sealed;
use crate::session_chat::work::seal_again::{self, SealedAgain};
use crate::session_chat::work::take::Took;
use yori_chat::Text;

/// The machine's home changes the chat: its commit, taken back by it.
fn renewal(machine: &mut Machine) -> Vec<u8> {
    let renewal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&renewal);
    renewal
}

#[test]
fn a_message_refused_as_stale_whose_client_dies_before_sealing_it_again_is_sent_by_the_next_client_once() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "sealed as the chat moved on");
    // The machine's home changes the chat first: the post is refused as
    // sealed for an epoch past, and the client dies before it takes the
    // change and seals the message again.
    let renewal = renewal(&mut machine);
    assert!(
        ben.step_as(running.id(), |step| step.refused_as_stale(&sent, machine.epoch())).unwrap(),
        "its to seal again"
    );
    drop(running);

    // The next client takes the change: the message is still the home's,
    // never kept as not sent, and that client seals it again to post.
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(renewal), &machine.chat), None);
    assert_eq!(not_sent(&ben_entries(&ben)), []);
    assert!(ben.step(|step| step.settle_unordered()).unwrap().is_empty(), "never posted again as it was");
    assert_eq!(not_sent(&ben_entries(&ben)), [], "nor kept as not sent once its epoch is past");
    let inside = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let due = ben.step(|step| step.due(&inside, &[])).unwrap();
    let Due::SealedAgain(sealed_again) = due else { panic!("not sealed again: {due:?}") };
    let [again] = sealed_again.as_slice() else { panic!("{sealed_again:?}") };
    assert_ne!(again.ciphertext(), sent.ciphertext(), "a seal of its own, in the epoch after");
    // A client that dies before it posts it: the next posts it again, the
    // same bytes, which the machine answers with its place if it took it.
    let reposted = ben.step(|step| step.settle_unordered()).unwrap();
    let reposted: Vec<&[u8]> = reposted.iter().map(|sent| sent.ciphertext()).collect();
    assert_eq!(reposted, [again.ciphertext()]);
    assert!(matches!(ben.step(|step| step.due(&inside, &[])).unwrap(), Due::Nothing), "sealed again once");

    // The machine takes it: everyone reads it once, and ben keeps it once.
    let order = machine.order();
    let ciphertext = again.ciphertext().to_vec();
    assert_eq!(machine.home.take(order, Passed::ToChat(ciphertext.clone()), &machine.chat), None);
    ben.step(|step| step.ordered(again, Posted { order, at: order })).unwrap();
    assert_eq!(ben.take(order, Passed::ToChat(ciphertext), &machine.chat), None);
    assert_eq!(told_of(&ben, "sealed as the chat moved on"), 1);
    assert_eq!(told_of(&machine.home, "sealed as the chat moved on"), 1);
}

#[test]
fn a_running_client_seals_its_own_message_refused_as_stale_again_in_its_place_once_past_its_epoch() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let sent = seal(&ben, running.id(), "sealed again by its client");
    let renewal = renewal(&mut machine);
    assert!(ben.step_as(running.id(), |step| step.refused_as_stale(&sent, machine.epoch())).unwrap());
    let again = |ben: &TestHome| {
        let text = Text::new("sealed again by its client").unwrap();
        ben.step_as(running.id(), |step| step.seal_again(&sent, text, None)).unwrap()
    };
    assert!(matches!(again(&ben), SealedAgain::NotYet), "not before the change is taken");
    // Another client takes the change: the message is its client's.
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(renewal), &machine.chat), None);
    let inside = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    assert!(matches!(ben.step(|step| step.due(&inside, &[])).unwrap(), Due::Nothing));
    let SealedAgain::Sealed(Sealed::Ciphertext(new)) = again(&ben) else { panic!("not sealed again") };
    let set_aside = ben.step(|step| step.states.read(&machine.chat, |state| state.unordered.len()).unwrap().unwrap());
    assert_eq!(set_aside, 1, "the new seal in the old one's place");
    assert_ne!(new.ciphertext(), sent.ciphertext());
    assert!(matches!(again(&ben), SealedAgain::Settled), "once");
}

#[test]
fn a_message_refused_as_stale_is_kept_as_not_sent_however_its_chat_is_given_up() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sent = seal(&ben, ben.place.client, "refused, then the chat went");
    renewal(&mut machine);
    assert!(ben.step(|step| step.refused_as_stale(&sent, machine.epoch())).unwrap());
    let taken = ben.step(|step| step.states.read(&machine.chat, |state| state.taken).unwrap().unwrap());
    // Told it is out, this home may have missed items: but the machine
    // never took this one.
    told_out(&machine, &ben);
    assert_eq!(not_sent(&ben_entries(&ben)), [(taken, "refused, then the chat went")]);
}

#[test]
fn a_message_refused_as_stale_is_sealed_again_only_once_this_home_reaches_the_epoch_the_machine_said() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let ended = crate::session_chat::folder::clients::ClientId::for_tests(9);
    let sent = seal(&ben, running.id(), "sealed two changes behind");
    let left = seal(&ben, ended, "left two changes behind");
    // The chat moved on twice before the posts reached the machine.
    let (first, second) = (renewal(&mut machine), renewal(&mut machine));
    let relay_epoch = machine.epoch();
    for stale in [&sent, &left] {
        assert!(ben.step_as(running.id(), |step| step.refused_as_stale(stale, relay_epoch)).unwrap());
    }
    let again = |ben: &TestHome| {
        let text = Text::new("sealed two changes behind").unwrap();
        ben.step_as(running.id(), |step| step.seal_again(&sent, text, None)).unwrap()
    };
    let inside = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    // One change taken: still before the machine's epoch, so neither is
    // sealed again, which it would refuse as stale once more.
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(first), &machine.chat), None);
    assert!(matches!(again(&ben), SealedAgain::NotYet));
    assert!(matches!(ben.step(|step| step.due(&inside, &[])).unwrap(), Due::Nothing));
    // Both taken: sealed again, each once.
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(second), &machine.chat), None);
    assert!(matches!(again(&ben), SealedAgain::Sealed(Sealed::Ciphertext(_))));
    let due = ben.step(|step| step.due(&inside, &[])).unwrap();
    assert!(matches!(&due, Due::SealedAgain(sealed) if sealed.len() == 1), "{due:?}");
}

#[test]
fn a_home_that_cant_take_a_change_the_machine_ordered_gives_the_chat_up_and_no_send_waits_for_it() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let running = ClientMark::take(&ben.place.home).unwrap();
    let ended = crate::session_chat::folder::clients::ClientId::for_tests(9);
    let sent = seal(&ben, running.id(), "sealed before a change it couldn't take");
    seal(&ben, ended, "left before a change it couldn't take");
    let mut renewal = renewal(&mut machine);
    let relay_epoch = machine.epoch();
    assert!(ben.step_as(running.id(), |step| step.refused_as_stale(&sent, relay_epoch)).unwrap());
    // The change the machine ordered reaches ben damaged (or made so that
    // ben can't take it): it is the chat's next change all the same.
    let last = renewal.len() - 1;
    renewal[last] ^= 0xff;
    // Something it can't open that is no commit is refused, and no more.
    let order = machine.order();
    let refused = ben.took(order, Passed::ToChat(b"opens nothing".to_vec()), &machine.chat);
    assert!(matches!(refused, Took::Refused(_)), "{refused:?}");
    let order = machine.order();
    let took = ben.took(order, Passed::ToChat(renewal), &machine.chat);
    assert!(matches!(took, Took::Reported(Some(crate::session_chat::events::Refused::Item { .. }))), "{took:?}");
    // It can't follow the chat from here: it gives it up, keeping what was
    // set aside as never sent, and its sender's send is answered.
    assert!(!ben.holds_state(&machine.chat), "it would wait for an epoch it can never reach");
    let mut never: Vec<_> = not_sent(&ben_entries(&ben)).into_iter().map(|(_, text)| text.to_string()).collect();
    never.sort();
    assert_eq!(never, ["left before a change it couldn't take", "sealed before a change it couldn't take"]);
    let text = Text::new("sealed before a change it couldn't take").unwrap();
    let again = ben.step_as(running.id(), |step| step.seal_again(&sent, text, None)).unwrap();
    assert!(matches!(again, SealedAgain::Sealed(Sealed::NotInChat)));
}

#[test]
fn a_message_sealed_again_for_a_client_that_ended_and_refused_as_another_client_posts_it_is_kept_once_as_sent() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let ended = crate::session_chat::folder::clients::ClientId::for_tests(9);
    let (b, c) = (
        crate::session_chat::folder::clients::ClientId::for_tests(2),
        crate::session_chat::folder::clients::ClientId::for_tests(3),
    );
    let left = seal(&ben, ended, "left, then posted by two clients at once");
    let renewal = renewal(&mut machine);
    assert!(ben.step(|step| step.refused_as_stale(&left, machine.epoch())).unwrap());
    let order = machine.order();
    assert_eq!(ben.take(order, Passed::ToChat(renewal), &machine.chat), None);
    // One client of the home seals it again; another picks it to post too.
    let inside = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let due = ben.step_as(b, |step| step.due(&inside, &[])).unwrap();
    let Due::SealedAgain(sealed_again) = due else { panic!("not sealed again: {due:?}") };
    let reposting = ben.step_as(c, |step| step.settle_unordered()).unwrap();
    assert_eq!(reposting.len(), 1);
    // The first is refused (the machine held too much of this home's for
    // a moment): that shows nothing, and nothing is kept. The second is
    // taken.
    let refused = seal_again::heard(&Ok(Err(crate::chat::Refusal::HoldingTooMuch(8))));
    ben.step_as(b, |step| step.sealed_again_heard(&sealed_again[0], refused)).unwrap();
    let order = machine.order();
    ben.step_as(c, |step| step.ordered(&reposting[0], Posted { order, at: order })).unwrap();
    assert_eq!(ben.take(order, Passed::ToChat(sealed_again[0].ciphertext().to_vec()), &machine.chat), None);
    let entries = ben_entries(&ben);
    assert_eq!(not_sent(&entries), [], "said not sent though it was: {entries:?}");
    assert_eq!(told_of(&ben, "left, then posted by two clients at once"), 1);
}

#[test]
fn a_home_that_cant_take_a_change_tells_the_machine_until_it_is_out_then_waits_to_be_let_in_again() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let mut renewal = renewal(&mut machine);
    let last = renewal.len() - 1;
    renewal[last] ^= 0xff;
    let order = machine.order();
    assert!(ben.take(order, Passed::ToChat(renewal), &machine.chat).is_some());
    let look = |you| {
        let info = machine.info(vec![machine.home.device(), ben.device()], vec![], you);
        ben.step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() },
                dialed: None,
            })
        })
        .unwrap()
    };
    // Still in the chat by the machine's word: it tells it, again and
    // again until the machine takes it as one behind.
    for _ in 0..2 {
        let told = look(ToldStanding::Inside);
        assert!(matches!(told, Look::CannotFollow { why: CannotFollow::Commit, .. }), "{told:?}");
    }
    assert!(matches!(look(ToldStanding::Behind), Look::Stand(Standing::Behind)));
    // Asked out, it gives key packages and waits to be let in again.
    assert!(matches!(look(ToldStanding::Outside { key_packages: 0 }), Look::Give(_)));
    assert!(matches!(look(ToldStanding::Joining { epoch: 1 }), Look::Join), "added while away");
}

#[test]
fn a_client_that_dies_giving_the_chat_up_leaves_it_to_the_next_to_finish_whichever_write_it_stopped_after() {
    use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
    // How far it got: the mark alone; the mark and what was set aside
    // kept; the mark, what was kept, and the state gone.
    for stopped_after in 1..=3 {
        let mut machine = Machine::new();
        let ben = machine.let_in();
        seal(&ben, crate::session_chat::folder::clients::ClientId::for_tests(9), "set aside as the client died");
        renewal(&mut machine);
        let order = machine.order();
        let chat = machine.chat.clone();
        ben.step(|step| {
            let mark = CannotFollowMark { chat: chat.clone(), epoch: 0, why: CannotFollow::Commit, at: order };
            step.files.mark_cannot_follow(&step.locked, &mark).unwrap();
            if stopped_after >= 2 {
                // As a dying client giving it up leaves it.
                let how = GivenUp::Unfollowable { at: order };
                unsent::keep_given_up(&step.locked, &step.states, step.in_chat(&chat), how).unwrap();
            }
            if stopped_after >= 3 {
                step.states.delete(&chat).unwrap();
            }
        });
        // The next client looks: it finishes giving the chat up, and tells
        // the machine.
        let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
        let told = ben
            .step(|step| {
                step.look(&Told {
                    chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() },
                    dialed: None,
                })
            })
            .unwrap();
        assert!(
            matches!(told, Look::CannotFollow { why: CannotFollow::Commit, .. }),
            "after write {stopped_after}: {told:?}"
        );
        assert!(!ben.holds_state(&machine.chat), "after write {stopped_after}");
        assert_eq!(told_of(&ben, "set aside as the client died"), 1, "after write {stopped_after}");
        assert_eq!(not_sent(&ben_entries(&ben)).len(), 1, "after write {stopped_after}");
    }
}

#[test]
fn what_the_machines_answer_a_message_sealed_again_for_a_client_that_ended_shows() {
    let posted = Posted { order: 9, at: 10 };
    assert_eq!(seal_again::heard(&Ok(Ok(posted))), seal_again::Heard::Ordered(posted));
    assert_eq!(seal_again::heard(&Ok(Err(crate::chat::Refusal::StaleEpoch(6)))), seal_again::Heard::Stale(6));
    // Another client of the home may post the same bytes, which the
    // machine may take: a refusal shows nothing.
    for refusal in [
        crate::chat::Refusal::NotInChat([1; 32]),
        crate::chat::Refusal::NoChat,
        crate::chat::Refusal::HoldingTooMuch(8),
    ] {
        assert_eq!(seal_again::heard(&Ok(Err(refusal))), seal_again::Heard::Unknown);
    }
    assert_eq!(seal_again::heard(&Err(crate::Error::Disconnected)), seal_again::Heard::Unknown);
}

#[test]
fn the_mark_of_a_commit_a_home_couldnt_take_goes_once_the_machine_tells_of_another_chat_or_none() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let mut renewal = renewal(&mut machine);
    let last = renewal.len() - 1;
    renewal[last] ^= 0xff;
    let order = machine.order();
    assert!(matches!(ben.took(order, Passed::ToChat(renewal), &machine.chat), Took::Reported(_)));
    let mark = || ben.step(|step| step.files.cannot_follow_mark(&step.locked).unwrap());
    assert!(mark().is_some());
    // Told of another chat (the machine ended that one and another was
    // opened), nothing is left to tell of it; nor once it told of none.
    let mut other = machine.info(vec![machine.home.device()], vec![], ToldStanding::Outside { key_packages: 0 });
    other.id = b"another chat".to_vec();
    ben.step(|step| {
        step.look(&Told {
            chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: other.clone() },
            dialed: None,
        })
    })
    .unwrap();
    assert_eq!(mark(), None, "told of another chat");
    let again = CannotFollowMark { chat: machine.chat.clone(), epoch: 0, why: CannotFollow::Commit, at: order };
    ben.step(|step| step.files.mark_cannot_follow(&step.locked, &again).unwrap());
    ben.step(|step| {
        step.look(&Told {
            chat: &crate::chat::Now::None { relay: machine.relay.clone(), next: super::next(1) },
            dialed: None,
        })
    })
    .unwrap();
    assert_eq!(mark(), None, "told of none");
}

#[test]
fn a_client_that_dies_giving_the_chat_up_right_after_its_mark_leaves_the_next_to_finish_it() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    seal(&ben, crate::session_chat::folder::clients::ClientId::for_tests(9), "set aside as it died");
    let mut renewal = renewal(&mut machine);
    let last = renewal.len() - 1;
    renewal[last] ^= 0xff;
    // It takes the commit it can't take, and dies as it keeps what was
    // set aside: what it keeps can't be written.
    let kept = ben.session_folder().join("kept").join(crate::session_chat::folder::chat_folder::hex(&machine.chat));
    let moved = kept.with_extension("aside");
    std::fs::rename(&kept, &moved).unwrap();
    super::block(&kept);
    let order = machine.order();
    let item = crate::chat::Item { order, at: order, what: Passed::ToChat(renewal) };
    let told = crate::session_chat::work::take::ItemTold {
        chat: &machine.chat,
        epoch: 0,
        you: crate::chat::Standing::Inside,
        admits: crate::session_chat::work::take::Admits::default(),
    };
    assert!(ben.step(|step| step.take(&item, Some(&told))).is_err());
    assert!(ben.holds_state(&machine.chat), "its state is still there");
    std::fs::remove_file(&kept).unwrap();
    std::fs::rename(&moved, &kept).unwrap();
    // The next client looks: it finishes giving the chat up, and tells.
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let told = ben
        .step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() },
                dialed: None,
            })
        })
        .unwrap();
    assert!(matches!(told, Look::CannotFollow { why: CannotFollow::Commit, .. }), "{told:?}");
    assert!(!ben.holds_state(&machine.chat));
    assert_eq!(told_of(&ben, "set aside as it died"), 1);
}
