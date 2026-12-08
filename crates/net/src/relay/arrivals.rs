//! The dials that arrived at a listener through its relay: each has a stable
//! address quinn knows it by, and the address the relay said its dialer came
//! from, which the listener's limits count.
//!
//! A dial costs its dialer nothing, so the ones kept are bounded three
//! ways: [`MAX_ARRIVED`] in all, [`MAX_FROM_ONE`] from one address as the
//! relay says it, and none that has gone quiet ([`Quiet`]): a dial that
//! brings no packet has no handshake and no connection on it, and makes
//! way for one that does.

use super::DialId;
use super::stable::Stables;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// The most dials a listener keeps at once: more than every handshake
/// and connection it takes at once ([`crate::quic::HANDSHAKES`],
/// [`crate::quic::CONNECTIONS`], [`crate::quic::PAIR_CONNECTIONS`]).
pub(crate) const MAX_ARRIVED: usize = 256;

/// The most dials kept from one address, as the relay says it: what a
/// relay with limits lets one address have connections to it.
pub(crate) const MAX_FROM_ONE: usize = 16;

/// How long a dial may bring nothing before it is taken to be unused.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Quiet {
    /// One that never brought a packet: a handshake's time.
    pub unheard: Duration,
    /// One that has: the idle timeout, after which every connection on
    /// it has ended.
    pub heard: Duration,
}

/// One dial that arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Arrival {
    pub dial: DialId,
    /// Where the relay said its dialer is.
    pub reported: SocketAddr,
}

/// What became of a dial the relay told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrived {
    Kept,
    /// It is here already, and stays as it was.
    Known,
    /// There are as many as are kept, in all or from its address: it is
    /// to be hung up.
    TooMany,
}

#[derive(Debug)]
struct Kept {
    stable: SocketAddr,
    reported: SocketAddr,
    /// When it arrived, until it brings a packet.
    since: Instant,
    heard: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Arrivals {
    by_dial: HashMap<DialId, Kept>,
    by_stable: HashMap<SocketAddr, DialId>,
    from: HashMap<IpAddr, usize>,
    stables: Stables,
}

impl Arrivals {
    /// A dial arrived at `now`.
    pub(crate) fn arrive(&mut self, dial: DialId, reported: SocketAddr, now: Instant) -> Arrived {
        if self.by_dial.contains_key(&dial) {
            return Arrived::Known;
        }
        let from_there = self.from.get(&reported.ip()).copied().unwrap_or(0);
        if self.by_dial.len() >= MAX_ARRIVED || from_there >= MAX_FROM_ONE {
            return Arrived::TooMany;
        }
        let stable = self.free_stable();
        self.by_dial.insert(dial, Kept { stable, reported, since: now, heard: false });
        self.by_stable.insert(stable, dial);
        self.from.insert(reported.ip(), from_there + 1);
        Arrived::Kept
    }

    /// The next stable address no dial here has: an address comes round
    /// again only after sixteen million others, and a dial may last that
    /// long.
    fn free_stable(&mut self) -> SocketAddr {
        loop {
            let stable = self.stables.next();
            if !self.by_stable.contains_key(&stable) {
                return stable;
            }
        }
    }

    /// `dial` brought a packet at `now`: the stable address it is from.
    pub(crate) fn heard(&mut self, dial: DialId, now: Instant) -> Option<SocketAddr> {
        let kept = self.by_dial.get_mut(&dial)?;
        (kept.heard, kept.since) = (true, now);
        Some(kept.stable)
    }

    /// End the dials that have been quiet too long at `now`: those ended,
    /// to be hung up.
    pub(crate) fn end_quiet(&mut self, now: Instant, quiet: Quiet) -> Vec<DialId> {
        let too_long = |kept: &Kept| {
            let allowed = if kept.heard { quiet.heard } else { quiet.unheard };
            now.saturating_duration_since(kept.since) >= allowed
        };
        let ended: Vec<DialId> =
            self.by_dial.iter().filter(|(_, kept)| too_long(kept)).map(|(dial, _)| *dial).collect();
        for dial in &ended {
            self.end(*dial);
        }
        ended
    }

    /// `dial` is over.
    pub(crate) fn end(&mut self, dial: DialId) {
        let Some(kept) = self.by_dial.remove(&dial) else { return };
        self.by_stable.remove(&kept.stable);
        if let Some(there) = self.from.get_mut(&kept.reported.ip()) {
            *there -= 1;
            if *there == 0 {
                self.from.remove(&kept.reported.ip());
            }
        }
    }

    /// The connection to the relay is over, and every dial with it.
    pub(crate) fn clear(&mut self) {
        self.by_dial.clear();
        self.by_stable.clear();
        self.from.clear();
    }

    /// The dial quinn knows as `stable`.
    pub(crate) fn at(&self, stable: SocketAddr) -> Option<Arrival> {
        let dial = *self.by_stable.get(&stable)?;
        self.by_dial.get(&dial).map(|kept| Arrival { dial, reported: kept.reported })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::stable::is_stable;

    const QUIET: Quiet = Quiet { unheard: Duration::from_secs(10), heard: Duration::from_secs(30) };

    fn reported(n: u16) -> SocketAddr {
        SocketAddr::from(([192, 0, (n >> 8) as u8, n as u8], 4000))
    }

    #[test]
    fn a_dial_has_a_stable_address_until_it_ends() {
        let (mut arrivals, now) = (Arrivals::default(), Instant::now());
        assert_eq!(arrivals.arrive(DialId(7), reported(1), now), Arrived::Kept);
        assert_eq!(arrivals.arrive(DialId(8), reported(2), now), Arrived::Kept);
        let stable = arrivals.heard(DialId(7), now).unwrap();
        assert!(is_stable(stable));
        assert_ne!(Some(stable), arrivals.heard(DialId(8), now));
        assert_eq!(arrivals.at(stable), Some(Arrival { dial: DialId(7), reported: reported(1) }));
        arrivals.end(DialId(7));
        assert_eq!((arrivals.at(stable), arrivals.heard(DialId(7), now)), (None, None));
        assert!(arrivals.heard(DialId(8), now).is_some());
    }

    #[test]
    fn a_dial_named_twice_stays_as_it_was() {
        let (mut arrivals, now) = (Arrivals::default(), Instant::now());
        assert_eq!(arrivals.arrive(DialId(1), reported(1), now), Arrived::Kept);
        let stable = arrivals.heard(DialId(1), now).unwrap();
        assert_eq!(arrivals.arrive(DialId(1), reported(9), now), Arrived::Known);
        assert_eq!(arrivals.at(stable).unwrap().reported, reported(1));
    }

    #[test]
    fn only_so_many_dials_are_kept_and_an_ended_one_makes_room() {
        let (mut arrivals, now) = (Arrivals::default(), Instant::now());
        for dial in 0..MAX_ARRIVED as u32 {
            assert_eq!(arrivals.arrive(DialId(dial), reported(dial as u16), now), Arrived::Kept);
        }
        assert_eq!(arrivals.arrive(DialId(u32::MAX), reported(9999), now), Arrived::TooMany);
        arrivals.end(DialId(0));
        assert_eq!(arrivals.arrive(DialId(u32::MAX), reported(9999), now), Arrived::Kept);
    }

    #[test]
    fn only_so_many_dials_are_kept_from_one_address_whatever_its_port() {
        let (mut arrivals, now) = (Arrivals::default(), Instant::now());
        let from_port = |port: u16| SocketAddr::new(reported(1).ip(), port);
        for dial in 0..MAX_FROM_ONE as u32 {
            assert_eq!(arrivals.arrive(DialId(dial), from_port(dial as u16 + 1), now), Arrived::Kept);
        }
        assert_eq!(arrivals.arrive(DialId(100), from_port(100), now), Arrived::TooMany);
        // Another address isn't held up by it, and an ended one makes room.
        assert_eq!(arrivals.arrive(DialId(101), reported(2), now), Arrived::Kept);
        arrivals.end(DialId(3));
        assert_eq!(arrivals.arrive(DialId(100), from_port(100), now), Arrived::Kept);
    }

    #[test]
    fn a_dial_that_brings_nothing_is_ended_and_one_in_use_is_kept() {
        let (mut arrivals, start) = (Arrivals::default(), Instant::now());
        let (unused, used) = (DialId(1), DialId(2));
        arrivals.arrive(unused, reported(1), start);
        arrivals.arrive(used, reported(2), start);
        let just_before = start + QUIET.unheard - Duration::from_millis(1);
        arrivals.heard(used, just_before);
        assert!(arrivals.end_quiet(just_before, QUIET).is_empty());

        // The one that never brought a packet goes after a handshake's
        // time, and its address's place with it.
        assert_eq!(arrivals.end_quiet(start + QUIET.unheard, QUIET), [unused]);
        assert_eq!(arrivals.heard(unused, start), None);
        // The one that did stays while packets come, and for the idle
        // timeout after the last.
        let last = just_before + QUIET.heard - Duration::from_millis(1);
        assert!(arrivals.end_quiet(last, QUIET).is_empty());
        arrivals.heard(used, last);
        assert!(arrivals.end_quiet(last + QUIET.heard - Duration::from_millis(1), QUIET).is_empty());
        assert_eq!(arrivals.end_quiet(last + QUIET.heard, QUIET), [used]);
    }

    #[test]
    fn nothing_is_left_once_the_relay_is_gone() {
        let (mut arrivals, now) = (Arrivals::default(), Instant::now());
        for dial in 0..MAX_FROM_ONE as u32 {
            arrivals.arrive(DialId(dial), reported(1), now);
        }
        let stable = arrivals.heard(DialId(1), now).unwrap();
        arrivals.clear();
        assert_eq!((arrivals.at(stable), arrivals.heard(DialId(1), now)), (None, None));
        assert_eq!(arrivals.arrive(DialId(1), reported(1), now), Arrived::Kept);
    }
}
