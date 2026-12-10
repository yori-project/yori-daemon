use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Long enough that no race here runs out of time.
fn later() -> Patience {
    within(Duration::from_secs(60))
}

/// `most` from the first handshake, with nothing else to cut it short.
fn within(most: Duration) -> Patience {
    Patience { most, by: None }
}

const ONE: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
const TWO: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));

#[tokio::test(start_paused = true)]
async fn the_first_handshake_to_complete_is_taken_and_every_other_is_dropped_before_it_completes() {
    let cached = Cached::default();
    cached.found(&[ONE, TWO]);
    let completed = Arc::new(AtomicUsize::new(0));
    let attempt = |ip: IpAddr| {
        let completed = completed.clone();
        async move {
            let took = if ip == ONE { 20 } else { 10 };
            tokio::time::sleep(Duration::from_millis(took)).await;
            completed.fetch_add(1, Ordering::Relaxed);
            Ok::<_, anyhow::Error>(ip)
        }
    };
    let won = first(&cached, std::future::pending(), |_| true, attempt, later()).await.unwrap();
    assert_eq!(won, TWO);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(completed.load(Ordering::Relaxed), 1, "the other went on after one was taken");
}

#[tokio::test]
async fn a_lookup_joins_the_race_as_it_answers_and_is_kept() {
    let cached = Cached::default();
    let lookup = async { Ok(vec![TWO]) };
    let won = first(&cached, lookup, |_| true, |ip| async move { Ok::<_, anyhow::Error>(ip) }, later()).await.unwrap();
    assert_eq!(won, TWO);
    assert_eq!(cached.addresses(), [TWO]);
}

#[tokio::test]
async fn it_fails_once_every_handshake_has_and_the_lookup_answered() {
    let cached = Cached::default();
    cached.found(&[ONE]);
    let lookup = async { Ok(vec![ONE]) };
    let refused = |_| async { Err::<IpAddr, _>("refused") };
    let Err(lost) = first(&cached, lookup, |_| true, refused, later()).await else { panic!("it was taken") };
    assert_eq!((lost.failed, lost.unresolved.is_none()), (vec!["refused"], true));
}

#[tokio::test(start_paused = true)]
async fn at_its_time_it_fails_with_what_the_handshakes_that_finished_said() {
    let cached = Cached::default();
    cached.found(&[ONE, TWO]);
    let attempt = |ip: IpAddr| async move {
        if ip == TWO {
            std::future::pending::<()>().await;
        }
        Err::<IpAddr, _>("refused")
    };
    let patience = within(Duration::from_millis(50));
    let Err(lost) = first(&cached, std::future::pending(), |_| true, attempt, patience).await else { panic!("taken") };
    assert_eq!(lost.failed, ["refused"], "the one still under way added nothing, and lost nothing");
}

#[tokio::test]
async fn a_lookup_that_fails_is_said_with_the_handshakes() {
    let cached = Cached::default();
    let lookup = async { Err(Words::new("no such name")) };
    let attempt = |ip: IpAddr| async move { Ok::<_, &str>(ip) };
    let Err(lost) = first(&cached, lookup, |_| true, attempt, later()).await else { panic!("taken") };
    assert!(lost.failed.is_empty());
    assert_eq!(lost.unresolved.unwrap().to_string(), "no such name");
}

/// A lookup that answers `found` after `took`.
async fn slow(took: Duration, found: Found) -> Found {
    tokio::time::sleep(took).await;
    found
}

#[tokio::test(start_paused = true)]
async fn a_lookup_slower_than_the_patience_that_fails_is_said_as_it_is() {
    let cached = Cached::default();
    let lookup = slow(Duration::from_millis(5200), Err(Words::new("no such name")));
    let attempt = |ip: IpAddr| async move { Ok::<_, &str>(ip) };
    let patience = within(Duration::from_millis(200));
    let Err(lost) = first(&cached, lookup, |_| true, attempt, patience).await else { panic!("taken") };
    assert_eq!(lost.unresolved.map(|e| e.to_string()).as_deref(), Some("no such name"), "{:?}", lost.failed);
}

#[tokio::test(start_paused = true)]
async fn the_patience_runs_from_the_first_handshake_not_from_the_lookup() {
    let cached = Cached::default();
    let lookup = slow(Duration::from_millis(5200), Ok(vec![ONE]));
    let attempt = |ip: IpAddr| async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        Ok::<_, &str>(ip)
    };
    let won = first(&cached, lookup, |_| true, attempt, within(Duration::from_millis(200))).await;
    assert_eq!(won.map_err(|lost| lost.failed), Ok(ONE));
}

#[tokio::test(start_paused = true)]
async fn a_race_waiting_on_its_lookup_ends_at_by() {
    let cached = Cached::default();
    let lookup = slow(Duration::from_millis(5200), Err(Words::new("no such name")));
    let attempt = |ip: IpAddr| async move { Ok::<_, &str>(ip) };
    let by = Instant::now() + Duration::from_millis(300);
    let patience = Patience { most: Duration::from_millis(200), by: Some(by) };
    let Err(lost) = first(&cached, lookup, |_| true, attempt, patience).await else { panic!("taken") };
    assert_eq!((Instant::now(), lost.unresolved.is_none()), (by, true));
}

#[tokio::test(start_paused = true)]
async fn a_lookup_slower_than_the_patience_gives_its_handshakes_the_whole_patience() {
    let (cached, start) = (Cached::default(), Instant::now());
    let lookup = slow(Duration::from_millis(5200), Ok(vec![ONE]));
    let unanswered = |_| std::future::pending::<Result<IpAddr, &str>>();
    let racing = first(&cached, lookup, |_| true, unanswered, within(Duration::from_millis(200)));
    let Err(lost) = tokio::time::timeout(Duration::from_secs(60), racing).await.expect("never ended") else {
        panic!("taken")
    };
    assert_eq!((Instant::now() - start, lost.failed), (Duration::from_millis(5400), vec![]));
}

#[tokio::test(start_paused = true)]
async fn the_handshakes_after_a_slow_lookup_end_at_by_when_it_comes_first() {
    let (cached, start) = (Cached::default(), Instant::now());
    let lookup = slow(Duration::from_millis(5200), Ok(vec![ONE]));
    let unanswered = |_| std::future::pending::<Result<IpAddr, &str>>();
    let patience = Patience { most: Duration::from_millis(200), by: Some(start + Duration::from_millis(5300)) };
    let racing = first(&cached, lookup, |_| true, unanswered, patience);
    let Err(lost) = tokio::time::timeout(Duration::from_secs(60), racing).await.expect("never ended") else {
        panic!("taken")
    };
    assert_eq!((Instant::now() - start, lost.failed), (Duration::from_millis(5300), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_lookup_that_answers_when_no_time_is_left_starts_nothing() {
    let (cached, start) = (Cached::default(), Instant::now());
    let lookup = slow(Duration::from_millis(5200), Ok(vec![ONE]));
    let started = AtomicUsize::new(0);
    let attempt = |ip| {
        started.fetch_add(1, Ordering::Relaxed);
        std::future::ready(Ok::<_, &str>(ip))
    };
    let patience = Patience { most: Duration::from_millis(200), by: Some(start + Duration::from_millis(5200)) };
    let lost = first(&cached, lookup, |_| true, attempt, patience).await;
    assert_eq!((lost.map_err(|lost| lost.failed), started.load(Ordering::Relaxed)), (Err(vec![]), 0));
}

#[test]
fn at_most_eight_of_each_family_are_kept() {
    let cached = Cached::default();
    let v4 = (1..=10).map(|n| IpAddr::V4(Ipv4Addr::new(192, 0, 2, n)));
    let v6 = (1..=10).map(|n| IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, n)));
    let found: Vec<IpAddr> = v6.chain(v4).collect();
    cached.found(&found);
    let kept = cached.addresses();
    assert_eq!(kept.iter().filter(|ip| ip.is_ipv4()).count(), EACH_FAMILY);
    assert_eq!(kept.iter().filter(|ip| ip.is_ipv6()).count(), EACH_FAMILY);
}

#[tokio::test]
async fn only_addresses_the_handshakes_can_go_to_are_raced() {
    let cached = Cached::default();
    let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    cached.found(&[v6, ONE]);
    let attempt = |ip| async move { Ok::<_, anyhow::Error>(ip) };
    let won = first(&cached, std::future::pending(), |ip| ip.is_ipv4(), attempt, later());
    assert_eq!(won.await.unwrap(), ONE);
}
