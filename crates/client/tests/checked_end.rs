//! A checked end through the crate's public interface, against a real
//! daemon in a scratch home: whom it is refused naming is exactly
//! [`Terminal::others`], in its order, and the list already has them when
//! it is answered; each outcome as a value; who ended and removed a
//! terminal; the removal told before the list without it; and nothing
//! sent to a daemon that can't check an end.

use crate::support;

use support::{Machine, find, until_listed, within};
use yori_client::{
    CheckedEnd, Client, Feature, PersonId, Removal, Size, StartTerminal, Started, TerminalId, TerminalState,
};

const SIZE: Size = Size { cols: 80, rows: 24 };

async fn start(client: &Client, session: Option<&yori_client::SessionId>) -> Started {
    let what = StartTerminal {
        session: session.cloned(),
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    within("starting a terminal", client.start(what)).await.expect("started")
}

/// Who the list says ended `terminal`, once it says it exited.
async fn listed_exited(client: &Client, terminal: &TerminalId) -> Option<yori_client::Person> {
    let mut list = client.sessions().await.unwrap();
    let exited =
        |s: &[yori_client::Session]| find(s, terminal).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }));
    let sessions = until_listed(&mut list, "it to be listed exited", exited).await;
    let TerminalState::Exited { ended_by, .. } = find(&sessions, terminal).unwrap().state.clone() else {
        unreachable!()
    };
    ended_by
}

#[tokio::test]
async fn a_checked_end_is_refused_naming_whom_the_list_counts_and_ends_once_they_are_named() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let other_window = m.connect("alice").await;
    assert!(alice.can(Feature::CheckedEnd));
    let started = start(&alice, None).await;
    // Her own attach makes her a watcher too, which the refusal never
    // names: the list marks that member as this connection.
    let _mine = within("attaching", alice.attach(&started.terminal, SIZE)).await.unwrap();
    let _watching = within("attaching", other_window.attach(&started.terminal, SIZE)).await.unwrap();
    let list = alice.sessions().await.unwrap();

    // Answered only once the list has whom it names: no waiting here.
    let CheckedEnd::Watched(people) = within("ending", alice.end_checked(&started.terminal, &[])).await.unwrap() else {
        panic!("not refused as watched")
    };
    let listed = find(&list.now(), &started.terminal).expect("listed").others();
    assert_eq!(people, listed, "whom the list counts, in its order");
    assert!(matches!(people[..], [yori_client::Watcher { id: PersonId::Connection(_), .. }]), "{people:?}");

    let named: Vec<PersonId> = people.iter().map(|w| w.id).collect();
    assert_eq!(within("ending", alice.end_checked(&started.terminal, &named)).await.unwrap(), CheckedEnd::Ended);
    let by = listed_exited(&alice, &started.terminal).await.expect("ended by someone");
    assert!(by.is_you && by.is_this_device, "{by:?}");
    // Her other window, on this machine's own socket too: her, on this device.
    let to_other = listed_exited(&other_window, &started.terminal).await.expect("ended by someone");
    assert!(to_other.is_you && to_other.is_this_device, "{to_other:?}");

    let again = within("ending again", alice.end_checked(&started.terminal, &named)).await.unwrap();
    assert_eq!(again, CheckedEnd::AlreadyEnded);
    let nowhere = TerminalId::new("#ffffffffffff");
    assert_eq!(within("ending", alice.end_checked(&nowhere, &[])).await.unwrap(), CheckedEnd::NotFound);
}

#[tokio::test]
async fn a_removal_is_told_with_who_removed_and_ended_it_before_the_list_drops_it() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, None).await;
    let kept = start(&alice, Some(&started.session)).await;
    let mut removals = alice.removals();
    assert_eq!(within("ending", alice.end_checked(&started.terminal, &[])).await.unwrap(), CheckedEnd::Ended);
    listed_exited(&alice, &started.terminal).await;
    within("removing", alice.remove(&started.terminal)).await.unwrap();
    let mut list = alice.sessions().await.unwrap();
    until_listed(&mut list, "it to be gone", |s| find(s, &started.terminal).is_none()).await;
    // The list dropped it, so the news of it was told already.
    let removed = std::iter::from_fn(|| removals.try_next()).find(|r| matches!(r, Removal::Removed { .. }));
    let Some(Removal::Removed { terminal, by, ended_by, .. }) = removed else {
        panic!("not told before the list dropped it")
    };
    assert_eq!(terminal, started.terminal);
    assert!(by.is_some_and(|p| p.is_you) && ended_by.is_some_and(|p| p.is_you && p.is_this_device));
    assert!(find(&list.now(), &kept.terminal).is_some());
}

#[tokio::test]
async fn nothing_is_sent_to_a_daemon_that_cant_check_an_end() {
    let m = Machine::new();
    let old = m.connect_as_0_1_1("alice").await;
    assert!(!old.can(Feature::CheckedEnd));
    let started = start(&old, None).await;
    let answer = within("ending", old.end_checked(&started.terminal, &[])).await.unwrap();
    assert_eq!(answer, CheckedEnd::NotChecked);
    let list = old.sessions().await.unwrap();
    assert_eq!(find(&list.now(), &started.terminal).unwrap().state, TerminalState::Running);
}
