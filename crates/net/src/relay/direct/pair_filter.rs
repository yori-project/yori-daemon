//! A socket's pair filter, and the send rule's answers it keeps: every
//! transmit of a socket
//! wrapper at both ends (each of a dialer's sockets, and the listener's one)
//! goes by it, whatever flow it belongs to. The rule ([`send_rule`]) is
//! evaluated for every pair the filter holds at each look the process takes,
//! off the async threads, and read here without waiting until the next.
//!
//! - A transmit on a pair whose rule failed at the last look is
//!   discarded, so nothing goes by a route the machine no longer sends
//!   that flow by: not a pong, a straight connection's reply, nor a
//!   closing connection's `CONNECTION_CLOSE`.
//! - A transmit on a pair not held yet is discarded too, and the pair
//!   queued, which asks for a look: nothing goes before its pair is
//!   evaluated. A flow's starter queues its pair and waits for that look
//!   before its first send ([`PairFilter::evaluate`]); quinn sends again
//!   what was dropped once the pair holds.
//! - A failing pair is cleared only when the rule holds for it again, at a
//!   look. A pair is forgotten once nothing has sent on it for the idle
//!   time (a QUIC connection that sends nothing that long has idled out),
//!   a pong's kept for `handshake_time` after it. A filter holds at most
//!   [`MOST`]: past that, a new pair waits for room, but a flow's
//!   starter's and the relay connection's are always held, the pair
//!   nothing has sent on for longest forgotten for them, failing ones
//!   first, so no take-over is starved of its pair. A pair forgotten is a
//!   pair not held: what goes on it is discarded until a look evaluates it
//!   again, so forgetting lets nothing through.
//! - The relay connection's pair is held for as long as it goes there;
//!   over TCP, whose stream no transmit here shows, it is cut at once
//!   inside the look that finds the rule failing for it, with one reset.
//!
//! A listener's one socket bound to every address answers on each the
//! machine has: a transmit that names no source is given the one the
//! system sends new traffic to its destination from, as the last look
//! found, set through pktinfo, so its pair is known. One bound to one
//! address sends from that address alone, whatever the system would send
//! from, so every pair's local address is it.
//!
//! While the last look couldn't read the networks, the rule can't be
//! evaluated, and the filter is relay-only:
//! every transmit it judges is discarded, so no direct path, ping or pong
//! goes, and only the connection to the relay goes, from the source the
//! system chooses ([`PairFilter::admit_to_the_relay`]). A socket a dialer
//! binds to no address for that connection ([`Scope::Unbound`]) carries
//! nothing else, and sends as the system chooses.

use super::send_rule::Pair;
use super::system_networks::SystemNetworks;
use super::system_networks::looks::Looks;
use crate::relay::place::socket::On;
pub(crate) use relay::Cut;
use relay::RelayOn;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::time::Instant;

/// The most pairs a filter holds, and the most it has queued: more than
/// the flows a socket carries (a relay connection, and for each session
/// the 8 addresses it was told and 4 it learned).
const MOST: usize = 256;

pub(crate) struct PairFilter {
    me: Weak<PairFilter>,
    scope: Scope,
    table: Mutex<Table>,
    /// The process's networks, as the socket's paths act on them when the
    /// filter first asks for a look.
    networks: Box<dyn Fn() -> SystemNetworks + Send + Sync>,
    /// The process's looks, once the filter has asked for one: they go on
    /// for as long as it lasts.
    looks: OnceLock<Arc<Looks>>,
    timing: Timing,
}

/// Whose socket it filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// A dialer's socket, bound to `local` in the epoch `on` of its
    /// interface: every pair's local address is `local`.
    Socket { local: IpAddr, on: On },
    /// A listener's one socket, bound to every address (`None`), or to
    /// one, every pair's local address then being that one.
    Listener { bound: Option<IpAddr> },
    /// A dialer's socket bound to no address, which reaches the relay alone
    /// while the networks can't be read: everything it sends goes, from the
    /// source the system chooses, and no look evaluates it.
    Unbound,
}

/// What a transmit comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admitted {
    /// It goes, with this source (none: as the socket sends it).
    Send { src_ip: Option<IpAddr> },
    /// It is discarded, as a network drops a datagram.
    Discard,
}

/// How long pairs are kept.
#[derive(Clone, Copy, Debug)]
struct Timing {
    /// Nothing sent on a pair for this long: forgotten.
    forget_after: Duration,
    /// A pong's pair is kept for this long after it.
    pong_kept: Duration,
}

#[derive(Default)]
struct Table {
    pairs: HashMap<Pair, Entry>,
    /// A listener's: the source the system sends new traffic to each
    /// destination from, as the last look found.
    towards: HashMap<IpAddr, Toward>,
    queued: Vec<Queued>,
    /// Of what is queued, what a flow's starter or the relay connection
    /// asked for: held whatever the room.
    starting: HashSet<Queued>,
    /// The connection to the relay from this socket, while it has one.
    relay: Option<RelayOn>,
    /// The last look couldn't read the networks.
    relay_only: bool,
}

/// Whether what is queued is held past the bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    /// A flow's starter's or the relay connection's: always, another
    /// forgotten for it.
    Starting,
    /// Any other: while there is room.
    IfRoom,
}

/// The rule's answer for one pair at the last look, and its use.
#[derive(Clone, Copy, Debug)]
struct Entry {
    holds: bool,
    used: Instant,
    kept_until: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
struct Toward {
    from: Option<IpAddr>,
    used: Instant,
}

/// What waits for the next look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Queued {
    Pair(Pair),
    /// A listener's sourceless send to this destination.
    Toward(IpAddr),
}

impl PairFilter {
    /// The filter of a socket `scope` says, on the process's networks
    /// `networks` gives.
    pub(crate) fn new(scope: Scope, networks: impl Fn() -> SystemNetworks + Send + Sync + 'static) -> Arc<PairFilter> {
        let timers = yori_proto::timers::get();
        let timing = Timing { forget_after: timers.idle_timeout, pong_kept: crate::quic::handshake_time() };
        Arc::new_cyclic(|me| PairFilter {
            me: me.clone(),
            scope,
            table: Mutex::default(),
            networks: Box::new(networks),
            looks: OnceLock::new(),
            timing,
        })
    }

    /// What a transmit from `src` (none: as the socket sends it) to `to`
    /// comes to.
    pub(crate) fn admit(&self, src: Option<IpAddr>, to: SocketAddr) -> Admitted {
        if self.scope == Scope::Unbound {
            return Admitted::Send { src_ip: None };
        }
        let to = to.ip().to_canonical();
        let mut table = self.table.lock().unwrap();
        if table.relay_only {
            return Admitted::Discard;
        }
        let Some(from) = self.source(&mut table, src, to) else {
            drop(table);
            self.queue_up(Queued::Toward(to), Claim::IfRoom);
            return Admitted::Discard;
        };
        let pair = Pair::new(from, to);
        let Some(entry) = table.pairs.get_mut(&pair) else {
            drop(table);
            self.queue_up(Queued::Pair(pair), Claim::IfRoom);
            return Admitted::Discard;
        };
        entry.used = Instant::now();
        match (entry.holds, self.scope) {
            (false, _) => Admitted::Discard,
            (true, Scope::Socket { .. } | Scope::Unbound) => Admitted::Send { src_ip: src },
            (true, Scope::Listener { .. }) => Admitted::Send { src_ip: Some(from) },
        }
    }

    /// [`PairFilter::admit`], for a transmit of the listener's own
    /// endpoint, which carries every connection made to its port: only one
    /// to a destination the filter holds is a flow of going direct's (a
    /// straight connection that followed a pong); any other goes as it is.
    pub(crate) fn admit_if_held(&self, src: Option<IpAddr>, to: SocketAddr) -> Admitted {
        let ip = to.ip().to_canonical();
        if !self.table.lock().unwrap().holds_destination(ip) {
            return Admitted::Send { src_ip: src };
        }
        self.admit(src, to)
    }

    /// Whether the rule held for `pair` at the last look.
    pub(crate) fn holds(&self, pair: Pair) -> bool {
        self.held(pair) == Some(true)
    }

    /// Whether the rule failed for `pair` at the last look: every pair's
    /// does while the networks can't be read.
    pub(crate) fn fails(&self, pair: Pair) -> bool {
        self.held(pair) == Some(false)
    }

    /// The rule's answer for `pair` at the last look, if it is held.
    fn held(&self, pair: Pair) -> Option<bool> {
        let table = self.table.lock().unwrap();
        if table.relay_only {
            return Some(false);
        }
        table.pairs.get(&pair).map(|entry| entry.holds)
    }

    /// A pong went, or landed, on `pair`: it is kept for `handshake_time`,
    /// so the straight connection that follows finds it held.
    pub(crate) fn pong_on(&self, pair: Pair) {
        let until = Instant::now() + self.timing.pong_kept;
        let held = self.table.lock().unwrap().pairs.get_mut(&pair).map(|entry| entry.kept_until = Some(until));
        if held.is_none() {
            self.queue_up(Queued::Pair(pair), Claim::IfRoom);
        }
    }

    /// Queue the pairs of pings about to go toward each of `tos`, from the
    /// socket's address, or (a listener's) from where the system sends
    /// there: a look evaluates them, while there is room.
    pub(crate) fn queue_toward(&self, tos: &[IpAddr]) {
        self.queue_each_toward(tos, Claim::IfRoom);
    }

    /// [`PairFilter::queue_toward`], for a flow's starter: held whatever
    /// the room.
    pub(crate) fn queue_toward_starting(&self, tos: &[IpAddr]) {
        self.queue_each_toward(tos, Claim::Starting);
    }

    fn queue_each_toward(&self, tos: &[IpAddr], claim: Claim) {
        for to in tos {
            let to = to.to_canonical();
            match self.scope {
                Scope::Socket { local, .. } | Scope::Listener { bound: Some(local) } => {
                    self.queue_up(Queued::Pair(Pair::new(local, to)), claim)
                }
                Scope::Listener { bound: None } => self.queue_up(Queued::Toward(to), claim),
                Scope::Unbound => {}
            }
        }
    }

    /// Evaluate the pairs of flows about to start toward each of `tos`
    /// (a flow's starter),
    /// once a look begun now is done: whether a flow toward any of them
    /// may start. While none may, nothing goes toward them. While the
    /// networks can't be read, only a listener's and an unbound socket's
    /// may start, from the source the system chooses.
    pub(crate) async fn evaluate(&self, tos: &[IpAddr]) -> bool {
        if self.scope == Scope::Unbound {
            return true;
        }
        self.queue_toward_starting(tos);
        let looks = self.looks();
        looks.look_now_for(looks.done()).done().await;
        tos.iter().any(|to| self.starts_toward(*to))
    }

    /// Whether a flow toward `to` may start now, as the last look found:
    /// from a socket bound to no address, always; while the networks can't
    /// be read, only a listener's, from the source the system chooses;
    /// otherwise where the rule held for its pair.
    pub(crate) fn starts_toward(&self, to: IpAddr) -> bool {
        if self.scope == Scope::Unbound {
            return true;
        }
        if self.table.lock().unwrap().relay_only {
            return matches!(self.scope, Scope::Listener { .. });
        }
        self.goes_toward(to)
    }

    /// Whether the rule held at the last look for the pair a flow starting
    /// toward `to` goes on: from the socket's address, or (a listener's)
    /// from where the system sends there.
    fn goes_toward(&self, to: IpAddr) -> bool {
        let to = to.to_canonical();
        let table = self.table.lock().unwrap();
        let from = match self.scope {
            Scope::Socket { local, .. } | Scope::Listener { bound: Some(local) } => Some(local),
            Scope::Listener { bound: None } => table.towards.get(&to).and_then(|toward| toward.from),
            Scope::Unbound => None,
        };
        from.is_some_and(|from| table.pairs.get(&Pair::new(from, to)).is_some_and(|entry| entry.holds))
    }

    /// The source of a transmit from `src` to `to`: the address the socket
    /// is bound to, or (a listener's bound to every address) the one it
    /// names, or, naming none, where the system sends there as the last
    /// look found.
    fn source(&self, table: &mut Table, src: Option<IpAddr>, to: IpAddr) -> Option<IpAddr> {
        match (self.scope, src) {
            (Scope::Socket { local, .. } | Scope::Listener { bound: Some(local) }, _) => Some(local),
            (Scope::Unbound, _) => None,
            (Scope::Listener { bound: None }, Some(src)) => Some(src.to_canonical()),
            (Scope::Listener { bound: None }, None) => {
                let toward = table.towards.get_mut(&to)?;
                toward.used = Instant::now();
                toward.from
            }
        }
    }

    /// Queue `queued` for the next look, which it asks for, unless it is
    /// queued already or the queue is full of what has a claim as good.
    fn queue_up(&self, queued: Queued, claim: Claim) {
        if self.scope == Scope::Unbound {
            return;
        }
        if !self.table.lock().unwrap().queue(queued, claim) {
            return;
        }
        let looks = self.looks();
        drop(looks.look_now_for(looks.done()));
    }

    /// The process's looks, which evaluate this filter from now on.
    fn looks(&self) -> &Arc<Looks> {
        self.looks.get_or_init(|| {
            let looks = (self.networks)().looks();
            looks.register(self.me.clone());
            looks
        })
    }
}

impl Table {
    /// Whether any pair to `to`, or a source toward it, is held or queued.
    fn holds_destination(&self, to: IpAddr) -> bool {
        self.pairs.keys().any(|pair| pair.to == to)
            || self.towards.contains_key(&to)
            || self.queued.iter().any(|queued| matches!(queued, Queued::Pair(pair) if pair.to == to))
            || self.queued.contains(&Queued::Toward(to))
    }

    /// Forget what nothing has sent on for `forget_after`, a pong's pair
    /// once it is no longer kept, never the relay connection's.
    fn forget(&mut self, now: Instant, forget_after: Duration) {
        let quiet = |used: Instant| now.saturating_duration_since(used) >= forget_after;
        let relay = self.relay.as_ref().map(|relay| relay.pair);
        let kept = |pair: &Pair, entry: &Entry| {
            Some(*pair) == relay || entry.kept_until.is_some_and(|until| until > now) || !quiet(entry.used)
        };
        self.pairs.retain(|pair, entry| kept(pair, entry));
        self.towards.retain(|_, toward| !quiet(toward.used));
    }
}

pub(crate) mod looking;
mod relay;
mod room;

#[cfg(test)]
impl PairFilter {
    /// As a look would have left it: holding each of `pairs`, the rule
    /// holding for those that say so.
    pub(crate) fn as_looked(&self, pairs: &[(Pair, bool)]) {
        let now = Instant::now();
        let mut table = self.table.lock().unwrap();
        for (pair, holds) in pairs {
            table.pairs.insert(*pair, Entry { holds: *holds, used: now, kept_until: None });
        }
    }
}

#[cfg(test)]
mod tests;
