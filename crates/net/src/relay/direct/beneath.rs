//! What a connection's packets go out on, as its upkeep and the looks at
//! the process's networks need it: a listener's one socket, or a dialer's
//! place and its sockets.

use super::exchange::ToldSocket;
use super::landed::Landed;
use super::pair_filter::{Cut, PairFilter};
use super::paths::Paths;
use super::paths::sending::Pinging;
use super::prober::Proof;
use super::send_rule::Pair;
use super::system_networks::snapshot::Snapshot;
use crate::relay::{Link, Over};
use std::net::SocketAddr;
use std::sync::Arc;

/// The sockets a connection's packets go out on.
pub(crate) trait Beneath: Send + Sync {
    fn paths(&self) -> &Arc<Paths>;

    /// The socket a probe to `to` goes out of: `None` while there is none
    /// to send from, when nothing is sent.
    fn pinging_toward(&self, to: SocketAddr) -> Option<Pinging>;

    /// The socket a direct path's keepalives go out of, from where the
    /// path's pong `landed` (its number, and its address where the socket
    /// is bound to every address): `None` once it is closed.
    fn pinging_from(&self, landed: Landed) -> Option<Pinging>;

    /// This end's address as its relay sees it, while it reaches the
    /// relay over UDP.
    fn public(&self) -> Option<SocketAddr>;

    /// Where the relay its connection to the relay reaches is, while it
    /// has one.
    fn relay_at(&self) -> Option<SocketAddr> {
        None
    }

    /// The connection to the relay's pair, the filter of the socket it
    /// goes out of, and over TCP what cuts it, while there is one: the
    /// send rule failing for it takes the connection over from elsewhere.
    fn relay_flow(&self) -> Option<RelayFlow>;

    /// Act on a look that published `snapshot`: whether the connection to
    /// the relay is to be taken over from elsewhere, the network it went
    /// out on being gone.
    fn looked(&self, snapshot: &Snapshot) -> bool;

    /// The addresses this end tells, as of `snapshot`, by the socket that
    /// answers there.
    fn told(&self, snapshot: &Snapshot) -> Vec<ToldSocket>;

    /// Queue the pairs pings to each of `tos` are about to go on, for the
    /// look they wait for to evaluate.
    fn queue_pings(&self, tos: &[SocketAddr]);

    /// Whether the path `proof` found can carry nothing now: its socket
    /// closed, or the send rule failed for its pair.
    fn path_dead(&self, proof: &Proof) -> bool;
}

/// The connection to the relay's pair, and the filter it goes by.
pub(crate) struct RelayFlow {
    pub pair: Pair,
    pub filter: Arc<PairFilter>,
    /// Over TCP, whose stream no filter sees: what closes it at once,
    /// with one reset.
    pub cut: Option<Cut>,
}

impl RelayFlow {
    /// What cuts `link`'s transport connection to the relay if it went out
    /// from `from`, over TCP; nothing over UDP, whose packets the filter
    /// silences. Held weakly: the filter that keeps it outlives no link.
    pub(crate) fn cut_over_tcp(link: &Arc<dyn Link>, from: SocketAddr) -> Option<Cut> {
        if link.over() != Over::Tcp {
            return None;
        }
        let link = Arc::downgrade(link);
        Some(Arc::new(move || {
            if let Some(link) = link.upgrade() {
                link.cut_from(from);
            }
        }))
    }
}
