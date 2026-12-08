//! The connection to the relay a socket carries, as its pair filter
//! ([`super`]) keeps it: its pair held whatever the room and evaluated at
//! every look, cut at once over TCP at the look that finds the send rule
//! failing for it, with one reset, and, while the networks can't be read,
//! the one flow that goes, from the source the system chooses.

use super::{Admitted, Claim, PairFilter, Queued, Table};
use crate::relay::direct::send_rule::Pair;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tokio::time::Instant;

/// What closes the connection to the relay over TCP at once, with one
/// reset.
pub(crate) type Cut = Arc<dyn Fn() + Send + Sync>;

/// The connection to the relay's pair, and what cuts it over TCP.
pub(super) struct RelayOn {
    pub(super) pair: Pair,
    pub(super) cut: Option<Cut>,
}

impl PairFilter {
    /// [`PairFilter::admit`], for a transmit of the connection to the relay
    /// a listener's socket carries beside its own: while the networks
    /// can't be read it goes, from the source the system chooses.
    pub(crate) fn admit_to_the_relay(&self, src: Option<IpAddr>, to: SocketAddr) -> Admitted {
        if self.table.lock().unwrap().relay_only {
            return Admitted::Send { src_ip: None };
        }
        self.admit(src, to)
    }

    /// The last look couldn't read the networks: relay-only until one can
    /// ([`PairFilter::found`] ends it).
    pub(crate) fn unreadable(&self) {
        self.table.lock().unwrap().relay_only = true;
    }

    /// The connection to the relay goes on `pair` from this socket, and
    /// over TCP `cut` cuts it: the pair is held and evaluated at every
    /// look whatever the room, never forgotten while the connection goes
    /// there, and once the rule fails for it the connection is cut at once
    /// with one reset, at the look that finds it, or now when
    /// it is failing already.
    pub(crate) fn relay_on(&self, pair: Pair, cut: Option<Cut>) {
        let held = {
            let mut table = self.table.lock().unwrap();
            let held = table.pairs.get_mut(&pair).map(|entry| {
                entry.used = Instant::now();
                entry.holds
            });
            table.relay = Some(RelayOn { pair, cut: cut.clone() });
            held
        };
        match (held, cut) {
            (None, _) => self.queue_up(Queued::Pair(pair), Claim::Starting),
            (Some(false), Some(cut)) => cut(),
            (Some(_), _) => {}
        }
    }
}

impl Table {
    /// What cuts the connection to the relay, while the rule fails for its
    /// pair.
    pub(super) fn relay_cut(&self) -> Option<Cut> {
        let relay = self.relay.as_ref()?;
        let failing = self.pairs.get(&relay.pair).is_some_and(|entry| !entry.holds);
        relay.cut.clone().filter(|_| failing)
    }
}
