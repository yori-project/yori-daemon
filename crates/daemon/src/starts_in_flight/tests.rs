use super::*;
use crate::config::{Config, Launch};
use crate::link::Speaks;
use crate::terminal::{FirstScreen, InHolder, Terminal, new_screen};
use crate::{Daemon, version};
use futures_util::FutureExt as _;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

/// This test process's terminal token: its own, never a fixed one, since a
/// start given up has every process carrying its token ended, on the whole
/// machine.
static TOKEN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::holder::sweep::new_token().unwrap());
const KAI: crate::grant::Starter = crate::grant::Starter::Key([7; 32]);

fn place() -> Place {
    Place { session: 1, session_name: "api".into(), id: 5, number: 2, name: None }
}

/// Terminal `api/2`'s start, recorded as Kai's as id 1 of a holder that
/// is only a link, and what that link sends its holder.
async fn started(d: &Daemon) -> (Arc<Link>, StartInFlight, UnboundedReceiver<ToHolder>) {
    let (link, outbox) = Link::to_outbox(Speaks::One);
    let start = d.record_start(&link, 1, &place(), &TOKEN, RecordedStarter::Named(KAI)).await.unwrap().unwrap();
    (link, start, outbox)
}

/// Whether the holder was told to end program 1.
fn told_to_end(outbox: &mut UnboundedReceiver<ToHolder>) -> bool {
    std::iter::from_fn(|| outbox.try_recv().ok()).any(|m| matches!(m, ToHolder::Kill { id: 1 }))
}

fn in_flight(d: &Daemon) -> bool {
    !d.starts_in_flight.0.borrow().is_empty()
}

/// Whose `TOKEN` is, its start settled: `None`, nobody's; else who
/// started its terminal.
fn owner(d: &Daemon) -> Option<RecordedStarter> {
    let Some(Ok(owner)) = d.owner_of_token(&TOKEN).now_or_never() else { panic!("its start hasn't settled") };
    owner.map(|o| o.starter)
}

#[tokio::test]
async fn a_start_is_recorded_with_its_token_and_starter_before_its_holder_is_asked() {
    let d = Daemon::new();
    let (link, start, _outbox) = started(&d).await;
    let record = d.records.lock().unwrap().get(&(link.hello.instance, 1)).cloned().unwrap();
    assert_eq!(
        (record.token.as_str(), record.starter, record.name.as_str()),
        (TOKEN.as_str(), RecordedStarter::Named(KAI), "api/2")
    );
    assert_eq!(record.session.map(|s| s.id), Some(5));
    assert!(in_flight(&d));
    // A call carrying its token waits while it is in flight.
    assert!(d.owner_of_token(&TOKEN).now_or_never().is_none(), "answered while in flight");
    start.settled();
    assert!(!in_flight(&d));
    assert_eq!(owner(&d), Some(RecordedStarter::Named(KAI)), "its starter, as its record has it");
}

#[tokio::test]
async fn a_call_waiting_for_a_start_acts_as_its_starter_once_it_settles() {
    let d = Daemon::new();
    let (_link, start, _outbox) = started(&d).await;
    let waiting = tokio::spawn({
        let d = d.clone();
        async move { d.owner_of_token(&TOKEN).await.ok().flatten().map(|o| o.starter) }
    });
    let mut waited = d.callers_waited_for_start();
    waited.wait_for(|n| *n > 0).await.unwrap();
    start.settled();
    assert_eq!(waiting.await.unwrap(), Some(RecordedStarter::Named(KAI)));
}

#[tokio::test]
async fn a_start_whose_holder_never_ran_its_program_leaves_nothing_behind() {
    let d = Daemon::new();
    // Dropped before its holder was asked.
    let (_link, start, mut outbox) = started(&d).await;
    drop(start);
    assert!(d.records.lock().unwrap().is_empty() && !in_flight(&d));
    assert!(!told_to_end(&mut outbox));
    // Refused by its holder.
    let (_link, mut start, mut outbox) = started(&d).await;
    start.sent();
    start.refused();
    assert!(d.records.lock().unwrap().is_empty() && !in_flight(&d));
    assert!(!told_to_end(&mut outbox));
    assert_eq!(d.ended_tokens.lock().unwrap().len(), 0, "a program that never ran keeps no ended token");
    assert_eq!(owner(&d), None, "its token is nobody's");
}

#[tokio::test]
async fn a_start_given_up_once_its_program_may_run_ends_it_and_keeps_its_token_naming_its_starter() {
    let d = Daemon::new();
    let (_link, mut start, mut outbox) = started(&d).await;
    start.sent();
    drop(start);
    assert!(d.records.lock().unwrap().is_empty() && !in_flight(&d));
    assert!(told_to_end(&mut outbox), "its program, which no record names now, runs on");
    assert_eq!(owner(&d), Some(RecordedStarter::Named(KAI)), "kept as an ended terminal's token");
}

#[tokio::test]
async fn a_call_is_refused_once_its_start_has_not_settled_within_the_bound() {
    let mut config = Config::new(None, None, version::info("in-process"), Launch::InProcess, Vec::new());
    config.starts_settle_within = Some(Duration::from_millis(10));
    let d = Daemon::with(config);
    let (_link, _start, _outbox) = started(&d).await;
    match d.owner_of_token(&TOKEN).await {
        Err(StillStarting { address }) => assert_eq!(address, "api/2"),
        Ok(_) => panic!("answered while its start was in flight"),
    }
}

/// A start never takes an id its holder still has recorded: it is told
/// to take the next, never failed for it.
#[tokio::test]
async fn a_start_never_takes_an_id_its_holder_still_has_recorded() {
    let d = Daemon::new();
    let (link, _start, _outbox) = started(&d).await;
    let other = &crate::holder::sweep::new_token().unwrap();
    let taken = d.record_start(&link, 1, &place(), other, RecordedStarter::Unnamed).await;
    assert!(matches!(taken, Ok(None)), "terminal 1's id: {:?}", taken.map(|s| s.map(|s| s.key)));
    let kept = d.records.lock().unwrap().get(&(link.hello.instance, 1)).map(|r| r.token.clone());
    assert_eq!(kept.as_deref(), Some(TOKEN.as_str()), "the record it found was replaced");
}

/// A start never takes a token another terminal's record or an ended
/// terminal has: it gets a fresh one, signed by the daemon's key.
#[tokio::test]
async fn a_start_never_takes_a_token_another_terminal_has() {
    let d = Daemon::new();
    let (link, _start, _outbox) = started(&d).await;
    let ended = crate::holder::sweep::new_token().unwrap();
    let starter = RecordedStarter::Unnamed;
    d.ended_tokens.lock().unwrap().push_back(crate::state::EndedToken { token: ended.clone(), terminal: 9, starter });
    for (id, taken) in [(2, TOKEN.as_str()), (3, ended.as_str())] {
        let start = d.record_start(&link, id, &place(), taken, starter).await.unwrap().unwrap();
        assert_ne!(start.token(), taken, "terminal {id} took another's token");
        assert!(d.token_key.made(start.token()), "terminal {id}'s token isn't the daemon's");
        let recorded = d.records.lock().unwrap().get(&(link.hello.instance, id)).map(|r| r.token.clone());
        assert_eq!(recorded.as_deref(), Some(start.token()), "its record has another");
    }
}

#[tokio::test]
async fn a_start_given_up_takes_only_its_own_record() {
    let d = Daemon::new();
    for ran in [false, true] {
        let (link, mut start, _outbox) = started(&d).await;
        if ran {
            start.sent();
        }
        // Another start has its id now (its holder reached again), with a
        // token of its own.
        let key = (link.hello.instance, 1);
        let other = crate::holder::sweep::new_token().unwrap();
        d.records.lock().unwrap().get_mut(&key).unwrap().token = other.clone();
        drop(start);
        let kept = d.records.lock().unwrap().get(&key).map(|r| r.token.clone());
        assert_eq!(kept, Some(other.clone()), "ran {ran}: the other start's record went");
        d.records.lock().unwrap().clear();
    }
}

#[tokio::test]
async fn a_start_whose_record_went_before_it_was_listed_fails() {
    let d = Daemon::new();
    let (link, start, _outbox) = started(&d).await;
    let key = (link.hello.instance, 1);
    d.records.lock().unwrap().remove(&key);
    let t = Terminal::new(
        place(),
        RecordedStarter::Named(KAI),
        "cat".into(),
        InHolder { link: link.clone(), id: 1 },
        FirstScreen { screen: new_screen(80, 24).unwrap(), applied: 0, approximate: None },
    );
    let session = crate::holder::sweep::Session { id: 1, started: None };
    assert!(d.record(key, start.token(), &t, session, None).is_err(), "listed with no record");
}
