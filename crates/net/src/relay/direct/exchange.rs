//! Telling the other end every address of this end's: inside the encrypted
//! connection, in QUIC datagrams of the connection itself, never through the
//! relay in the clear. Only `crates/net` sends and reads them, and only on a
//! connection that came through a relay; the daemon and its clients see
//! the one stream as before.
//!
//! Datagrams may be lost, so each change of this end's addresses is
//! told again, `direct_probe_every` apart, until the other end says it
//! has them, [`SENDS`] times at most on each connection that carries the
//! session: one that dies with them on it (a direct path from an address
//! that is gone) is no reason for the other end never to hear of them. A
//! ping from an address it wasn't told is tried as well
//! ([`super::going`]), so a change it never hears of is found by its
//! probes all the same.
//!
//! Addresses are told grouped by the socket that answers there, each by its
//! number, which the probe ids of that socket go by: an end pings from a socket
//! of its own only once the other end has said it has a generation naming it,
//! and pings only the other end's sockets of its latest generation.

use super::going::MOST_TOLD;
use super::landed::SocketId;
use bytes::Bytes;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use yori_proto::major::Major;

mod m1;

/// How many times one change is told while the other end hasn't said it
/// has it.
const SENDS: u32 = 3;

/// One datagram's worth, said in the client protocol's major the
/// connection's stream began in ([`Said::encode`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// Every address of the sender's, by the socket that answers there, as
    /// of its change `generation`.
    Addresses { generation: u32, sockets: Vec<ToldSocket> },
    /// The sender has the other end's addresses of `generation`.
    Have { generation: u32 },
}

/// One socket of an end's, by its number, and the addresses it answers at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToldSocket {
    pub socket: u32,
    pub addresses: Vec<SocketAddr>,
}

impl ToldSocket {
    /// Every address of `sockets`, in order.
    pub(crate) fn addresses(sockets: &[ToldSocket]) -> Vec<SocketAddr> {
        sockets.iter().flat_map(|told| told.addresses.iter().copied()).collect()
    }
}

/// `sockets`, each address once, at most [`MOST_TOLD`] addresses and as
/// many sockets. A socket is told with no address where it has none
/// another machine could reach: its pings go by its number all the same.
fn bounded(sockets: Vec<ToldSocket>) -> Vec<ToldSocket> {
    let (mut seen, mut left) = (std::collections::HashSet::new(), MOST_TOLD);
    let mut bounded = Vec::new();
    for told in sockets.into_iter().take(MOST_TOLD) {
        let addresses: Vec<SocketAddr> =
            told.addresses.into_iter().filter(|address| seen.insert(*address)).take(left).collect();
        left -= addresses.len();
        bounded.push(ToldSocket { socket: told.socket, addresses });
    }
    bounded
}

impl Said {
    /// The datagram, in `major`: major 1's `Said`, or legacy's, as 0.1.1
    /// says it.
    pub(crate) fn encode(&self, major: Major) -> Bytes {
        match major {
            Major::Legacy => crate::legacy::relay::direct::Said::from(self.clone()).encode(),
            Major::One => m1::encode(self),
        }
    }

    /// `bytes`, in `major`, as one, if they are: anything else (one of a
    /// kind a later release added, too) is passed over, as a lost datagram
    /// is.
    pub(crate) fn decode(major: Major, bytes: &[u8]) -> Option<Said> {
        match major {
            Major::Legacy => crate::legacy::relay::direct::Said::decode(bytes).map(Said::from),
            Major::One => m1::decode(bytes),
        }
    }
}

/// This end's addresses, as told to the other.
pub(crate) struct Telling {
    generation: u32,
    sockets: Vec<ToldSocket>,
    /// The other end said it has this generation.
    had: bool,
    /// The sockets of this generation a generation the other end said it
    /// has named: those pings may go from.
    acknowledged: Vec<u32>,
    sends_left: u32,
    next_send: Instant,
    every: Duration,
}

impl Telling {
    /// `sockets`, to be told at once and every `every` after.
    pub(crate) fn new(sockets: Vec<ToldSocket>, every: Duration, now: Instant) -> Telling {
        let mut telling = Telling {
            generation: 0,
            sockets: Vec::new(),
            had: false,
            acknowledged: Vec::new(),
            sends_left: 0,
            next_send: now,
            every,
        };
        telling.change(sockets, now);
        telling
    }

    /// This end's addresses are `sockets` now: whether that is a change.
    /// A socket the generation before named and this one does too stays
    /// acknowledged if it was.
    pub(crate) fn change(&mut self, sockets: Vec<ToldSocket>, now: Instant) -> bool {
        let sockets = bounded(sockets);
        if self.generation > 0 && sockets == self.sockets {
            return false;
        }
        self.generation += 1;
        self.acknowledged.retain(|socket| sockets.iter().any(|told| told.socket == *socket));
        (self.sockets, self.had, self.sends_left, self.next_send) = (sockets, false, SENDS, now);
        true
    }

    /// The numbers of the sockets this generation names.
    pub(crate) fn sockets(&self) -> Vec<u32> {
        self.sockets.iter().map(|told| told.socket).collect()
    }

    /// Whether a ping may go from `socket`: the other end has said it has
    /// a generation naming it, which this one names too.
    pub(crate) fn acknowledged(&self, socket: SocketId) -> bool {
        self.acknowledged.contains(&socket.0)
    }

    /// Another connection carries the session from `now`: what the other
    /// end hasn't said it has is told again there.
    pub(crate) fn carried_anew(&mut self, now: Instant) {
        if !self.had {
            (self.sends_left, self.next_send) = (SENDS, now);
        }
    }

    /// The other end said it has `generation`: whether that acknowledged a
    /// socket that wasn't.
    pub(crate) fn had(&mut self, generation: u32) -> bool {
        if generation != self.generation {
            return false;
        }
        self.had = true;
        let fresh: Vec<u32> = self.sockets().into_iter().filter(|socket| !self.acknowledged.contains(socket)).collect();
        self.acknowledged.extend(&fresh);
        !fresh.is_empty()
    }

    /// What to send at `now`, if anything.
    pub(crate) fn tick(&mut self, now: Instant) -> Option<Said> {
        if now < self.next_send || self.had || self.sends_left == 0 {
            return None;
        }
        self.sends_left -= 1;
        self.next_send = now + self.every;
        Some(Said::Addresses { generation: self.generation, sockets: self.sockets.clone() })
    }

    /// When the next send is due, while one is.
    pub(crate) fn next(&self) -> Option<Instant> {
        (!self.had && self.sends_left > 0).then_some(self.next_send)
    }
}

/// The newest change of the other end's that was heard.
#[derive(Debug, Default)]
pub(crate) struct NewestHeard(Option<u32>);

impl NewestHeard {
    /// Whether `generation` is newer than any heard: one that arrives
    /// after a later one is stale.
    pub(crate) fn newer(&mut self, generation: u32) -> bool {
        if self.0.is_some_and(|heard| heard >= generation) {
            return false;
        }
        self.0 = Some(generation);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: Duration = Duration::from_millis(250);

    fn at(n: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, n], 4710))
    }

    /// One socket, numbered `socket`, answering at each of `ns`.
    fn told(socket: u32, ns: &[u8]) -> ToldSocket {
        ToldSocket { socket, addresses: ns.iter().map(|n| at(*n)).collect() }
    }

    #[test]
    fn a_change_is_told_a_few_times_until_the_other_end_has_it() {
        let start = Instant::now();
        let mut telling = Telling::new(vec![told(1, &[1])], EVERY, start);
        let first = Said::Addresses { generation: 1, sockets: vec![told(1, &[1])] };
        assert_eq!(telling.tick(start), Some(first.clone()));
        assert_eq!(telling.tick(start), None, "not again before its time");
        assert_eq!(telling.next(), Some(start + EVERY));
        assert_eq!(telling.tick(start + EVERY), Some(first.clone()));
        assert_eq!(telling.tick(start + EVERY * 2), Some(first));
        assert_eq!((telling.tick(start + EVERY * 3), telling.next()), (None, None), "told SENDS times at most");

        // A change: told again, until the other end says it has it.
        assert!(!telling.change(vec![told(1, &[1])], start), "the same addresses are no change");
        assert!(telling.change(vec![told(1, &[1, 2])], start + EVERY * 4));
        assert!(matches!(telling.tick(start + EVERY * 4), Some(Said::Addresses { generation: 2, .. })));
        telling.had(1);
        assert!(telling.next().is_some(), "having an older change isn't having this one");
        telling.had(2);
        assert_eq!((telling.tick(start + EVERY * 5), telling.next()), (None, None));
    }

    #[test]
    fn a_change_not_had_is_told_again_on_the_connection_that_carries_it_next() {
        let start = Instant::now();
        let mut telling = Telling::new(vec![told(1, &[1])], EVERY, start);
        for n in 0..SENDS {
            assert!(telling.tick(start + EVERY * n).is_some());
        }
        assert_eq!(telling.next(), None, "told as often as it is on one connection");
        let moved = start + EVERY * 10;
        telling.carried_anew(moved);
        assert_eq!(telling.tick(moved), Some(Said::Addresses { generation: 1, sockets: vec![told(1, &[1])] }));
        // Once had, a new connection tells nothing again.
        telling.had(1);
        telling.carried_anew(moved + EVERY);
        assert_eq!((telling.tick(moved + EVERY), telling.next()), (None, None));
    }

    #[test]
    fn no_ping_goes_from_a_socket_before_the_other_end_has_a_generation_naming_it() {
        let start = Instant::now();
        let mut telling = Telling::new(vec![told(7, &[1])], EVERY, start);
        assert!(!telling.acknowledged(SocketId(7)), "before Have");
        assert!(!telling.had(2), "a generation not told");
        assert!(telling.had(1) && telling.acknowledged(SocketId(7)));
        // A socket bound since waits for the generation naming it; one
        // named by both stays acknowledged, and one gone is no longer.
        telling.change(vec![told(7, &[1]), told(9, &[2])], start);
        assert!(telling.acknowledged(SocketId(7)) && !telling.acknowledged(SocketId(9)));
        assert!(telling.had(2), "a socket newly acknowledged");
        assert!(telling.acknowledged(SocketId(9)));
        telling.change(vec![told(9, &[2])], start);
        assert!(!telling.acknowledged(SocketId(7)));
        assert!(!telling.had(2), "a stale generation");
    }

    #[test]
    fn only_so_many_addresses_and_sockets_are_told_and_what_is_told_reads_back() {
        let start = Instant::now();
        let many: Vec<ToldSocket> = (1..=20).map(|n| told(u32::from(n), &[n])).collect();
        let mut telling = Telling::new(many, EVERY, start);
        let said = telling.tick(start).unwrap();
        let Said::Addresses { sockets, .. } = &said else { panic!("{said:?}") };
        assert_eq!(sockets.len(), MOST_TOLD);
        assert_eq!(ToldSocket::addresses(sockets).len(), MOST_TOLD);
        for major in [Major::Legacy, Major::One] {
            assert_eq!(Said::decode(major, &said.encode(major)).as_ref(), Some(&said), "{major:?}");
            assert_eq!(Said::decode(major, b"\xff\xff"), None, "{major:?}");
        }
        let one_socket = Telling::new(vec![told(0, &(1..=20).collect::<Vec<u8>>())], EVERY, start);
        assert_eq!(ToldSocket::addresses(&one_socket.sockets).len(), MOST_TOLD, "a listener's one socket");
    }

    #[test]
    fn a_change_heard_after_a_later_one_is_stale() {
        let mut heard = NewestHeard::default();
        assert!(heard.newer(2));
        assert!(!heard.newer(1) && !heard.newer(2));
        assert!(heard.newer(3));
    }
}
