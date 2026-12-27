//! A listener's places for the connections it keeps open:
//! one for each, counted against its key and the machine's total until
//! it is dropped (a forward connection as one on the client protocol). `yori-pair` has places of its own, which any key may
//! take, so strangers never take one a trusted key needs. So has
//! `yori-majors`, counted by address too, since any key may ask for it
//! and its key proves nothing: strangers asking never take pairing's.
//!
//! A `yori-move` connection, which may take another connection's place on
//! another path, has places of its own
//! too: it inherits the place of the connection it takes over, so a key
//! with every place taken still moves, and its own place is given up
//! then. One that never takes over keeps its place until it closes.

use super::{
    Alpn, CONNECTIONS, Counts, MAJORS_CONNECTIONS, MAJORS_PER_ADDRESS, MIC_CONNECTIONS, MIC_PER_KEY, PAIR_CONNECTIONS,
    PER_KEY, Source,
};
use crate::key::PublicKey;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The most `yori-move` connections waiting to take another's place at
/// once: as many as there may be connections to move, for one key and
/// in all.
const MOVES_PER_KEY: usize = PER_KEY;
const MOVES: usize = CONNECTIONS;

/// An open connection's place, counted until it is dropped.
pub(super) struct Slot {
    counts: Arc<Mutex<Counts>>,
    pool: Pool,
}

/// Which places a connection takes, and what it is counted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Pair,
    Key(PublicKey),
    Move(PublicKey),
    Mic(PublicKey),
    Majors(Source),
}

impl Slot {
    /// A place for a connection of `peer`, from `from`, on `alpn` among
    /// `counts`, or why there is none.
    pub(super) fn take(counts: &Arc<Mutex<Counts>>, peer: PublicKey, from: Source, alpn: Alpn) -> Result<Slot, String> {
        let pool = Pool::of(alpn, peer, from);
        pool.take_from(&mut counts.lock().unwrap())?;
        Ok(Slot { counts: counts.clone(), pool })
    }
}

impl Pool {
    /// The pool a connection on `alpn` takes its place in, from `peer` at
    /// `from`.
    fn of(alpn: Alpn, peer: PublicKey, from: Source) -> Pool {
        match alpn {
            Alpn::Pair(_) => Pool::Pair,
            Alpn::Yori(_) | Alpn::Forward(_) => Pool::Key(peer),
            Alpn::Move(_) => Pool::Move(peer),
            Alpn::Mic(_) => Pool::Mic(peer),
            Alpn::Majors => Pool::Majors(from),
        }
    }

    /// One more connection of this pool in `c`, or why there is no room.
    fn take_from(self, c: &mut Counts) -> Result<(), String> {
        match self {
            Pool::Pair if c.pair_connections >= PAIR_CONNECTIONS => {
                Err(format!("this machine already has {PAIR_CONNECTIONS} pairing connections open"))
            }
            Pool::Pair => {
                c.pair_connections += 1;
                Ok(())
            }
            Pool::Key(key) => take(&mut c.connections, mine(&mut c.by_key, key), CONNECTIONS, PER_KEY, "", "your key"),
            Pool::Move(key) => {
                take(&mut c.moves, mine(&mut c.moves_by_key, key), MOVES, MOVES_PER_KEY, "moving ", "your key")
            }
            Pool::Mic(key) => take(
                &mut c.mic_connections,
                mine(&mut c.mic_by_key, key),
                MIC_CONNECTIONS,
                MIC_PER_KEY,
                "mic ",
                "your key",
            ),
            Pool::Majors(from) => {
                let mine = mine(&mut c.majors_by_address, from);
                take(&mut c.majors, mine, MAJORS_CONNECTIONS, MAJORS_PER_ADDRESS, "yori-majors ", "your address")
            }
        }
    }
}

/// What `by` counts of `whose`.
fn mine<K: Ord>(by: &mut BTreeMap<K, usize>, whose: K) -> &mut usize {
    by.entry(whose).or_insert(0)
}

/// One more of `all`, at most `most`, and of `mine`, at most `each`:
/// or why not, `what` saying of which and `whose` whose `mine` are.
fn take(all: &mut usize, mine: &mut usize, most: usize, each: usize, what: &str, whose: &str) -> Result<(), String> {
    if *all >= most {
        return Err(format!("this machine already has {most} {what}connections open"));
    }
    if *mine >= each {
        return Err(format!("this machine already has {each} {what}connections open with {whose}"));
    }
    *all += 1;
    *mine += 1;
    Ok(())
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap();
        let c = &mut *c;
        match self.pool {
            Pool::Pair => c.pair_connections -= 1,
            Pool::Key(key) => give_back(&mut c.connections, &mut c.by_key, key),
            Pool::Move(key) => give_back(&mut c.moves, &mut c.moves_by_key, key),
            Pool::Mic(key) => give_back(&mut c.mic_connections, &mut c.mic_by_key, key),
            Pool::Majors(from) => give_back(&mut c.majors, &mut c.majors_by_address, from),
        }
    }
}

/// One fewer of `all`, and of `whose` in `by`.
fn give_back<K: Ord>(all: &mut usize, by: &mut BTreeMap<K, usize>, whose: K) {
    *all -= 1;
    if let Some(n) = by.get_mut(&whose) {
        *n -= 1;
        if *n == 0 {
            by.remove(&whose);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::DeviceKey;
    use std::net::{IpAddr, Ipv4Addr};
    use yori_proto::major::Major;

    fn from(n: u8) -> Source {
        Source::Direct(IpAddr::V4(Ipv4Addr::new(192, 0, 2, n)))
    }

    #[test]
    fn yori_majors_has_places_of_its_own_bounded_by_address_and_never_takes_pairings() {
        let counts = Arc::new(Mutex::new(Counts::default()));
        let stranger = DeviceKey::generate().unwrap().public();
        let take = |n: u8, alpn: Alpn| Slot::take(&counts, stranger, from(n), alpn);
        let one_address: Vec<_> = (0..MAJORS_PER_ADDRESS).map(|_| take(1, Alpn::Majors).unwrap()).collect();
        let refused = take(1, Alpn::Majors).err().unwrap();
        assert_eq!(
            refused,
            format!("this machine already has {MAJORS_PER_ADDRESS} yori-majors connections open with your address")
        );
        let others: Vec<_> =
            (2..).take(MAJORS_CONNECTIONS - MAJORS_PER_ADDRESS).map(|n| take(n, Alpn::Majors).unwrap()).collect();
        assert!(take(200, Alpn::Majors).is_err(), "past the most in all");
        let pairings: Vec<_> = (0..PAIR_CONNECTIONS).map(|_| take(1, Alpn::Pair(Major::One)).unwrap()).collect();
        drop(one_address);
        assert!(take(1, Alpn::Majors).is_ok(), "given back once dropped");
        drop((others, pairings));
    }
}
