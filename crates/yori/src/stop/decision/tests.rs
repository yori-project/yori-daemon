//! The decision table, row by row.

use super::*;
use crate::stop::outcome::Refusal;

const ME: u32 = 1000;
const OTHER: u32 = 1001;
const DAEMON: u32 = 812;
const STRANGER: u32 = 990;

fn look(lock: LockSeen, listener: ListenerSeen) -> Look {
    Look { lock, listener }
}

fn listens(pid: u32, uid: u32, accepted: bool) -> ListenerSeen {
    ListenerSeen::Listens { pid, uid, accepted }
}

#[test]
fn a_free_lock_with_nothing_listening_is_nothing_running() {
    for time in [Time::Left, Time::Up] {
        let d = decide(&look(LockSeen::Free, ListenerSeen::Nothing), ME, time);
        assert_eq!(d, Decision::Done(Outcome::NotRunning));
    }
}

#[test]
fn a_free_lock_with_a_listener_is_refused() {
    let d = decide(&look(LockSeen::Free, listens(STRANGER, ME, true)), ME, Time::Left);
    assert_eq!(d, Decision::Done(Outcome::Refused(Refusal::ListenerWithoutLock { listener: STRANGER })));
}

#[test]
fn a_held_lock_with_nothing_listening_is_looked_at_again_until_the_time_is_up() {
    let held = look(LockSeen::Held(Some(DAEMON)), ListenerSeen::Nothing);
    assert_eq!(decide(&held, ME, Time::Left), Decision::LookAgain);
    assert_eq!(
        decide(&held, ME, Time::Up),
        Decision::Done(Outcome::Refused(Refusal::NotServing { holder: Some(DAEMON) }))
    );
}

#[test]
fn the_holder_listening_but_not_accepting_is_waited_for_until_the_time_is_up() {
    let starting = look(LockSeen::Held(Some(DAEMON)), listens(DAEMON, ME, false));
    assert_eq!(decide(&starting, ME, Time::Left), Decision::WaitForClose);
    assert_eq!(
        decide(&starting, ME, Time::Up),
        Decision::Done(Outcome::Refused(Refusal::NotServing { holder: Some(DAEMON) }))
    );
}

#[test]
fn another_users_listener_is_refused_before_anything_is_waited_for() {
    for accepted in [false, true] {
        let theirs = look(LockSeen::Held(Some(DAEMON)), listens(DAEMON, OTHER, accepted));
        let d = decide(&theirs, ME, Time::Left);
        assert_eq!(d, Decision::Done(Outcome::Refused(Refusal::AnotherUsers { pid: DAEMON, uid: OTHER })));
    }
}

#[test]
fn the_holder_listening_and_accepting_is_found() {
    for time in [Time::Left, Time::Up] {
        let serving = look(LockSeen::Held(Some(DAEMON)), listens(DAEMON, ME, true));
        assert_eq!(decide(&serving, ME, time), Decision::Found(DAEMON));
    }
}

#[test]
fn a_listener_the_lock_doesnt_name_is_refused_at_once() {
    for accepted in [false, true] {
        let other = look(LockSeen::Held(Some(DAEMON)), listens(STRANGER, ME, accepted));
        let d = decide(&other, ME, Time::Left);
        assert_eq!(d, Decision::Done(Outcome::Refused(Refusal::Disagree { listener: STRANGER, holder: Some(DAEMON) })));
    }
}

#[test]
fn a_lock_naming_nobody_yet_is_looked_at_again_until_the_time_is_up() {
    let unnamed = look(LockSeen::Held(None), listens(STRANGER, ME, true));
    assert_eq!(decide(&unnamed, ME, Time::Left), Decision::LookAgain);
    assert_eq!(
        decide(&unnamed, ME, Time::Up),
        Decision::Done(Outcome::Refused(Refusal::Disagree { listener: STRANGER, holder: None }))
    );
    let quiet = look(LockSeen::Held(None), ListenerSeen::Nothing);
    assert_eq!(decide(&quiet, ME, Time::Up), Decision::Done(Outcome::Refused(Refusal::NotServing { holder: None })));
}

#[test]
fn a_disagreement_is_looked_at_once_more_before_it_is_refused() {
    let disagree = Decision::Done(Outcome::Refused(Refusal::Disagree { listener: STRANGER, holder: Some(DAEMON) }));
    assert_eq!(once_more_before_refusing(disagree.clone(), Looked::First), Decision::LookAgain);
    assert_eq!(once_more_before_refusing(disagree.clone(), Looked::Again), disagree);
    let others = [Decision::Found(DAEMON), Decision::LookAgain, Decision::Done(Outcome::NotRunning)];
    for other in others {
        assert_eq!(once_more_before_refusing(other.clone(), Looked::First), other);
    }
}
