//! Which of a relay's addresses a connection's handshakes go to: the
//! addresses last looked up for it, kept for its later connections, at most
//! [`EACH_FAMILY`] of each family; and a race of QUIC handshakes, one to each
//! of them whose family this machine has a route for, a fresh lookup joining as
//! it answers. The first to complete is the one the relay is proved on;
//! every other is dropped before it proves anything, so a take-over makes
//! exactly one proof whichever families answer.

use super::Found;
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;
use yori_net::relay::Words;

/// The most addresses of each family kept for a relay.
pub(crate) const EACH_FAMILY: usize = 8;

/// A relay's addresses as last looked up, for the connections that reach
/// it again; and the process's networks, whose NAT64 a relay written as an
/// IPv4 address is reached through from an IPv6-only network, when the process
/// gives them.
#[derive(Debug, Default)]
pub(crate) struct Cached {
    addresses: Mutex<Vec<IpAddr>>,
    networks: Option<yori_net::relay::SystemNetworks>,
}

impl Cached {
    /// An empty cache, on the process's `networks`.
    pub(crate) fn on(networks: Option<yori_net::relay::SystemNetworks>) -> Cached {
        Cached { addresses: Mutex::default(), networks }
    }

    /// The process's networks, when it gave them.
    pub(crate) fn networks(&self) -> Option<&yori_net::relay::SystemNetworks> {
        self.networks.as_ref()
    }

    /// What is kept now.
    pub(crate) fn addresses(&self) -> Vec<IpAddr> {
        self.addresses.lock().unwrap().clone()
    }

    /// A lookup found `found`: kept in place of what was, at most
    /// [`EACH_FAMILY`] of each family, in the order found.
    pub(crate) fn found(&self, found: &[IpAddr]) {
        let of = |v4: bool| found.iter().filter(move |ip| ip.is_ipv4() == v4).take(EACH_FAMILY);
        *self.addresses.lock().unwrap() = of(true).chain(of(false)).copied().collect();
    }
}

/// Whether this machine has a route to `to` now, as its system says (a
/// socket connected there, which sends nothing).
pub(crate) fn has_route(to: IpAddr) -> bool {
    let anywhere: IpAddr = if to.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    std::net::UdpSocket::bind((anywhere, 0)).and_then(|socket| socket.connect((to, 9))).is_ok()
}

/// How long a race has: `most` from its first handshake, and never past
/// `by`, when there is a `by`. A race with nothing to send to yet waits for
/// its lookup, which ends by its own time ([`super::addresses`]): the
/// relay can't answer what was never sent, so a slow lookup is never taken
/// for a relay that is silent.
#[derive(Clone, Copy)]
pub(crate) struct Patience {
    pub most: Duration,
    pub by: Option<Instant>,
}

impl Patience {
    /// When the time of a race that has sent to `raced` is up, from now:
    /// only at `by` while it has sent nothing, `most` from now once it has.
    fn ends_for(self, raced: &[IpAddr]) -> Option<Instant> {
        if raced.is_empty() { self.by } else { Some(super::until(self.most, self.by)) }
    }
}

/// The first of the handshakes `attempt` makes to complete within
/// `patience`: one to each cached address with a route that `reaches`
/// says the handshakes can go to, and one to each such address `lookup`
/// finds that wasn't raced yet, the cache taking what it found. Every
/// other is dropped as soon as one completes. Fails once every handshake
/// has and the lookup has answered, or when its time is up: with what
/// each handshake that failed came to, and why the lookup found nothing if
/// it did. One still under way then adds nothing: what another came to is
/// never lost for it. A lookup that answers when no time is left starts
/// nothing.
pub(crate) async fn first<T, E, H, L>(
    cached: &Cached,
    lookup: L,
    reaches: impl Fn(IpAddr) -> bool,
    attempt: impl Fn(IpAddr) -> H,
    patience: Patience,
) -> Result<T, Raced<E>>
where
    H: Future<Output = Result<T, E>>,
    L: Future<Output = Found>,
{
    let raceable = |ip: &IpAddr| reaches(*ip) && has_route(*ip);
    let mut raced: Vec<IpAddr> = cached.addresses().into_iter().filter(raceable).collect();
    let mut racing: FuturesUnordered<H> = raced.iter().map(|ip| attempt(*ip)).collect();
    let mut lookup = std::pin::pin!(lookup);
    let (mut looked_up, mut lost) = (false, Raced { failed: Vec::new(), unresolved: None });
    let mut up = patience.ends_for(&raced);
    loop {
        if looked_up && racing.is_empty() {
            return Err(lost);
        }
        // In this order, so what is known at the moment the time is up (a
        // handshake done, the lookup's answer) is never lost to the time.
        tokio::select! {
            biased;
            Some(handshake) = racing.next() => match handshake {
                Ok(opened) => return Ok(opened),
                Err(why) => lost.failed.push(why),
            },
            found = &mut lookup, if !looked_up => {
                looked_up = true;
                let found = match found {
                    Ok(found) => found,
                    Err(why) => {
                        lost.unresolved = Some(why);
                        continue;
                    }
                };
                cached.found(&found);
                let new = unraced(cached.addresses(), &raced, raceable);
                if raced.is_empty() {
                    up = patience.ends_for(&new);
                }
                if up.is_some_and(|up| up <= Instant::now()) {
                    return Err(lost);
                }
                racing.extend(new.iter().map(|ip| attempt(*ip)));
                raced.extend(new);
            }
            () = at(up) => return Err(lost),
        }
    }
}

/// Of `kept`, the addresses not in `raced` that are `raceable`: those a
/// lookup adds to a race.
fn unraced(kept: Vec<IpAddr>, raced: &[IpAddr], raceable: impl Fn(&IpAddr) -> bool) -> Vec<IpAddr> {
    kept.into_iter().filter(|ip| !raced.contains(ip) && raceable(ip)).collect()
}

/// At `up`, or never when there is no `up`.
async fn at(up: Option<Instant>) {
    match up {
        Some(up) => tokio::time::sleep_until(up).await,
        None => std::future::pending().await,
    }
}

/// What a race that gave nothing came to: what each handshake that failed
/// said, and why the lookup found nothing, if it found nothing.
#[derive(Debug)]
pub(crate) struct Raced<E> {
    pub failed: Vec<E>,
    pub unresolved: Option<Words>,
}

#[cfg(test)]
mod tests;
