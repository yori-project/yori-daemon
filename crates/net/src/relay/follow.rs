//! A machine's connection to its relay follows it to each new network. The
//! relay never carries a connection to another address (its migration is off),
//! so once this machine's own addresses change the connection is taken over
//! from where it is now ([`Link::take_over`]): a new connection, with a
//! handshake and key proof of its own, takes its place at the relay, and
//! every connection through it goes on. A listener's place and a
//! dialer's alike. A take-over under way when the addresses change again
//! is given up and made again from where the machine is then: from a
//! network it has left it can't finish, and the relay takes the place
//! over with the secret before until the machine says it holds the new
//! one.

use super::TakeOver;
use super::direct::on_networks::{Here, OnNetworks, Route};
use futures_util::future::BoxFuture;
use schedule::{Failed, Schedule};
use std::sync::Arc;
use tokio::sync::watch;
use tokio::time::Instant;
use unanswered::UnansweredBackoff;
pub(crate) use unanswered::Why;

pub(crate) mod own_socket;
mod schedule;
mod unanswered;

/// How a connection to a relay is taken over from where this machine is
/// now: a listener's on its own socket ([`own_socket::OwnSocket`]), whose port it
/// listens and tells its peers on; a dialer's
/// place's on a new socket each time (`super::place`), so nothing it sends on
/// one network shares a port with what it sent on another, and for a relay that
/// stopped answering on a fresh socket there.
pub(crate) trait TakesOver: Send + Sync {
    /// The first attempt of a take-over for `why`.
    fn take_over(&self, why: Why) -> BoxFuture<'_, Result<(), TakeOver>>;

    /// Each later attempt of the same take-over, from where the first
    /// went.
    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>>;

    /// Until when the relay keeps the place ([`Link::kept_until`]).
    fn kept_until(&self) -> Instant;
}

/// What tells a follower to take its connection over: the machine's own
/// addresses, as a watch sees them, and the connection's word that the
/// relay isn't answering (a count that goes up with each).
pub(crate) struct Told {
    pub networks: Arc<OnNetworks>,
    pub unanswered: watch::Receiver<u64>,
}

/// Take `link` over from where this machine is now each time its own
/// addresses change, and when the relay stops answering, as the
/// unanswered backoff says ([`UnansweredBackoff`]): a local move first
/// takes over at once. A relay that can't be reached from there yet is
/// tried again after waits that grow ([`super::backoff`]), and at once
/// when the addresses change again, until it is taken over or the
/// connection is over. Never resolves: it ends with whoever holds it.
pub(crate) async fn follow(told: Told, link: Arc<dyn TakesOver>) {
    let Told { networks, unanswered } = told;
    let moving = Moving { here: networks.here(), route: networks.route() };
    keep_following(moving, unanswered, link.as_ref()).await;
    std::future::pending().await
}

/// [`follow`]'s take-overs, until the connection or the watch is over. A
/// take-over that ran out of the place's time ends only itself: the next
/// move, or the relay's next silence, is followed as any is, for as long
/// as the connection lasts (the relay may keep the place still, its holder
/// having never gone quiet there).
async fn keep_following(mut moving: Moving, mut unanswered: watch::Receiver<u64>, link: &dyn TakesOver) {
    let mut backoff = UnansweredBackoff::new(yori_proto::timers::get());
    // Where the machine is when the connection is made is no change.
    if moving.here.wait_for(Option::is_some).await.is_err() {
        return;
    }
    moving.here.borrow_and_update();
    moving.route.borrow_and_update();
    unanswered.borrow_and_update();
    while let Some(Needed { why, waited }) = needed(&mut moving.here, &mut unanswered, &backoff).await {
        match takes_over(link, &mut moving, why).await {
            Took::Over => backoff.proved(why, waited, Instant::now()),
            Took::OutOfTime => {}
            Took::Gone => return,
        }
        // A word said while the take-over ran was of the transport it replaced.
        unanswered.borrow_and_update();
    }
}

/// What a take-over came to.
#[derive(Debug, PartialEq, Eq)]
enum Took {
    /// The place is this machine's new connection's.
    Over,
    /// No attempt could start, or finish, before the relay gives the
    /// place up.
    OutOfTime,
    /// The connection, or the watch, is over.
    Gone,
}

/// A take-over needed: why, and how long it waited for the unanswered
/// backoff before it started.
struct Needed {
    why: Why,
    waited: std::time::Duration,
}

/// Once a take-over is needed, and why: the machine moved, or the relay
/// stopped answering and its backoff has passed (a move meanwhile is
/// taken first). `None` once the watch or the connection is over.
async fn needed(
    here: &mut watch::Receiver<Here>,
    unanswered: &mut watch::Receiver<u64>,
    backoff: &UnansweredBackoff,
) -> Option<Needed> {
    let moved = Needed { why: Why::Moved, waited: std::time::Duration::ZERO };
    tokio::select! {
        changed = here.changed() => {
            changed.ok()?;
            here.borrow_and_update();
            Some(moved)
        }
        said = unanswered.changed() => {
            said.ok()?;
            unanswered.borrow_and_update();
            let waited = backoff.wait(Instant::now());
            match waited.is_zero() || waits_or_moves(here_moves(here), waited).await? == Waited::Out {
                true => Some(Needed { why: Why::Unanswered, waited }),
                false => Some(moved),
            }
        }
    }
}

/// Take `link` over for `why` from where this machine is now: tried
/// again as the take-over's schedule says while the relay can't be
/// reached from there, or there is no socket to reach it from
/// ([`Schedule`]), and at once when the addresses change again, never
/// starting so late that the relay will have given the place up first.
async fn takes_over(link: &dyn TakesOver, moving: &mut Moving, why: Why) -> Took {
    let mut schedule = Schedule::new(yori_proto::timers::get());
    let mut first = Some(why);
    loop {
        if schedule.latest(Instant::now(), link.kept_until()).is_none() {
            return Took::OutOfTime;
        }
        let failed = match take_over_from_here(link, moving, first.take()).await {
            Some(Ok(())) => return Took::Over,
            None | Some(Err(TakeOver::Gone(_))) => return Took::Gone,
            Some(Err(TakeOver::Unreached(_))) => Failed::Unreached,
            Some(Err(TakeOver::NoSocket(_))) => Failed::NoSocket,
        };
        let Some(next) = schedule.after(failed, Instant::now(), link.kept_until()) else { return Took::OutOfTime };
        if waits_or_moves(moving.changed(), next.saturating_duration_since(Instant::now())).await.is_none() {
            return Took::Gone;
        }
    }
}

/// How a wait ended.
#[derive(Debug, PartialEq, Eq)]
enum Waited {
    Out,
    Moved,
}

/// Wait `wait`, or until `changed` says the machine moved. `None`: it is
/// watched no more.
async fn waits_or_moves(changed: impl Future<Output = Option<()>>, wait: std::time::Duration) -> Option<Waited> {
    tokio::select! {
        () = tokio::time::sleep(wait) => Some(Waited::Out),
        moved = changed => moved.map(|()| Waited::Moved),
    }
}

/// Once `here` says the machine moved; `None` once it is watched no more.
async fn here_moves(here: &mut watch::Receiver<Here>) -> Option<()> {
    here.changed().await.ok()?;
    here.borrow_and_update();
    Some(())
}

/// What a take-over under way, or the wait between its attempts, gives
/// way to, to be made again from where the machine is then: the machine
/// moving, or the address it reaches the relay from changing.
pub(crate) struct Moving {
    here: watch::Receiver<Here>,
    route: watch::Receiver<Route>,
}

impl Moving {
    /// Once either changes; `None` once they are watched no more.
    /// Cancel-safe.
    async fn changed(&mut self) -> Option<()> {
        tokio::select! {
            changed = here_moves(&mut self.here) => changed,
            changed = self.route.changed() => {
                changed.ok()?;
                self.route.borrow_and_update();
                Some(())
            }
        }
    }
}

/// What a take-over of `link` from where this machine is now came to:
/// its first attempt for `first`, or a later one; `None` once the
/// machine is watched no more. One under way when it moves, or reaches the
/// relay from elsewhere, is given up and made again from where it is
/// then.
async fn take_over_from_here(
    link: &dyn TakesOver,
    moving: &mut Moving,
    mut first: Option<Why>,
) -> Option<Result<(), TakeOver>> {
    loop {
        let attempt = match first.take() {
            Some(why) => link.take_over(why),
            None => link.try_again(),
        };
        tokio::select! {
            taken = attempt => return Some(taken),
            changed = moving.changed() => changed?,
        }
    }
}

#[cfg(test)]
mod tests;
