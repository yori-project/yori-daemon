//! What going direct asks of a connection: its daemon's
//! word that it may ([`Connection::go_direct`]), whether what it sent
//! straight to the other end is being acknowledged
//! ([`unacknowledged_for`]), and an endpoint its probes can share a
//! socket with ([`endpoint_config`]).

use super::{Connection, Reopening};
use std::time::{Duration, Instant};

impl Connection {
    /// The daemon let the other end in, on the client protocol: a
    /// connection that came through a relay may now find a direct path and
    /// move to it (D27, the daemon decides). Until then
    /// neither end learns an address of the other's or probes one; a
    /// pairing is never let go direct. A connection this end dialed goes
    /// direct when the other end does, so this asks nothing of it.
    pub fn go_direct(&self) {
        if let Some(session) = self.told.session() {
            session.admit();
        }
    }

    /// The addresses the other end of a connection through a relay told
    /// last, inside it, and each it tells after: where it may be dialed when
    /// its relay is down. Only a key's proof says who is there. `None`: a
    /// connection that tells none.
    pub fn told_addresses(&self) -> Option<tokio::sync::watch::Receiver<Vec<std::net::SocketAddr>>> {
        self.told.session().map(|session| session.told_addresses())
    }
}

/// The configuration of an endpoint whose socket probes share
/// ([`probes_share`]).
pub(crate) fn endpoint_config() -> quinn::EndpointConfig {
    probes_share(quinn::EndpointConfig::default())
}

/// `config`, for an endpoint whose socket probes share: the other end is
/// never let grease QUIC's fixed bit toward it, so nothing it sends there
/// starts as a probe does ([`crate::relay::direct::probe`]).
pub(crate) fn probes_share(mut config: quinn::EndpointConfig) -> quinn::EndpointConfig {
    config.grease_quic_bit(false);
    config
}

/// How long the first packet `conn` sent that the other end must
/// acknowledge, since the last acknowledgement, has waited for one at
/// `now`; `None` while nothing waits.
pub(crate) fn unacknowledged_for(conn: &quinn::Connection, now: Instant) -> Option<Duration> {
    let controller = conn.congestion_state().into_any().downcast::<Reopening>().ok()?;
    let waiting = *controller.reopen.waiting_since.lock().unwrap_or_else(|e| e.into_inner());
    waiting.map(|since| now.saturating_duration_since(since))
}
