//! A listener's places for the connections it keeps open:
//! one for each, counted against its key and the machine's total until
//! it is dropped. `yori-pair` has places of its own, which any key may
//! take, so strangers never take one a trusted key needs.
//!
//! A `yori-move` connection, which may take another connection's place on
//! another path, has places of its own
//! too: it inherits the place of the connection it takes over, so a key
//! with every place taken still moves, and its own place is given up
//! then. One that never takes over keeps its place until it closes.

use super::{Alpn, CONNECTIONS, Counts, PAIR_CONNECTIONS, PER_KEY};
use crate::key::PublicKey;
use std::sync::{Arc, Mutex};

/// The most `yori-move` connections waiting to take another's place at
/// once: as many as there may be connections to move, for one key and
/// in all.
const MOVES_PER_KEY: usize = PER_KEY;
const MOVES: usize = CONNECTIONS;

/// An open connection's place, counted until it is dropped.
pub(super) struct Slot {
    counts: Arc<Mutex<Counts>>,
    key: PublicKey,
    pool: Pool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Pair,
    Key,
    Move,
}

impl Slot {
    /// A place for a connection of `peer` on `alpn` among `counts`, or why
    /// there is none.
    pub(super) fn take(counts: &Arc<Mutex<Counts>>, peer: PublicKey, alpn: Alpn) -> Result<Slot, String> {
        let pool = match alpn {
            Alpn::Pair => Pool::Pair,
            Alpn::Yori => Pool::Key,
            Alpn::Move => Pool::Move,
        };
        let mut c = counts.lock().unwrap();
        let c = &mut *c;
        match pool {
            Pool::Pair if c.pair_connections >= PAIR_CONNECTIONS => {
                return Err(format!("this machine already has {PAIR_CONNECTIONS} pairing connections open"));
            }
            Pool::Pair => c.pair_connections += 1,
            Pool::Key => take(&mut c.connections, c.by_key.entry(peer).or_insert(0), CONNECTIONS, PER_KEY, "")?,
            Pool::Move => take(&mut c.moves, c.moves_by_key.entry(peer).or_insert(0), MOVES, MOVES_PER_KEY, "moving ")?,
        }
        Ok(Slot { counts: counts.clone(), key: peer, pool })
    }
}

/// One more of `all`, at most `most`, and of `mine`, at most `per_key`:
/// or why not, `what` saying of which.
fn take(all: &mut usize, mine: &mut usize, most: usize, per_key: usize, what: &str) -> Result<(), String> {
    if *all >= most {
        return Err(format!("this machine already has {most} {what}connections open"));
    }
    if *mine >= per_key {
        return Err(format!("this machine already has {per_key} {what}connections open with your key"));
    }
    *all += 1;
    *mine += 1;
    Ok(())
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap();
        let c = &mut *c;
        let (all, by_key) = match self.pool {
            Pool::Pair => {
                c.pair_connections -= 1;
                return;
            }
            Pool::Key => (&mut c.connections, &mut c.by_key),
            Pool::Move => (&mut c.moves, &mut c.moves_by_key),
        };
        *all -= 1;
        if let Some(n) = by_key.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                by_key.remove(&self.key);
            }
        }
    }
}
