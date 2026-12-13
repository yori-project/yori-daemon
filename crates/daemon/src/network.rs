//! The daemon on the network: when it listens, where,
//! and how each connection that arrives is let in.
//!
//! It listens only while there is someone to let in (a device or member in
//! the trust store, a live invite, an open pairing window), and
//! `[network] listen` allows it: a fresh install, or a laptop that only
//! dials out, has no open port at all. One UDP port, the same on every
//! machine (`network.port`, 4710 by default), bound dual-stack on `[::]`
//! where the OS allows, else on `0.0.0.0`, or only on the addresses
//! `listen` lists. A port in use is said (in `yori net` and the log) and
//! tried again now and then, never swapped for another one nobody could
//! dial. Whether it should listen is decided again at every change to the
//! trust store, and it stops for good when the daemon hands over.
//!
//! Every connection on the client protocol (`yori`, `yori/1` and their
//! movable names) is let in by [`Daemon::admit`] alone (the peer's key, as
//! TLS proved it, looked up in the trust store, D3 and D18), or refused
//! with the reason before anything is read; then its one stream is served
//! as the Unix socket's are, in the protocol major its name settled rather
//! than by a preamble ([`Daemon::serve_admitted`]). One on `yori-majors` is
//! answered by the listener and never reaches the daemon.
//! `yori-pair` goes to the pairing window, which refuses it at once when none
//! is open ([`crate::pairing`]). While it listens, it announces itself on the
//! LAN if it may ([`Daemon::announce`]), and is at its home relay if someone
//! needs it to be ([`crate::home_relay`]).

mod arrival;
mod direct_paths;
mod moved_in;

use crate::settings::Listen;
use crate::{Daemon, TaskGuard, log};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use yori_net::quic::{Listener, Said, Timers};

/// The longest a change to the trust store waits for the daemon to listen
/// (or stop) as it now should.
const SETTLE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Why nothing is listened on when nobody may be let in.
pub(crate) const NOTHING_TO_LET_IN: &str =
    "nothing to let in: no device or member is trusted, no invite is live and no pairing window is open";

// How long after a failed bind (the port in use) it is tried again:
// `retry_bind` in [`yori_proto::timers`] (2 s).

// The longest a daemon that stops listening for good waits for the
// closes of its connections from other machines to go out, before it
// hands over, execs or exits ([`Daemon::let_go_of_the_network`]), is
// [`crate::Config::let_go_wait`]: `let_go_wait` in [`yori_proto::timers`]
// (500 ms). Each close goes at once; this is the bound on waiting to see
// it done.

/// Whether, and where, the daemon listens now.
#[derive(Debug, Default)]
pub(crate) struct Listening {
    /// The addresses bound now.
    pub addresses: Vec<SocketAddr>,
    /// Why it doesn't listen (or not everywhere), if so.
    pub why_not: Option<String>,
    /// It handed over: it never listens again.
    pub stopped: bool,
    /// [`Daemon::listen_on_the_network`] decides it: a change waits for it.
    pub supervised: bool,
    /// Connections being closed because their key is no longer trusted,
    /// and connections let in that haven't been closed yet (#231):
    /// meanwhile it goes on listening on its addresses as it was, so each
    /// is told why, even by a daemon left with nobody to let in.
    pub closing: usize,
    /// Of `closing`, the changes to the trust store closing connections:
    /// meanwhile its place at its relay stays as it was too, as their
    /// closes may go through it. A connection let in holds
    /// only the addresses, so one that is merely open never keeps the
    /// daemon from going to its relay or leaving it.
    pub telling: usize,
    /// What closes each endpoint bound now ([`Daemon::let_go_of_the_network`]),
    /// kept as the endpoints are: one that goes is no longer held here.
    pub(crate) closers: Vec<yori_net::quic::ListenerCloser>,
    /// The daemon's places at relays it dials through: its pairings'.
    pub(crate) relay_places: Option<yori_net::relay::RelayPlaces>,
    /// The process's networks as each endpoint bound now acts on them.
    pub(crate) networks: Vec<yori_net::relay::SystemNetworks>,
}

/// The daemon listening on the network as it is told to: it stops when
/// this is dropped.
pub struct OnTheNetwork {
    _task: TaskGuard,
    /// Takes invites away as they expire.
    _expiring: TaskGuard,
    /// Measures latency to hosted relay regions and tracks the closest one.
    _hosted_relay: Option<TaskGuard>,
}

/// One bound endpoint and the task taking what arrives on it.
struct Bound {
    addr: SocketAddr,
    closer: yori_net::quic::ListenerCloser,
    /// The key it proves: a new key means listening again.
    key: yori_net::PublicKey,
    at_relay: crate::home_relay::Placed,
    networks: yori_net::relay::SystemNetworks,
    _accepting: TaskGuard,
}

impl Daemon {
    /// Listen on the network whenever the trust store and `config.toml`
    /// say so, for as long as the task this returns is kept (`yori daemon`
    /// keeps it; in-process daemons don't call this, and never listen).
    pub fn listen_on_the_network(self: &Arc<Self>) -> OnTheNetwork {
        let me = Arc::downgrade(self);
        let mut changed = self.trust.changed.subscribe();
        self.listening.lock().unwrap().supervised = true;
        let task = TaskGuard::spawn(async move {
            let mut bound: Vec<Bound> = Vec::new();
            loop {
                let Some(daemon) = me.upgrade() else { return };
                let seen = *changed.borrow_and_update();
                let retry = daemon.listen_as_wanted(&mut bound);
                // Whoever changed the trust store waits for this.
                daemon.trust.listened_as_of.send_replace(seen);
                drop(daemon);
                if retry {
                    tokio::select! {
                        _ = tokio::time::sleep(yori_proto::timers::get().retry_bind) => {}
                        r = changed.changed() => if r.is_err() { return },
                    }
                } else if changed.changed().await.is_err() {
                    return;
                }
            }
        });
        OnTheNetwork {
            _task: task,
            _expiring: self.expire_invites(),
            _hosted_relay: crate::home_relay::picker::spawn(self),
        }
    }

    /// What the daemon is told to do now; `true` if a bind failed and
    /// should be tried again soon.
    fn listen_as_wanted(self: &Arc<Self>, bound: &mut Vec<Bound>) -> bool {
        let want = self.wanted_addresses();
        let key = self.identity.device_key();
        let (addrs, key) = match (want, key) {
            (Ok(addrs), Ok(key)) => (addrs, key),
            (Err(why), _) | (_, Err(why)) => {
                bound.clear();
                {
                    let mut l = self.listening.lock().unwrap();
                    l.addresses.clear();
                    l.closers.clear();
                    l.why_not = Some(why);
                }
                self.announce(&[]);
                return false;
            }
        };
        // Those no longer wanted, or proving a key that is no longer this
        // machine's, go; the rest stay as they are.
        bound.retain(|b| b.key == key.public() && addrs.iter().any(|a| covers(*a, b.addr)));
        let timers = Timers {
            idle_timeout: self.identity.settings().network.idle_timeout,
            keepalive: self.identity.settings().network.keepalive,
        };
        let mut failed = Vec::new();
        for want in addrs {
            if bound.iter().any(|b| covers(want, b.addr)) {
                continue;
            }
            match self.bind(want, &key, timers) {
                Ok(b) => bound.push(b),
                Err(why) => failed.push(why),
            }
        }
        self.place_at_the_relay(bound);
        let mut l = self.listening.lock().unwrap();
        let before = std::mem::replace(&mut l.addresses, bound.iter().map(|b| b.addr).collect());
        l.closers = bound.iter().map(|b| b.closer.clone()).collect();
        l.networks = bound.iter().map(|b| b.networks.clone()).collect();
        self.networks_bound.send_modify(|bound| *bound += 1);
        let why_not = (!failed.is_empty()).then(|| failed.join("; "));
        if l.addresses != before || why_not != l.why_not {
            match (&why_not, l.addresses.is_empty()) {
                (Some(why), _) => log!(self.config.log, "yori: not listening on the network: {why}"),
                (None, true) => log!(self.config.log, "yori: no longer listening on the network"),
                (None, false) => {}
            }
            for addr in l.addresses.iter().filter(|a| !before.contains(a)) {
                log!(self.config.log, "yori: listening on the network on {addr} (UDP)");
            }
        }
        l.why_not = why_not;
        let bound_now = l.addresses.clone();
        drop(l);
        self.announce(&bound_now);
        !failed.is_empty()
    }

    /// Put the first of `bound` at the relay it is to be at now, if any,
    /// and the rest at none: a relay takes one listener for a key. While
    /// connections are told they are no longer trusted, each stays where
    /// it was, as its addresses do: their closes may go through it.
    fn place_at_the_relay(&self, bound: &mut [Bound]) {
        if self.listening.lock().unwrap().telling > 0 {
            return;
        }
        let mut relay = self.relay_wanted();
        bound.iter_mut().for_each(|endpoint| endpoint.at_relay.be_at(relay.take(), &self.config.log));
    }

    /// Where it should listen, or why it shouldn't.
    fn wanted_addresses(&self) -> Result<Vec<SocketAddr>, String> {
        if self.listening.lock().unwrap().stopped {
            return Err("this daemon handed over to another".into());
        }
        if let Some(off) = self.identity.networking_off() {
            return Err(off);
        }
        let network = &self.identity.settings().network;
        let port = if self.config.any_port { 0 } else { network.port };
        let addrs = match &network.listen {
            Listen::Nowhere => return Err("`listen = false` in config.toml".into()),
            Listen::Unreadable(why) => return Err(format!("{why}: nothing is listened on until it is fixed")),
            Listen::Anywhere => vec![SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port)],
            Listen::On(ips) => ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect(),
        };
        if !self.someone_to_let_in() && self.listening.lock().unwrap().closing > 0 {
            // Telling those it no longer trusts why first: as it was.
            return Ok(self.listening.lock().unwrap().addresses.clone());
        }
        if !self.someone_to_let_in() {
            return Err(NOTHING_TO_LET_IN.into());
        }
        Ok(addrs)
    }

    /// Bind `addr` and take what arrives there. `[::]` falls back to
    /// `0.0.0.0` where IPv6 isn't there.
    fn bind(self: &Arc<Self>, addr: SocketAddr, key: &yori_net::DeviceKey, timers: Timers) -> Result<Bound, String> {
        let log = self.config.log.clone();
        let said: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |line| log!(log, "{line}"));
        let listener = match Listener::bind(addr, key, timers, said.clone(), self.config.networks.clone()) {
            Ok(l) => l,
            Err(e) if addr.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED) && !e.to_string().contains("in use") => {
                let v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), addr.port());
                Listener::bind(v4, key, timers, said, self.config.networks.clone()).map_err(|e| format!("{e:#}"))?
            }
            Err(e) => return Err(format!("{e:#}")),
        };
        let local = listener.local_addr();
        let closer = listener.closer();
        let networks = listener.relay().networks();
        let at_relay = crate::home_relay::Placed::new(listener.relay());
        let me = Arc::downgrade(self);
        let accepting = TaskGuard::spawn(async move {
            let mut listener = listener;
            let refusals = {
                let Some(d) = me.upgrade() else { return };
                let log = d.config.log.clone();
                Arc::new(Said::new(Arc::new(move |line| log!(log, "{line}"))))
            };
            while let Some(conn) = listener.accept().await {
                let Some(daemon) = me.upgrade() else { return };
                tokio::spawn(daemon.arrived(conn, refusals.clone()));
            }
        });
        Ok(Bound { addr: local, closer, key: key.public(), at_relay, networks, _accepting: accepting })
    }

    /// Stop listening for good (the next daemon listens instead) and close
    /// every connection from another machine, waiting at most
    /// [`LET_GO_WAIT`] ([`crate::Config::let_go_wait`]) for the closes to go out. A handover (in place or
    /// not) and an exit do this before the process execs or exits, so
    /// every other machine hears at once that this daemon has gone and
    /// dials again, rather than hearing nothing until its idle timeout.
    /// Called again, it has nothing left to close.
    pub async fn let_go_of_the_network(&self) {
        self.let_go(false).await
    }

    /// [`Daemon::let_go_of_the_network`] by a daemon that is restarting
    /// (a handover, in place or not): each connection is told so as it is
    /// closed (`Ended::Restarting` there; protocol 31), so its machine dials
    /// again saying "connecting…", never "offline", through the moment nothing
    /// listens here. An older peer reads it as a close with nothing to say.
    pub async fn let_go_of_the_network_to_restart(&self) {
        self.let_go(true).await
    }

    async fn let_go(&self, to_restart: bool) {
        self.close_and_leave(to_restart).await;
        // And the listeners go, as for any change that stops it listening.
        self.trust_changed().await;
    }

    /// A restart in place whose exec failed: listen again, as before
    /// [`Daemon::let_go_of_the_network`].
    pub(crate) fn listen_again(&self) {
        self.listening.lock().unwrap().stopped = false;
        self.decide_listening_again();
    }

    /// Something that decides whether to listen changed (the trust store,
    /// the key): decided again before this returns (at most
    /// [`SETTLE_WAIT`]), so a request that trusts someone is answered once
    /// the daemon listens for them (`yori trust add`, which the SSH
    /// bootstrap reads the port back after).
    pub(crate) async fn trust_changed(&self) {
        let n = self.decide_listening_again();
        self.until_listening_decided(n).await;
    }

    /// Have the supervisor decide again whether to listen, without waiting
    /// for it: the number of the change, for [`Daemon::until_listening_decided`].
    pub(crate) fn decide_listening_again(&self) -> u64 {
        let mut n = 0;
        self.trust.changed.send_modify(|g| {
            *g += 1;
            n = *g;
        });
        n
    }

    /// Wait until change `n` has been decided ([`SETTLE_WAIT`] at most).
    pub(crate) async fn until_listening_decided(&self, n: u64) {
        if !self.listening.lock().unwrap().supervised {
            return;
        }
        let mut applied = self.trust.listened_as_of.subscribe();
        let _ = tokio::time::timeout(SETTLE_WAIT, applied.wait_for(|a| *a >= n)).await;
    }
}

/// Whether listening on `want` is what `bound` is: the same address, or
/// the port the OS picked for port 0.
fn covers(want: SocketAddr, bound: SocketAddr) -> bool {
    let ip = |a: SocketAddr| match a.ip() {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    let same_ip = ip(want) == ip(bound)
        || (want.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED) && bound.ip() == IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    same_ip && (want.port() == bound.port() || want.port() == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bound_address_covers_what_was_asked_for_its_port_picked_by_the_os_included() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert!(covers(a("127.0.0.1:4710"), a("127.0.0.1:4710")));
        assert!(covers(a("127.0.0.1:0"), a("127.0.0.1:53111")));
        assert!(!covers(a("127.0.0.1:4710"), a("127.0.0.1:4711")));
        assert!(!covers(a("127.0.0.1:4710"), a("[::1]:4710")));
        assert!(covers(a("[::]:4710"), a("0.0.0.0:4710")), "the IPv4 fallback");
        assert!(covers(a("[::]:4710"), a("[::]:4710")));
    }
}
