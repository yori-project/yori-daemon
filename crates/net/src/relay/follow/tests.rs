//! The follower's take-overs, by the clock a paused runtime keeps.

use super::*;
use crate::relay::direct::on_networks::Network;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Has no socket so many times, then takes the place over.
struct NoSocketYet(AtomicUsize);

impl TakesOver for NoSocketYet {
    fn take_over(&self, _: Why) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.try_again()
    }

    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async move {
            match self.0.fetch_sub(1, Ordering::Relaxed) {
                0 => Ok(()),
                _ => Err(TakeOver::NoSocket("no sockets left".into())),
            }
        })
    }

    fn kept_until(&self) -> Instant {
        Instant::now() + std::time::Duration::from_secs(90)
    }
}

#[tokio::test(start_paused = true)]
async fn a_machine_with_no_socket_yet_asks_again_soon_however_many_times_it_had_none() {
    let tries = 6;
    let link = NoSocketYet(AtomicUsize::new(tries));
    let (_tell, here) = watch::channel(Some(Network { moves: 0 }));
    let (_route, route) = watch::channel(None);
    let started = tokio::time::Instant::now();
    assert_eq!(takes_over(&link, &mut Moving { here, route }, Why::Moved).await, Took::Over);
    let first = yori_proto::timers::get().relay_retry_first;
    let waited = started.elapsed();
    assert!(waited <= first * tries as u32 + first / 2, "waited {waited:?} for {tries} tries");
}

#[tokio::test(start_paused = true)]
async fn a_relay_unanswered_is_taken_over_at_once_then_after_its_gap_unless_the_machine_moves_meanwhile() {
    let (tell, mut here) = watch::channel(Some(Network { moves: 0 }));
    let (say, mut unanswered) = watch::channel(0u64);
    here.borrow_and_update();
    let mut backoff = UnansweredBackoff::new(yori_proto::timers::get());
    say.send_replace(1);
    let first = needed(&mut here, &mut unanswered, &backoff).await.unwrap();
    assert_eq!((first.why, first.waited), (Why::Unanswered, std::time::Duration::ZERO));
    backoff.proved(Why::Unanswered, first.waited, Instant::now());

    // Again soon after: it waits its gap.
    say.send_replace(2);
    let started = Instant::now();
    let second = needed(&mut here, &mut unanswered, &backoff).await.unwrap();
    assert_eq!(second.why, Why::Unanswered);
    assert_eq!(started.elapsed(), yori_proto::timers::get().relay_retry_first);
    backoff.proved(Why::Unanswered, second.waited, Instant::now());

    // Again, and the machine moves during the gap: a move's take-over,
    // at once.
    say.send_replace(3);
    let moving = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        tell.send_replace(Some(Network { moves: 1 }));
    };
    let (third, ()) = tokio::join!(needed(&mut here, &mut unanswered, &backoff), moving);
    assert_eq!(third.unwrap().why, Why::Moved);
}

/// Never finishes an attempt, counting them.
struct Hangs(AtomicUsize);

impl TakesOver for Hangs {
    fn take_over(&self, _: Why) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.try_again()
    }

    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Box::pin(std::future::pending())
    }

    fn kept_until(&self) -> Instant {
        Instant::now() + std::time::Duration::from_secs(90)
    }
}

#[tokio::test(start_paused = true)]
async fn a_take_over_under_way_is_made_again_once_the_relay_is_reached_from_another_address() {
    let link = Hangs(AtomicUsize::new(0));
    let (_tell, here) = watch::channel(Some(Network { moves: 0 }));
    let (reroute, route) = watch::channel(Some(std::net::IpAddr::from([192, 0, 2, 7])));
    let mut moving = Moving { here, route };
    moving.route.borrow_and_update();
    let rerouting = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        reroute.send_replace(Some(std::net::IpAddr::from([192, 0, 2, 8])));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    tokio::select! {
        _ = takes_over(&link, &mut moving, Why::Moved) => panic!("a take-over that hangs finished"),
        () = rerouting => {}
    }
    assert_eq!(link.0.load(Ordering::Relaxed), 2);
}

/// Comes to nothing, as from a network the relay can't be reached
/// from, noting when each attempt started; the place kept until a
/// fixed deadline.
struct Unreachable {
    started: std::sync::Mutex<Vec<Instant>>,
    kept_until: Instant,
}

impl TakesOver for Unreachable {
    fn take_over(&self, _: Why) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.try_again()
    }

    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.started.lock().unwrap().push(Instant::now());
        Box::pin(async { Err(TakeOver::Unreached("no answer".into())) })
    }

    fn kept_until(&self) -> Instant {
        self.kept_until
    }
}

#[tokio::test(start_paused = true)]
async fn a_take_over_is_retried_within_the_places_deadline_and_at_once_on_a_move() {
    let table = yori_proto::timers::get();
    let start = Instant::now();
    let link = Unreachable { started: Default::default(), kept_until: start + std::time::Duration::from_secs(30) };
    let (tell, here) = watch::channel(Some(Network { moves: 0 }));
    let (_route, route) = watch::channel(None);
    let mut watched = Moving { here, route };
    watched.here.borrow_and_update();
    let moving = async {
        tokio::time::sleep(std::time::Duration::from_millis(4500)).await;
        tell.send_replace(Some(Network { moves: 1 }));
    };
    let (taken, ()) = tokio::join!(takes_over(&link, &mut watched, Why::Moved), moving);
    assert_eq!(taken, Took::OutOfTime, "taken over by a relay that never answered");
    let started: Vec<u64> = link.started.lock().unwrap().iter().map(|at| (*at - start).as_millis() as u64).collect();
    // 0, 1, 3 s; the move at 4.5 s at once; then 8 s apart, the most,
    // and the last at the deadline less `take_over_least`, none after.
    let latest = (link.kept_until - table.take_over_least - start).as_millis() as u64;
    assert_eq!(started, [0, 1000, 3000, 4500, 12500, 20500, latest]);
    assert_eq!(Instant::now() - start, std::time::Duration::from_millis(latest));
}

/// Takes the place over at its first attempt, counting attempts; the
/// place kept until a deadline the test sets.
struct KeptUntil {
    attempts: AtomicUsize,
    kept_until: std::sync::Mutex<Instant>,
}

impl TakesOver for KeptUntil {
    fn take_over(&self, _: Why) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.try_again()
    }

    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { Ok(()) })
    }

    fn kept_until(&self) -> Instant {
        *self.kept_until.lock().unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn a_take_over_that_ran_out_of_time_leaves_the_next_move_followed() {
    // #240: the follower stopped for good once a take-over ran out of
    // the place's time, so a connection whose place the relay kept
    // still never followed the machine again.
    let link = KeptUntil { attempts: AtomicUsize::new(0), kept_until: std::sync::Mutex::new(Instant::now()) };
    let (tell, here) = watch::channel(Some(Network { moves: 0 }));
    let (_route, route) = watch::channel(None);
    let (_say, unanswered) = watch::channel(0u64);
    let moves = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        tell.send_replace(Some(Network { moves: 1 }));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(link.attempts.load(Ordering::Relaxed), 0, "an attempt started past the place's time");
        *link.kept_until.lock().unwrap() = Instant::now() + std::time::Duration::from_secs(90);
        tell.send_replace(Some(Network { moves: 2 }));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    tokio::select! {
        () = keep_following(Moving { here, route }, unanswered, &link) => panic!("it stopped following"),
        () = moves => {}
    }
    assert_eq!(link.attempts.load(Ordering::Relaxed), 1, "the move after it wasn't followed");
}
