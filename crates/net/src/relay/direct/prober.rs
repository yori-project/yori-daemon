//! One connection's probes, where its socket hears them:
//! the pings it sent and is waiting to hear answered, the other end's
//! pings it answered, and the keys both are checked with. What a probe
//! proves goes to the connection's upkeep ([`super::upkeep`]), which
//! decides what to do about it.
//!
//! A ping counts once: its tag is the other end's, and its challenge
//! hasn't been answered ([`Answered`]); and only so many are answered a
//! second ([`PONGS_PER_SECOND`]). A pong counts once: its tag is the other
//! end's, it carries the challenge of a ping of this end's sent within the
//! quiet time, it came from the address that ping went to, and it landed
//! on the socket that ping left from, and on the address it was sent from
//! where that socket is bound to every address (a listener's, whose probes
//! are pinned to where the system sends each from). Nothing else counts,
//! so an address
//! nobody at the other end answers from, with what was sent there, can
//! never become a path. Its ids are those of each pair of a socket of the
//! other end's latest generation and one of this end's, both ways, and
//! its direct path's.

use super::exchange::ToldSocket;
use super::landed::{Landed, SocketId};
use super::probe::{Challenge, End, Exported, IdKey, Kind, Probe, ProbeId, ProbeKey, SIZE, Way};
use super::replay::Answered;
use crate::relay::stable::canonical;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// The most pings kept waiting for their pongs: more than a try sends.
const WAITING: usize = 64;

/// The most pongs one connection sends in a second: more than the other
/// end's tries and keepalives ask for, so a ping replayed or made by the
/// other end itself can't make this end a firehose at an address.
const PONGS_PER_SECOND: u32 = 32;

/// The most addresses remembered of where the other end's pings came
/// from, each with the socket they named: more than a try learns.
const LEARNED: usize = 16;

/// What a probe proved, for the connection's upkeep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// The other end pinged this one from this address.
    Pinged(SocketAddr),
    /// The other end got a ping this end sent, and its answer came back
    /// from where the ping went: it reaches the other end, and back.
    Ponged(Proof),
}

/// What a pong proved: a path from the
/// socket it landed on, which its ping left from, to where it came from,
/// at the other end's socket numbered `theirs`, which the path's
/// keepalives go to by that pair's ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Proof {
    pub from: SocketAddr,
    pub landed: Landed,
    pub theirs: u32,
}

/// What a probe that counts asks of its socket: the pong to send back,
/// for a ping, and what to tell the upkeep ([`Prober::tell`]) once the
/// socket has noted where it was heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub heard: Heard,
    pub pong: Option<[u8; SIZE]>,
}

pub(crate) struct Prober {
    key: ProbeKey,
    ids: IdKey,
    /// This end.
    end: End,
    /// How long a pong counts after its ping.
    quiet: Duration,
    state: Mutex<State>,
    heard: mpsc::Sender<Heard>,
}

struct State {
    /// This end's sockets, as its latest generation told them.
    ours: Vec<u32>,
    /// The other end's sockets, as its latest generation told them.
    theirs: Vec<ToldSocket>,
    /// Where the other end's pings came from lately, and the socket each
    /// named: where a ping to an address it didn't tell goes.
    learned: VecDeque<(SocketAddr, u32)>,
    /// The direct path the connection is on now, while it is on one: its
    /// pair's ids are taken whatever either end tells meanwhile.
    on_path: Option<OnPath>,
    /// Each way its probes may go, with its id, as the sockets and the path
    /// last left them.
    ways: Vec<(ProbeId, Way)>,
    waiting: VecDeque<Waiting>,
    answered: Answered,
    pongs: Pongs,
}

/// A direct path: where it goes, the other end's socket there, and this
/// end's socket it goes out of.
#[derive(Clone, Copy, PartialEq, Eq)]
struct OnPath {
    to: SocketAddr,
    theirs: u32,
    ours: SocketId,
}

struct Waiting {
    challenge: Challenge,
    to: SocketAddr,
    at: Instant,
    /// The socket it left from, and the local address it was sent from
    /// where that socket pinned one (a listener's, bound to every
    /// address); and the other end's socket it went to.
    from: Landed,
    theirs: u32,
}

/// The pongs sent in the second that started at `since`.
struct Pongs {
    since: Instant,
    sent: u32,
}

impl Prober {
    /// A connection's prober, as `end`, a pong counting only within `quiet`
    /// of its ping.
    pub(crate) fn new(exported: Exported, end: End, heard: mpsc::Sender<Heard>, quiet: Duration) -> Prober {
        let state = State {
            ours: Vec::new(),
            theirs: Vec::new(),
            learned: VecDeque::new(),
            on_path: None,
            ways: Vec::new(),
            waiting: VecDeque::new(),
            answered: Answered::default(),
            pongs: Pongs { since: Instant::now(), sent: 0 },
        };
        let Exported { key, ids } = exported;
        Prober { key, ids, end, quiet, state: Mutex::new(state), heard }
    }

    /// The ids its probes may come by: for each pair of a socket of the
    /// other end's latest generation and one of this end's, both ways
    /// (pings from there, and pongs to pings from here), and its direct
    /// path's.
    pub(crate) fn ids(&self) -> Vec<ProbeId> {
        self.state.lock().unwrap().ways.iter().map(|(id, _)| *id).collect()
    }

    /// Each way a probe of this connection may go now, each once, with its
    /// id.
    fn ways(&self, state: &State) -> Vec<(ProbeId, Way)> {
        let (us, them) = (self.end, self.end.other());
        let mut pairs: Vec<(u32, u32)> =
            state.theirs.iter().flat_map(|told| state.ours.iter().map(move |ours| (*ours, told.socket))).collect();
        pairs.extend(state.on_path.map(|path| (path.ours.0, path.theirs)));
        let mut ways = Vec::new();
        for (ours, theirs) in pairs {
            for way in [
                Way { from: us, sending: ours, receiving: theirs },
                Way { from: them, sending: theirs, receiving: ours },
            ] {
                if !ways.contains(&way) {
                    ways.push(way);
                }
            }
        }
        ways.into_iter().map(|way| (self.ids.id(way), way)).collect()
    }

    /// This end's sockets are `ours` and the other end's `theirs`, as each
    /// end's latest generation told them.
    pub(crate) fn sockets(&self, ours: Vec<u32>, theirs: Vec<ToldSocket>) {
        let mut state = self.state.lock().unwrap();
        (state.ours, state.theirs) = (ours, theirs);
        state.ways = self.ways(&state);
    }

    /// The connection is on the direct path `proof` found: whether the ids
    /// its probes may come by changed.
    pub(crate) fn goes_direct(&self, proof: &Proof) -> bool {
        let path = OnPath { to: proof.from, theirs: proof.theirs, ours: proof.landed.socket };
        self.on_path(Some(path))
    }

    /// The connection is on no direct path: whether the ids its probes may
    /// come by changed.
    pub(crate) fn leaves_path(&self) -> bool {
        self.on_path(None)
    }

    fn on_path(&self, path: Option<OnPath>) -> bool {
        let mut state = self.state.lock().unwrap();
        state.on_path = path;
        let ways = self.ways(&state);
        let changed = ways != state.ways;
        state.ways = ways;
        changed
    }

    /// A ping to send to `to` now out of this end's socket and from the
    /// local address `from` says (its address only where the socket pins
    /// one), to the other end's socket there: the one its latest
    /// generation told at `to`, or the one a ping from `to` named. `None`:
    /// no socket of the other end's latest generation is known there.
    pub(crate) fn ping(&self, to: SocketAddr, from: Landed, now: Instant) -> Option<[u8; SIZE]> {
        let to = canonical(to);
        let theirs = {
            let state = self.state.lock().unwrap();
            let told = state.theirs.iter().find(|told| told.addresses.iter().any(|address| canonical(*address) == to));
            let learned = || state.learned.iter().find(|(at, _)| *at == to).map(|(_, socket)| *socket);
            let socket = told.map(|told| told.socket).or_else(learned)?;
            state.theirs.iter().any(|told| told.socket == socket).then_some(socket)?
        };
        Some(self.ping_by(to, from, theirs, now))
    }

    /// A keepalive of the direct path `proof` found, now: a ping by that
    /// pair of sockets' ids, from where the path's pong landed.
    pub(crate) fn keepalive(&self, proof: &Proof, now: Instant) -> [u8; SIZE] {
        self.ping_by(proof.from, proof.landed, proof.theirs, now)
    }

    fn ping_by(&self, to: SocketAddr, from: Landed, theirs: u32, now: Instant) -> [u8; SIZE] {
        let challenge = Challenge::new();
        let mut state = self.state.lock().unwrap();
        if state.waiting.len() >= WAITING {
            state.waiting.pop_front();
        }
        state.waiting.push_back(Waiting { challenge, to: canonical(to), at: now, from, theirs });
        let way = Way { from: self.end, sending: from.socket.0, receiving: theirs };
        self.key.make(Kind::Ping, self.ids.id(way), challenge, self.end)
    }

    /// `probe`, for this connection, came from `from` at `now`, and landed
    /// as `landed`: a ping counts only on the socket its id names, and a
    /// pong only on the socket its ping left from, within the quiet time.
    /// What to answer and tell, for a probe that counts.
    pub(crate) fn hear(&self, probe: &Probe, from: SocketAddr, landed: Landed, now: Instant) -> Option<Answer> {
        let from = canonical(from);
        if !self.key.made(probe, self.end.other()) {
            return None;
        }
        match probe.kind {
            Kind::Ping => self.pinged(probe, from, landed, now),
            Kind::Pong => {
                let theirs = self.ponged(probe.challenge, from, landed, now)?;
                Some(Answer { heard: Heard::Ponged(Proof { from, landed, theirs }), pong: None })
            }
        }
    }

    fn pinged(&self, probe: &Probe, from: SocketAddr, landed: Landed, now: Instant) -> Option<Answer> {
        let them = self.end.other();
        let mut state = self.state.lock().unwrap();
        let (_, way) = *state.ways.iter().find(|(id, way)| way.from == them && *id == probe.id)?;
        if way.receiving != landed.socket.0 {
            return None;
        }
        if !state.answered.first(probe.challenge) || !state.pongs.take(now) {
            return None;
        }
        state.learned.retain(|(at, _)| *at != from);
        if state.learned.len() >= LEARNED {
            state.learned.pop_front();
        }
        state.learned.push_back((from, way.sending));
        drop(state);
        let pong = self.key.make(Kind::Pong, probe.id, probe.challenge, self.end);
        Some(Answer { heard: Heard::Pinged(from), pong: Some(pong) })
    }

    /// The other end's socket the ping this pong answers went to, if one
    /// sent to `from` out of the socket it `landed` on within the quiet
    /// time of `now` has that challenge.
    fn ponged(&self, challenge: Challenge, from: SocketAddr, landed: Landed, now: Instant) -> Option<u32> {
        let mut state = self.state.lock().unwrap();
        state.waiting.retain(|waiting| now.saturating_duration_since(waiting.at) < self.quiet);
        let answers = |waiting: &Waiting| {
            let on_its_socket = waiting.from.socket == landed.socket;
            let on_its_address = waiting.from.on.is_none_or(|sent| landed.on == Some(sent));
            waiting.challenge == challenge && waiting.to == from && on_its_socket && on_its_address
        };
        let at = state.waiting.iter().position(answers)?;
        state.waiting.remove(at).map(|waiting| waiting.theirs)
    }

    /// Dropped when the upkeep is that far behind: it hears the next.
    /// Tell the upkeep what a probe proved.
    pub(crate) fn tell(&self, heard: Heard) {
        let _ = self.heard.try_send(heard);
    }
}

impl Pongs {
    /// Whether another pong may go at `now`.
    fn take(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.since) >= Duration::from_secs(1) {
            (self.since, self.sent) = (now, 0);
        }
        if self.sent >= PONGS_PER_SECOND {
            return false;
        }
        self.sent += 1;
        true
    }
}

#[cfg(test)]
mod tests;
