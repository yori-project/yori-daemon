//! The first connection, dialed straight to the other end, of a
//! connection that can move. Its socket
//! is no place's, so nothing is pinged on it: it is looked at every
//! `direct_keepalive`, and left once what it sends has gone unacknowledged
//! for `direct_quiet`, at the end that dialed once this end's networks
//! change ([`Going::networks_looked`]), or once another connection carries
//! the session ([`Going::first_left`]). It is through the relay from then
//! on, and a try asked for meanwhile runs then.

use super::{Going, State, Timing};
use crate::relay::direct::system_networks::snapshot::{Snapshot, Tracked};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

impl Going {
    /// As [`Going::through`], for a connection on the first connection,
    /// dialed straight to the other end, until it leaves it.
    pub(crate) fn on_first(timing: Timing, now: Instant, relay: Option<std::net::IpAddr>) -> Going {
        let state = State::OnFirst { next_look: now + timing.keepalive };
        Going { state, ..Going::through(timing, now, relay) }
    }

    /// Whether it is on the connection it was dialed straight on.
    pub(crate) fn is_on_first(&self) -> bool {
        matches!(self.state, State::OnFirst { .. })
    }

    /// The first connection is left, last acknowledged at `heard`, as a
    /// direct path that went quiet is: what it sent went unacknowledged
    /// for the quiet time, or this end's networks changed beneath it. The
    /// addresses to ping.
    pub(crate) fn leave_first(&mut self, heard: Instant, now: Instant) -> Vec<SocketAddr> {
        let mut pings = Vec::new();
        if self.is_on_first() {
            self.left_path_heard = Some(heard);
            self.through_the_relay(now, &mut pings);
        }
        pings
    }

    /// A look found the process's networks as `snapshot` says, the first
    /// connection last acknowledged at `heard`. On the first, the first
    /// look that reads them is what it is on; a later one that finds an
    /// interface in another epoch, gone or new, or an address one held
    /// gone, leaves it (the first's socket is bound
    /// to no address or epoch, so nothing else stops it sending from a new
    /// network). An address more on a network it is on leaves nothing. The
    /// addresses to ping.
    pub(crate) fn networks_looked(
        &mut self,
        snapshot: &Arc<Snapshot>,
        heard: Instant,
        now: Instant,
    ) -> Vec<SocketAddr> {
        if !self.is_on_first() {
            return Vec::new();
        }
        match &self.first_networks {
            Some(on) if networks_changed(on, snapshot) => self.leave_first(heard, now),
            Some(_) => Vec::new(),
            None => {
                self.first_networks = (!snapshot.unreadable).then(|| snapshot.clone());
                Vec::new()
            }
        }
    }

    /// Another connection carries it now: the first is left, if it was on
    /// it still. The addresses to ping.
    pub(crate) fn first_left(&mut self, now: Instant) -> Vec<SocketAddr> {
        let mut pings = Vec::new();
        if self.is_on_first() {
            self.through_the_relay(now, &mut pings);
        }
        pings
    }
}

/// Whether `now` has other networks than `then` had: an interface in
/// another epoch, gone or new, or an address `then` held gone from its
/// interface. Networks that can't be read have none.
fn networks_changed(then: &Snapshot, now: &Snapshot) -> bool {
    let epochs = |snapshot: &Snapshot| -> BTreeSet<(u32, u64)> {
        snapshot.interfaces.iter().map(|tracked| (tracked.index, tracked.epoch)).collect()
    };
    let gone =
        |was: &Tracked| was.addresses.iter().any(|held| now.holding(held.ip).is_none_or(|is| is.index != was.index));
    epochs(then) != epochs(now) || then.interfaces.iter().any(gone)
}
