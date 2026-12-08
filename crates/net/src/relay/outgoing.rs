//! Where a connection to a relay goes out from ([`Outgoing`]): an
//! endpoint, whose UDP socket its QUIC shares, and the send rule the flows
//! from that socket go by (the send rule), which
//! a connection over TCP from the same address keeps to as well: it is
//! dialed only to an address of the relay's whose pair holds.

use crate::relay::direct::pair_filter::PairFilter;
use std::net::IpAddr;
use std::sync::Arc;

/// Where a connection to a relay goes out from.
#[derive(Clone)]
pub struct Outgoing {
    pub endpoint: quinn::Endpoint,
    pub rule: Arc<dyn SendsToward>,
}

impl Outgoing {
    /// `endpoint`, its socket's flows going by its pair filter.
    pub(crate) fn filtered(endpoint: &quinn::Endpoint, filter: &Arc<PairFilter>) -> Outgoing {
        Outgoing { endpoint: endpoint.clone(), rule: filter.clone() }
    }

    /// `endpoint`, on a socket no send rule filters (a test's, or a
    /// tool's): a flow from it goes anywhere.
    pub fn unfiltered(endpoint: quinn::Endpoint) -> Outgoing {
        Outgoing { endpoint, rule: Arc::new(Anywhere) }
    }
}

/// The send rule for the flows from one socket: whether one toward `to`
/// may go now, as the last look found.
pub trait SendsToward: Send + Sync {
    fn holds_toward(&self, to: IpAddr) -> bool;
}

impl SendsToward for PairFilter {
    fn holds_toward(&self, to: IpAddr) -> bool {
        self.starts_toward(to)
    }
}

/// No send rule: a flow goes anywhere.
struct Anywhere;

impl SendsToward for Anywhere {
    fn holds_toward(&self, _: IpAddr) -> bool {
        true
    }
}
