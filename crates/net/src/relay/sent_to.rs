//! Where the endpoint that reaches a relay has sent: the relay's
//! addresses. A UDP socket it shares with other traffic (a listener's, or
//! a dialer's place at the relay, where direct paths go out too) hands it
//! what comes from those addresses, and nothing else: only the relay is
//! ever sent to from that endpoint.

use super::stable::canonical;
use std::net::SocketAddr;
use std::sync::Mutex;

/// The most addresses kept as the relay's: its IPv4 and IPv6 ones, over
/// a few connections to it. The oldest goes for a new one.
const RELAY_ADDRESSES: usize = 8;

#[derive(Debug, Default)]
pub(crate) struct SentTo(Mutex<Vec<SocketAddr>>);

impl SentTo {
    /// The endpoint sends to `to`.
    pub(crate) fn sends_to(&self, to: SocketAddr) {
        let to = canonical(to);
        let mut sent_to = self.0.lock().unwrap();
        if sent_to.contains(&to) {
            return;
        }
        if sent_to.len() >= RELAY_ADDRESSES {
            sent_to.remove(0);
        }
        sent_to.push(to);
    }

    /// Whether a datagram from `from` is the endpoint's: it has sent
    /// there.
    pub(crate) fn hears_from(&self, from: SocketAddr) -> bool {
        self.0.lock().unwrap().contains(&canonical(from))
    }
}
