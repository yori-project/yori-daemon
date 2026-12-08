//! Whether one connection through a relay goes direct, and where: what it does
//! on each tick and each probe that proved something, decided here and nowhere
//! else, with no clock or socket of its own.
//!
//! - **A try** pings every address there is for the other end (those it
//!   told, and those its pings came from) [`ROUNDS`] times,
//!   `direct_probe_every` apart, and listens for `direct_quiet`. The first
//!   address whose pong comes back is the path: the connection goes
//!   direct there. An address a try pinged that never answered is pinged
//!   by no try before the next retry, unless a ping comes from it, this
//!   end's own addresses change, or the other end tells it again after
//!   telling a list without it (its link went and came back).
//! - **Direct**, the path is pinged every `direct_keepalive`; once no pong
//!   has come back for `direct_quiet`, or what the connection sends there
//!   has gone unacknowledged that long ([`Going::unanswered`]), the
//!   connection goes back through the relay.
//! - **On the first connection**, dialed straight ([`first`]), nothing is
//!   pinged until it is left, through the relay; at the end that dialed, its
//!   own networks changing leaves it.
//! - **Through the relay**, a try starts every `direct_retry`, and when
//!   either end's addresses change (or when that happened while it was
//!   direct, as soon as it isn't): at once, but never sooner than
//!   `direct_try_least` after the last try began, so the other end can't
//!   keep this one pinging addresses of its choosing. The other end
//!   saying it has a socket of this end's it didn't runs the try again at
//!   once: only this end's own sockets make that. One try runs at a
//!   time: what asks for another meanwhile gets one when it is over, if it
//!   found nothing.

use super::probed::may_probe;
use super::prober::{Heard, Proof};
use super::system_networks::snapshot::Snapshot;
use std::net::SocketAddr;
use std::time::Instant;
use timing::Timing;

/// How many rounds of pings a try sends to each address.
pub(crate) const ROUNDS: u32 = 3;

/// The most addresses of the other end's that are taken from what it
/// told.
pub(crate) const MOST_TOLD: usize = 8;

/// The most addresses learned from where the other end's pings came
/// from: the address its network gives it toward this end, which it
/// can't know to tell.
pub(crate) const MOST_LEARNED: usize = 4;

/// The most addresses kept as never having answered.
const MOST_SILENT: usize = 32;

pub(crate) struct Going {
    timing: Timing,
    told: Vec<SocketAddr>,
    learned: Vec<SocketAddr>,
    /// Addresses a try pinged that never answered.
    silent: Vec<SocketAddr>,
    /// What the try under way has pinged.
    tried: Vec<SocketAddr>,
    state: State,
    /// A try was asked for while one ran, or while direct.
    again: bool,
    /// When the last try began.
    last_try: Option<Instant>,
    /// Where the relay this connection came through is, if it is named by
    /// an address ([`may_probe`]).
    relay: Option<std::net::IpAddr>,
    /// When the last direct path it left was last heard, until another
    /// is taken: what a resume after a failed move back counts from.
    left_path_heard: Option<Instant>,
    /// On the first connection: the process's networks it is on ([`first`]).
    first_networks: Option<std::sync::Arc<Snapshot>>,
}

/// `OnFirst`: on the connection it was dialed straight on ([`first`]),
/// looked at next at `next_look`.
#[derive(Clone, Copy, Debug)]
enum State {
    OnFirst { next_look: Instant },
    Relayed { next: Instant, why: Next },
    Trying { started: Instant, rounds: u32 },
    Direct(DirectPath),
}

/// Why the next try through the relay is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// The retry, every `direct_retry`: every address is tried again.
    Retry,
    /// A change asked for one sooner than `direct_try_least` allowed.
    Asked,
}

/// A direct path the connection goes by.
#[derive(Clone, Copy, Debug)]
struct DirectPath {
    /// What found it: where it goes, where its pong landed, its ping's ids.
    proof: Proof,
    /// When its last pong came back.
    heard: Instant,
    next_ping: Instant,
    /// This end's own addresses changed while on it: losing it says
    /// nothing of where this end is now, from where it is tried again
    /// (its keepalives stay on it).
    moved: bool,
}

impl Going {
    /// A connection through a relay, which tries as soon as it has an
    /// address of the other end's to try.
    pub(crate) fn new(timing: Timing, now: Instant) -> Going {
        Going {
            timing,
            told: Vec::new(),
            learned: Vec::new(),
            silent: Vec::new(),
            tried: Vec::new(),
            state: State::Relayed { next: now + timing.retry, why: Next::Retry },
            again: false,
            last_try: None,
            relay: None,
            left_path_heard: None,
            first_networks: None,
        }
    }

    /// As [`Going::new`], for a connection whose relay is at `relay`
    /// ([`may_probe`]).
    pub(crate) fn through(timing: Timing, now: Instant, relay: Option<std::net::IpAddr>) -> Going {
        Going { relay, ..Going::new(timing, now) }
    }

    /// What to do at `now`: the addresses to ping.
    pub(crate) fn tick(&mut self, now: Instant) -> Vec<SocketAddr> {
        let mut pings = Vec::new();
        match self.state {
            State::Relayed { next, why } if now >= next => {
                if why == Next::Retry {
                    self.silent.clear();
                }
                self.start(now, &mut pings);
            }
            State::Relayed { .. } => {}
            State::OnFirst { next_look } if now >= next_look => {
                self.state = State::OnFirst { next_look: now + self.timing.keepalive };
            }
            State::OnFirst { .. } => {}
            State::Trying { started, rounds } => self.try_on(started, rounds, now, &mut pings),
            State::Direct(path) => self.keep(path, now, &mut pings),
        }
        pings
    }

    /// Where it goes straight to now, if anywhere.
    pub(crate) fn direct(&self) -> Option<SocketAddr> {
        self.path().map(|proof| proof.from)
    }

    /// When the direct path it left last was last heard, while it has
    /// taken none since.
    pub(crate) fn left_path_heard(&self) -> Option<Instant> {
        self.left_path_heard.filter(|_| self.path().is_none())
    }

    /// What found the direct path it goes by now, if any.
    pub(crate) fn path(&self) -> Option<Proof> {
        match self.state {
            State::Direct(path) => Some(path.proof),
            State::OnFirst { .. } | State::Relayed { .. } | State::Trying { .. } => None,
        }
    }

    /// When the next tick has something to do.
    pub(crate) fn next(&self) -> Instant {
        let timing = self.timing;
        match self.state {
            State::OnFirst { next_look } => next_look,
            State::Relayed { next, .. } => next,
            State::Trying { started, rounds } if rounds < ROUNDS => started + timing.probe_every * rounds,
            State::Trying { started, .. } => started + timing.quiet,
            State::Direct(path) => path.next_ping.min(path.heard + timing.quiet),
        }
    }

    /// The other end told its addresses (all of them, as of now): the
    /// addresses to ping.
    pub(crate) fn told(&mut self, addresses: &[SocketAddr], now: Instant) -> Vec<SocketAddr> {
        let reached = self.direct();
        let probed = |a: &SocketAddr| Some(*a) == reached || may_probe(*a, self.relay);
        let told: Vec<SocketAddr> = addresses.iter().copied().filter(probed).take(MOST_TOLD).collect();
        if told == self.told {
            return Vec::new();
        }
        // One it tells again after a list without it is one it has again
        // (its link came back): that it didn't answer before says nothing
        // of it now.
        self.silent.retain(|silent| !told.contains(silent) || self.told.contains(silent));
        self.told = told;
        self.try_soon(now)
    }

    /// This end's own addresses changed: every address of the other end's
    /// may answer now. The addresses to ping.
    pub(crate) fn own_changed(&mut self, now: Instant) -> Vec<SocketAddr> {
        self.silent.clear();
        if let State::Direct(path) = self.state {
            self.state = State::Direct(DirectPath { moved: true, ..path });
        }
        self.try_soon(now)
    }

    /// The other end says it has a socket of this end's it didn't, so
    /// pings may go from there now: through the relay, the try runs again
    /// at once, every address anew, not `direct_try_least` after the
    /// last, by when a socket bound on demand for it may have closed
    /// unused. Only this end's own sockets make it, never the other end.
    /// The addresses to ping.
    pub(crate) fn acknowledged(&mut self, now: Instant) -> Vec<SocketAddr> {
        if matches!(self.state, State::Direct(_) | State::OnFirst { .. }) {
            return self.own_changed(now);
        }
        self.silent.clear();
        let mut pings = Vec::new();
        self.start(now, &mut pings);
        pings
    }

    /// What the connection sent straight to the other end has gone
    /// unacknowledged for the quiet time: the path passes probes and not
    /// the connection. The addresses to ping.
    pub(crate) fn unanswered(&mut self, now: Instant) -> Vec<SocketAddr> {
        let mut pings = Vec::new();
        if let State::Direct(path) = self.state {
            self.lost(path, now, &mut pings);
        }
        pings
    }

    /// A probe proved `heard` at `now`: the addresses to ping.
    pub(crate) fn heard(&mut self, heard: Heard, now: Instant) -> Vec<SocketAddr> {
        match heard {
            Heard::Ponged(proof) => {
                self.ponged(proof, now);
                Vec::new()
            }
            Heard::Pinged(from) => self.pinged(from, now),
        }
    }

    /// A pong proved `proof`: it keeps the path if it landed where its own did.
    fn ponged(&mut self, proof: Proof, now: Instant) {
        match self.state {
            State::Direct(path) if path.proof.from == proof.from && path.proof.landed == proof.landed => {
                self.state = State::Direct(DirectPath { heard: now, ..path })
            }
            // Another path, or the same address to another socket or
            // address of this end's, answers too: the one taken stays. On
            // the first connection, nothing was pinged to answer.
            State::Direct(_) | State::OnFirst { .. } => {}
            State::Relayed { .. } | State::Trying { .. } => {
                self.again = false;
                self.silent.retain(|silent| *silent != proof.from);
                let next_ping = now + self.timing.keepalive;
                self.state = State::Direct(DirectPath { proof, heard: now, next_ping, moved: false });
            }
        }
    }

    /// A ping from an address not known for the other end makes it one,
    /// and one from an address that never answered may answer now: either
    /// is tried, the other end trying this one from there.
    fn pinged(&mut self, from: SocketAddr, now: Instant) -> Vec<SocketAddr> {
        if !may_probe(from, self.relay) {
            return Vec::new();
        }
        let unknown = !self.told.contains(&from) && !self.learned.contains(&from);
        let was_silent = self.silent.contains(&from);
        self.silent.retain(|silent| *silent != from);
        if unknown {
            if self.learned.len() >= MOST_LEARNED {
                self.learned.remove(0);
            }
            self.learned.push(from);
        }
        if unknown || was_silent { self.try_soon(now) } else { Vec::new() }
    }

    /// A try now, or once `direct_try_least` has passed since the last.
    fn try_soon(&mut self, now: Instant) -> Vec<SocketAddr> {
        let mut pings = Vec::new();
        match self.state {
            State::Relayed { next, .. } => match self.last_try.map(|last| last + self.timing.try_least) {
                Some(allowed) if now < allowed => {
                    self.state = State::Relayed { next: allowed.min(next), why: Next::Asked }
                }
                _ => self.start(now, &mut pings),
            },
            State::Trying { .. } | State::Direct(_) | State::OnFirst { .. } => self.again = true,
        }
        pings
    }

    fn start(&mut self, now: Instant, pings: &mut Vec<SocketAddr>) {
        self.again = false;
        if self.addresses().next().is_none() {
            self.state = State::Relayed { next: now + self.timing.retry, why: Next::Retry };
            return;
        }
        self.last_try = Some(now);
        self.tried.clear();
        self.state = State::Trying { started: now, rounds: 0 };
        self.try_on(now, 0, now, pings);
    }

    fn try_on(&mut self, started: Instant, rounds: u32, now: Instant, pings: &mut Vec<SocketAddr>) {
        if now >= started + self.timing.quiet {
            let tried = std::mem::take(&mut self.tried);
            tried.into_iter().for_each(|address| self.silence(address));
            return self.through_the_relay(now, pings);
        }
        if rounds < ROUNDS && now >= started + self.timing.probe_every * rounds {
            let addresses: Vec<SocketAddr> = self.addresses().collect();
            for address in &addresses {
                if !self.tried.contains(address) {
                    self.tried.push(*address);
                }
            }
            pings.extend(addresses);
            self.state = State::Trying { started, rounds: rounds + 1 };
        }
    }

    fn keep(&mut self, path: DirectPath, now: Instant, pings: &mut Vec<SocketAddr>) {
        if now >= path.heard + self.timing.quiet {
            return self.lost(path, now, pings);
        }
        if now >= path.next_ping {
            pings.push(path.proof.from);
            self.state = State::Direct(DirectPath { next_ping: now + self.timing.keepalive, ..path });
        }
    }

    /// The direct path `path` failed: no try takes it again before the
    /// retry, unless this end moved while on it.
    fn lost(&mut self, path: DirectPath, now: Instant, pings: &mut Vec<SocketAddr>) {
        self.left_path_heard = Some(path.heard);
        if !path.moved {
            self.silence(path.proof.from);
        }
        self.through_the_relay(now, pings);
    }

    fn silence(&mut self, address: SocketAddr) {
        if self.silent.contains(&address) {
            return;
        }
        if self.silent.len() >= MOST_SILENT {
            self.silent.remove(0);
        }
        self.silent.push(address);
    }

    /// Through the relay, until the next try: as soon as allowed if one
    /// was asked for meanwhile.
    fn through_the_relay(&mut self, now: Instant, pings: &mut Vec<SocketAddr>) {
        self.state = State::Relayed { next: now + self.timing.retry, why: Next::Retry };
        if std::mem::take(&mut self.again) {
            pings.extend(self.try_soon(now));
        }
    }

    /// Every address there is for the other end that may answer, each
    /// once.
    fn addresses(&self) -> impl Iterator<Item = SocketAddr> + '_ {
        let learned = self.learned.iter().filter(|a| !self.told.contains(a));
        self.told.iter().chain(learned).copied().filter(|a| !self.silent.contains(a))
    }
}

mod first;
#[cfg(test)]
mod tests;
pub(super) mod timing;
