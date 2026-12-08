//! The direct paths beneath a listener's one UDP socket, or a dialer's
//! place's sockets. What a socket hears from a real
//! address is sorted here: a probe is answered and taken out, and what
//! comes from where connections dialed straight from a place go is the
//! one connection's whose tag it carries ([`super::tag`]). A place's
//! socket is bound to one address within one epoch, so a connection
//! dialed straight out of it, and the probes from it, never go from
//! another network.
//!
//! Each connection keeps to one path for its life: one that goes straight to
//! the other machine is a connection of its own, dialed to an address its
//! probes found by a round trip of a challenge sent there ([`super::prober`]).
//! Where a ping came from proves nothing (its source can be made up), so it
//! makes nothing a path; nor does an address that another machine dialed from
//! the same place goes to.

use super::landed::{Landed, SocketId};
use super::on_networks;
use super::on_networks::OnNetworks;
use super::own::OwnAddresses;
use super::probe::{self, ProbeId};
use super::prober::{self, Prober};
use super::send_rule::Pair;
use super::system_networks::SystemNetworks;
use crate::relay::Log;
use crate::relay::gate::Gated;
use crate::relay::stable::canonical;
use lines::Straight;
use quinn::udp::RecvMeta;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

pub(crate) struct Paths {
    table: Mutex<Table>,
    own: Mutex<OwnAddresses>,
    /// What acts on the process's looks for every connection here, while
    /// one needs it.
    pub(super) on_networks: Mutex<Weak<OnNetworks>>,
    /// How long a pong counts after its ping.
    quiet: Duration,
    /// A listener's socket's own address, whose family every send is
    /// written in: unspecified for a place, whose sockets are each bound to
    /// an address of one family.
    local: SocketAddr,
    /// The address of the relay this socket reaches, when it is named by
    /// one: what says whether the machines it reaches may be on this host
    /// or link too ([`super::probed::may_probe`]).
    relay: Mutex<Option<IpAddr>>,
    /// The process's networks this socket acts on, as its own addresses
    /// and what the process gave say ([`on_networks::networks_for`]).
    networks: Mutex<SystemNetworks>,
    /// What the process gave, which a test's own addresses told later
    /// replace.
    #[cfg(feature = "test-hooks")]
    given: Option<SystemNetworks>,
    /// Where a probe that couldn't be sent for a reason no network gives
    /// is said, once ([`sending`]).
    log: Option<Log>,
    said_unsent: AtomicBool,
}

#[derive(Default)]
struct Table {
    by_id: HashMap<ProbeId, Arc<Prober>>,
    /// Where pings of connections here came from lately, and when: where
    /// the other ends of those connections dial straight here from.
    pinged_from: HashMap<SocketAddr, Instant>,
    /// The connections dialed straight from a place's sockets, by where
    /// they go.
    straight: HashMap<SocketAddr, Straight>,
}

/// What a buffer the socket heard from a real address holds, once its
/// probes are taken out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Nothing but probes.
    Nothing,
    /// Datagrams of the connections dialed straight to this address.
    Straight(SocketAddr),
    /// Datagrams of nothing here: as they came.
    Other,
}

/// What a socket's paths are made with: where its own addresses come
/// from, how long a pong counts after its ping, where it is bound, and
/// where it says what the machine should know.
pub(crate) struct Making {
    pub own: OwnAddresses,
    pub quiet: Duration,
    pub local: SocketAddr,
    pub log: Option<Log>,
    /// The process's networks, where the process gives them.
    pub networks: Option<SystemNetworks>,
}

impl Paths {
    /// The paths beneath a listener's one socket, or a dialer's place's
    /// sockets.
    pub(crate) fn new(making: Making) -> Paths {
        let Making { own, quiet, local, log, networks: given } = making;
        let networks = Mutex::new(on_networks::networks_for(&own, given.as_ref(), saying(&log)));
        let (on_networks, own, relay) = (Mutex::new(Weak::new()), Mutex::new(own), Mutex::default());
        Paths {
            table: Mutex::default(),
            own,
            on_networks,
            quiet,
            local,
            relay,
            log,
            said_unsent: AtomicBool::new(false),
            networks,
            #[cfg(feature = "test-hooks")]
            given,
        }
    }

    /// The process's networks this socket acts on.
    pub(crate) fn networks(&self) -> SystemNetworks {
        self.networks.lock().unwrap().clone()
    }

    /// Where this end's own addresses come from.
    pub(crate) fn own(&self) -> OwnAddresses {
        self.own.lock().unwrap().clone()
    }

    #[cfg(feature = "test-hooks")]
    pub(crate) fn tell(&self, own: OwnAddresses) {
        *self.networks.lock().unwrap() = on_networks::networks_for(&own, self.given.as_ref(), saying(&self.log));
        *self.own.lock().unwrap() = own;
    }

    /// This socket reaches the relay named `host` from now on.
    pub(crate) fn reaches_relay(&self, host: &str) {
        *self.relay.lock().unwrap() = host.parse().ok();
    }

    /// The address of the relay this socket reaches, if it is named by one.
    pub(crate) fn relay(&self) -> Option<IpAddr> {
        *self.relay.lock().unwrap()
    }

    /// A listener's socket's own address.
    pub(crate) fn local(&self) -> SocketAddr {
        self.local
    }

    pub(crate) fn register(&self, prober: &Arc<Prober>) {
        self.table.lock().unwrap().index(prober);
    }

    /// The probe ids `prober` goes by changed.
    pub(crate) fn reindex(&self, prober: &Arc<Prober>) {
        let mut table = self.table.lock().unwrap();
        table.by_id.retain(|_, other| !Arc::ptr_eq(other, prober));
        table.index(prober);
    }

    /// The connection of `prober` is over: its probes count no more.
    pub(crate) fn unregister(&self, prober: &Arc<Prober>) {
        self.table.lock().unwrap().by_id.retain(|_, other| !Arc::ptr_eq(other, prober));
    }

    /// Sort the datagrams `meta` says are in `buf`, all from one real
    /// address, heard by the socket `socket`: probes are taken out, and
    /// answered through `udp`, and `meta.len` says what is left.
    pub(crate) fn sort(&self, buf: &mut [u8], meta: &mut RecvMeta, udp: &Gated, socket: SocketId) -> Kept {
        let landed = Landed { socket, on: meta.dst_ip.map(|on| on.to_canonical()) };
        let (now, arrived) = (Instant::now(), Arrived { from: meta.addr, landed });
        meta.len = take_probes(buf, meta, |probe| self.probe(probe, arrived, udp, now));
        if meta.len == 0 {
            return Kept::Nothing;
        }
        let from = canonical(arrived.from);
        let table = self.table.lock().unwrap();
        let straight = table.straight.get(&from).is_some_and(Straight::is_live);
        drop(table);
        if straight { Kept::Straight(from) } else { Kept::Other }
    }

    /// One probe heard: a ping of a connection here is answered from the
    /// local address it came to, and where it came from noted; the pair a
    /// pong landed on is kept for the straight connection that follows.
    fn probe(&self, bytes: &[u8], arrived: Arrived, udp: &Gated, now: Instant) {
        let Some(probe) = probe::read(bytes) else { return };
        let Some(prober) = self.table.lock().unwrap().by_id.get(&probe.id).cloned() else { return };
        let Some(answer) = prober.hear(&probe, arrived.from, arrived.landed, now) else { return };
        match answer.heard {
            prober::Heard::Pinged(from) => self.table.lock().unwrap().pinged(from, now, self.quiet),
            prober::Heard::Ponged(proof) => {
                if let Some(on) = proof.landed.on {
                    udp.filter().pong_on(Pair::new(on, proof.from.ip()));
                }
            }
        }
        if let Some(pong) = answer.pong {
            self.answer(udp, canonical(arrived.from), arrived.landed, &pong);
        }
        prober.tell(answer.heard);
    }

    /// Whether a ping of a connection here came from `from` within the
    /// quiet time: a connection dialed straight here from there is the
    /// other end of one of them moving here, taken with quinn's migration off.
    pub(crate) fn pinged_from(&self, from: SocketAddr) -> bool {
        let table = self.table.lock().unwrap();
        table.pinged_from.get(&canonical(from)).is_some_and(|at| at.elapsed() < self.quiet)
    }
}

/// Where a socket's networks say what the machine should know: its log,
/// or nowhere.
fn saying(log: &Option<Log>) -> Log {
    log.clone().unwrap_or_else(|| Arc::new(|_| {}))
}

/// The most places pings are remembered to have come from at once.
const PINGED_FROM: usize = 256;

/// Where a buffer of datagrams came from, and where it landed.
#[derive(Clone, Copy)]
struct Arrived {
    from: SocketAddr,
    landed: Landed,
}

impl Table {
    /// A ping of a connection here came from `from` at `now`: those older
    /// than `quiet` are forgotten, and the oldest past [`PINGED_FROM`].
    fn pinged(&mut self, from: SocketAddr, now: Instant, quiet: Duration) {
        self.pinged_from.retain(|_, at| now.saturating_duration_since(*at) < quiet);
        keep_newest(&mut self.pinged_from, from, now, PINGED_FROM, |at| *at);
    }

    fn index(&mut self, prober: &Arc<Prober>) {
        for id in prober.ids() {
            self.by_id.insert(id, prober.clone());
        }
    }
}

/// Put `value` in `map` under `key`, first forgetting the oldest entry
/// (as `when` says) if `map` already holds `most` others.
fn keep_newest<K: Copy + Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    key: K,
    value: V,
    most: usize,
    when: impl Fn(&V) -> Instant,
) {
    if map.len() >= most && !map.contains_key(&key) {
        let oldest = map.iter().min_by_key(|(_, value)| when(value)).map(|(key, _)| *key);
        oldest.map(|oldest| map.remove(&oldest));
    }
    map.insert(key, value);
}

/// Take the probes out of the datagrams in `buf` (`meta.len` bytes of
/// them, `meta.stride` each, the last maybe shorter), handing each to
/// `probe`: how many bytes are left, the rest kept at the front in order,
/// each still `meta.stride` but the last.
fn take_probes(buf: &mut [u8], meta: &RecvMeta, mut probe: impl FnMut(&[u8])) -> usize {
    let stride = meta.stride.max(1);
    if !buf[..meta.len].chunks(stride).any(probe::is_probe) {
        return meta.len;
    }
    let (mut kept, mut at) = (0, 0);
    while at < meta.len {
        let end = (at + stride).min(meta.len);
        if probe::is_probe(&buf[at..end]) {
            probe(&buf[at..end]);
        } else {
            buf.copy_within(at..end, kept);
            kept += end - at;
        }
        at = end;
    }
    kept
}

pub(crate) mod lines;
pub(crate) mod sending;
#[cfg(test)]
mod tests;
