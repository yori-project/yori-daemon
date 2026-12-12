//! Where a forward listens here: on each of this device's loopback
//! addresses, at one port for them all, so `localhost` at that port is the
//! forward whichever address a program tries first.

use anyhow::{Result, bail};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use tokio::net::TcpListener;

/// How many ports the system picks before a forward gives up finding one
/// free at every address.
const PICKS: usize = 8;

/// The port a forward is to listen at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wanted {
    /// This one, or none (`--local`).
    Exactly(u16),
    /// This one when it is free here, else one the system picks.
    Preferably(u16),
}

/// A forward's listeners, one at each address, and their port.
pub(super) struct Bound {
    pub(super) port: u16,
    pub(super) listeners: Vec<TcpListener>,
    /// Why it isn't the port preferred, in the system's words, when it
    /// isn't.
    pub(super) elsewhere: Option<String>,
}

/// Listen at `addresses` as `wanted` says. An address this device doesn't
/// have (no IPv6) is left out; one taken at the port is refused, saying so
/// in the system's words.
pub(super) fn bind(addresses: &[IpAddr], wanted: Wanted) -> Result<Bound> {
    match wanted {
        Wanted::Exactly(port) => at(addresses, port).map_err(|e| taken(port, e)),
        Wanted::Preferably(port) => at(addresses, port).or_else(|e| {
            let bound = picked(addresses)?;
            Ok(Bound { elsewhere: Some(taken(port, e).to_string()), ..bound })
        }),
    }
}

/// At a port the system picks at the first address, free at the others.
fn picked(addresses: &[IpAddr]) -> Result<Bound> {
    let mut last = None;
    for _ in 0..PICKS {
        match at(addresses, 0) {
            Ok(bound) => return Ok(bound),
            Err(e) => last = Some(e),
        }
    }
    let why = last.map_or_else(|| "no address to listen at".to_string(), |e| e.to_string());
    bail!("no port is free here at every loopback address: {why}")
}

/// Listen at `port` (0: the first address's pick) at every address.
fn at(addresses: &[IpAddr], port: u16) -> std::io::Result<Bound> {
    #[cfg(not(target_os = "linux"))]
    if port != 0 {
        no_wildcard_listener(port)?;
    }
    let mut bound = Bound { port, listeners: Vec::new(), elsewhere: None };
    for ip in addresses {
        match listen(SocketAddr::new(*ip, bound.port)) {
            Ok(listener) => {
                bound.port = listener.local_addr()?.port();
                bound.listeners.push(listener);
            }
            Err(e) if e.kind() == ErrorKind::AddrNotAvailable => continue,
            Err(e) => return Err(e),
        }
    }
    if bound.listeners.is_empty() {
        return Err(std::io::Error::new(ErrorKind::AddrNotAvailable, "no loopback address to listen at"));
    }
    Ok(bound)
}

/// A program here listening at the wildcard address at `port` holds it:
/// `AddrInUse` if one does. Each listener sets `SO_REUSEADDR` (as std's
/// bind does), so a port the last daemon's TCP connections left waiting
/// to close is listened at again after a restart in place; on macOS and
/// the BSDs that also lets a loopback address be bound over a wildcard
/// listener, which a program here would then reach the forward through
/// instead. Two sockets may never bind one wildcard address at one port,
/// so a probe bound there finds it. Linux refuses that bind itself.
#[cfg(not(target_os = "linux"))]
fn no_wildcard_listener(port: u16) -> std::io::Result<()> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let wildcards = [IpAddr::V4(Ipv4Addr::UNSPECIFIED), IpAddr::V6(Ipv6Addr::UNSPECIFIED)];
    for ip in wildcards {
        let probe = if ip.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
        probe.set_reuseaddr(true)?;
        match probe.bind(SocketAddr::new(ip, port)) {
            Ok(()) => {}
            Err(e) if ip.is_ipv6() && e.kind() == ErrorKind::AddrNotAvailable => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn listen(at: SocketAddr) -> std::io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(at)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

fn taken(port: u16, e: std::io::Error) -> anyhow::Error {
    match e.kind() {
        ErrorKind::AddrInUse => anyhow::anyhow!("port {port} is taken here: {e}"),
        _ => anyhow::anyhow!("port {port} can't be listened at here: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LOOPBACK;
    use std::net::Ipv4Addr;

    const HERE: [IpAddr; 1] = [IpAddr::V4(Ipv4Addr::LOCALHOST)];

    /// A port another program holds here, while the listener lives.
    fn held_elsewhere() -> (std::net::TcpListener, u16) {
        let program = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = program.local_addr().unwrap().port();
        (program, port)
    }

    #[tokio::test]
    async fn a_free_port_preferred_is_the_port_listened_at() {
        let (program, port) = held_elsewhere();
        drop(program);
        let bound = bind(&HERE, Wanted::Preferably(port)).unwrap();
        assert_eq!((bound.port, bound.elsewhere), (port, None));
        assert_eq!(bound.listeners[0].local_addr().unwrap(), SocketAddr::new(HERE[0], port));
    }

    #[tokio::test]
    async fn a_taken_port_preferred_gives_one_the_system_picks_saying_why() {
        let (_program, port) = held_elsewhere();
        let bound = bind(&HERE, Wanted::Preferably(port)).unwrap();
        assert_ne!(bound.port, port);
        let why = bound.elsewhere.unwrap();
        assert!(why.starts_with(&format!("port {port} is taken here: ")), "{why}");
    }

    #[tokio::test]
    async fn a_port_another_program_listens_at_on_every_address_is_taken_here() {
        let program = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = program.local_addr().unwrap().port();
        let Err(refused) = bind(&LOOPBACK, Wanted::Exactly(port)) else { panic!("bound over a wildcard listener") };
        assert!(refused.to_string().starts_with(&format!("port {port} is taken here: ")), "{refused}");
    }

    #[tokio::test]
    async fn a_forward_listens_at_both_loopback_addresses_alone_by_default() {
        let (program, port) = held_elsewhere();
        drop(program);
        let bound = bind(&LOOPBACK, Wanted::Preferably(port)).unwrap();
        let listening: Vec<SocketAddr> = bound.listeners.iter().map(|l| l.local_addr().unwrap()).collect();
        let loopback = [SocketAddr::new(LOOPBACK[0], port), SocketAddr::new(LOOPBACK[1], port)];
        assert_eq!(listening, loopback);
    }

    #[tokio::test]
    async fn a_taken_port_asked_for_exactly_is_refused_in_the_systems_words() {
        let (_program, port) = held_elsewhere();
        let Err(refused) = bind(&HERE, Wanted::Exactly(port)) else { panic!("bound a taken port") };
        assert!(refused.to_string().starts_with(&format!("port {port} is taken here: ")), "{refused}");
    }
}
