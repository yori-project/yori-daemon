//! The pings an upkeep sends ([`super`]): once this end's own addresses
//! have been looked at again, so none goes from a new network with the
//! probe ids of the old one, each out of the socket beneath for where it
//! goes, a direct path's keepalive out of the path's own.

use super::Upkeep;
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::system_networks::looks::LookAsked;
use std::net::SocketAddr;
use std::time::Instant;
use tokio::sync::watch;

/// Pings waiting for a look at this end's own addresses: none goes from a
/// new network with the probe ids of the old one.
pub(super) struct Waiting {
    pub(super) pings: Vec<SocketAddr>,
    pub(super) looked: LookAsked,
}

/// Once the look the pings in `waiting` wait for is done; never, while
/// none wait.
pub(super) async fn looked(waiting: &mut Option<Waiting>) {
    match waiting {
        Some(waiting) => waiting.looked.done().await,
        None => std::future::pending().await,
    }
}

impl Upkeep {
    /// This end's addresses were looked at again: the probe ids follow
    /// them if they changed, and then the pings waiting go.
    pub(super) fn ping_now(&mut self, own: &mut watch::Receiver<Option<Vec<ToldSocket>>>, now: Instant) {
        let Some(Waiting { mut pings, .. }) = self.waiting.take() else { return };
        if own.has_changed().unwrap_or(false) {
            let sockets = own.borrow_and_update().clone().unwrap_or_default();
            pings.extend(self.own_changed(sockets, now));
        }
        pings.sort_unstable();
        pings.dedup();
        self.send_pings(&pings, now);
        if let Some(mover) = &mut self.mover {
            mover.steer(self.going.path());
        }
    }

    /// Send a ping to each of `pings`, each out of the socket beneath for
    /// where it goes, once the other end has a generation naming that
    /// socket, to the other end's socket there; none where there is no
    /// socket to send from. A direct path's keepalive goes out of the
    /// path's own socket, by that pair of sockets' ids: a path lasts while
    /// it works, whatever else either end is on.
    fn send_pings(&self, pings: &[SocketAddr], now: Instant) {
        let paths = self.beneath.paths();
        for &to in pings {
            match self.going.path().filter(|proof| proof.from == to) {
                Some(proof) => {
                    let Some(pinging) = self.beneath.pinging_from(proof.landed) else { continue };
                    paths.send_probe(&pinging, to, &self.prober.keepalive(&proof, now));
                }
                None => {
                    let Some(pinging) = self.beneath.pinging_toward(to) else { continue };
                    if !self.telling.acknowledged(pinging.socket) {
                        continue;
                    }
                    let Some(ping) = self.prober.ping(to, pinging.landed(), now) else { continue };
                    paths.send_probe(&pinging, to, &ping);
                }
            }
        }
    }
}
