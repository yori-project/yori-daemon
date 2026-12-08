use super::{MOST_TRIES, Next, Tried, after, sealed_again};
use crate::chat::Refusal;
use crate::session_chat::outcomes::{NotSent, Said};
use crate::session_chat::runner::{Stale, Waiting};
use crate::session_chat::work::say::{InFlight, Sealed};
use crate::session_chat::work::seal_again::SealedAgain;
use tokio::sync::oneshot;
use yori_chat::Text;

fn waiting() -> Waiting {
    let (reply, _) = oneshot::channel();
    Waiting { text: Text::new("hi").unwrap(), reply, tries: 0, stale: None }
}

fn stale(relay_epoch: u64) -> Stale {
    Stale { sealed: InFlight::for_tests(b"chat", 1), refusal: Box::new(Refusal::StaleEpoch(relay_epoch)) }
}

/// `waiting` after `tried`, held: how many tries it has, and the epoch its
/// stale seal waits for.
fn held(next: Next) -> (u32, Option<u64>) {
    let Next::Hold(waiting) = next else { panic!("not held") };
    (waiting.tries, waiting.stale.and_then(|stale| stale.refusal.seal_again_in()))
}

#[test]
fn a_send_answered_is_answered_and_one_refused_as_stale_is_held_with_its_seal_as_a_try() {
    let said = Ok(Ok(Said { order: 3, at: 4 }));
    let Next::Answer(_, answer) = after(waiting(), Tried::Done(said)) else { panic!("not answered") };
    assert_eq!(answer.unwrap(), Ok(Said { order: 3, at: 4 }));
    assert_eq!(held(after(waiting(), Tried::Stale(stale(5)))), (1, Some(5)));
    assert_eq!(held(after(waiting(), Tried::Again)), (1, None));
}

#[test]
fn waiting_for_this_home_to_take_what_the_machine_ordered_is_no_try_however_long() {
    let mut send = waiting();
    send.stale = Some(stale(5));
    for _ in 0..(MOST_TRIES * 4) {
        let Next::Hold(still) = after(send, Tried::NotYet) else { panic!("given up while it waited") };
        send = still;
    }
    assert_eq!((send.tries, send.stale.and_then(|stale| stale.refusal.seal_again_in())), (0, Some(5)));
}

#[test]
fn a_send_the_chat_moved_on_before_too_often_is_given_up_with_its_stale_seal() {
    let mut send = waiting();
    for tries in 1..MOST_TRIES {
        let Next::Hold(still) = after(send, Tried::Stale(stale(u64::from(tries)))) else { panic!("given up too soon") };
        send = still;
    }
    let Next::Busy(busy) = after(send, Tried::Again) else { panic!("not given up") };
    let refused = busy.stale.map(|stale| *stale.refusal);
    assert_eq!(refused, Some(Refusal::StaleEpoch(u64::from(MOST_TRIES - 1))), "its seal is let go of");
}

#[test]
fn a_seal_again_settled_elsewhere_tells_the_caller_the_machines_refusal_and_one_not_yet_waits() {
    for refusal in [Refusal::StaleEpoch(7), Refusal::CommitFirst(6)] {
        let Err(Tried::Done(Ok(Err(refused)))) = sealed_again(SealedAgain::Settled, refusal.clone()) else {
            panic!("not told")
        };
        assert_eq!(refused, NotSent::Refused(refusal));
    }
    let stale = || Refusal::StaleEpoch(7);
    assert!(matches!(sealed_again(SealedAgain::NotYet, stale()), Err(Tried::NotYet)));
    assert!(matches!(sealed_again(SealedAgain::Sealed(Sealed::ChangeWaits), stale()), Ok(Sealed::ChangeWaits)));
}
