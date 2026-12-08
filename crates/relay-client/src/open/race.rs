//! Which of a relay's addresses a connection's handshakes go to: the
//! addresses last looked up for it, kept for its later connections, at most
//! [`EACH_FAMILY`] of each family; and a race of QUIC handshakes, one to each
//! of them whose family this machine has a route for, a fresh lookup joining as
//! it answers. The first to complete is the one the relay is proved on;
//! every other is dropped before it proves anything, so a take-over makes
//! exactly one proof whichever families answer.

use futures_util::stream::{FuturesUnordered, StreamExt as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use tokio::time::Instant;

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

/// The first of the handshakes `attempt` makes to complete before
/// `until`: one to each cached address with a route that `reaches` says
/// the handshakes can go to, and one to each such address `lookup` finds
/// that wasn't raced yet, the cache taking what it found. Every other is
/// dropped as soon as one completes. Fails once every handshake has and
/// the lookup has answered, or at `until`: with what each handshake that
/// failed came to, and what the lookup did if it failed. One still under
/// way at `until` adds nothing: what another came to is never lost for it.
pub(crate) async fn first<T, E, H, L>(
    cached: &Cached,
    lookup: L,
    reaches: impl Fn(IpAddr) -> bool,
    attempt: impl Fn(IpAddr) -> H,
    until: Instant,
) -> Result<T, Raced<E>>
where
    H: Future<Output = Result<T, E>>,
    L: Future<Output = anyhow::Result<Vec<IpAddr>>>,
{
    let raceable = |ip: &IpAddr| reaches(*ip) && has_route(*ip);
    let mut raced: Vec<IpAddr> = cached.addresses().into_iter().filter(raceable).collect();
    let mut racing: FuturesUnordered<H> = raced.iter().map(|ip| attempt(*ip)).collect();
    let mut lookup = std::pin::pin!(lookup);
    let (mut looked_up, mut lost) = (false, Raced { failed: Vec::new(), unresolved: None });
    let up = tokio::time::sleep_until(until);
    tokio::pin!(up);
    loop {
        if looked_up && racing.is_empty() {
            return Err(lost);
        }
        tokio::select! {
            Some(handshake) = racing.next() => match handshake {
                Ok(opened) => return Ok(opened),
                Err(why) => lost.failed.push(why),
            },
            found = &mut lookup, if !looked_up => {
                looked_up = true;
                match found {
                    Ok(found) => {
                        cached.found(&found);
                        let new: Vec<IpAddr> =
                            cached.addresses().into_iter().filter(|ip| !raced.contains(ip) && raceable(ip)).collect();
                        racing.extend(new.iter().map(|ip| attempt(*ip)));
                        raced.extend(new);
                    }
                    Err(why) => lost.unresolved = Some(why),
                }
            }
            () = &mut up => return Err(lost),
        }
    }
}

/// What a race that gave nothing came to: what each handshake that failed
/// said, and why the lookup found nothing, if it failed.
#[derive(Debug)]
pub(crate) struct Raced<E> {
    pub failed: Vec<E>,
    pub unresolved: Option<anyhow::Error>,
}

#[cfg(test)]
mod tests;
