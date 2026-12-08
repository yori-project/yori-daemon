//! Where the other end of a connection is, and whose limits it counts
//! against. A connection is at an address, or it goes
//! through a relay, and then all that is known of where its other end is
//! is what the relay said: never somewhere to dial, show as the machine's
//! address or write down, and counted apart from the real addresses, so a
//! relay that lies about it moves only the limits of those who come
//! through relays.

use std::net::{IpAddr, SocketAddr};

/// Where the other end of a connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remote {
    /// At this address: its packets come from it and go to it (an IPv4
    /// address mapped into IPv6 given as IPv4).
    Direct(SocketAddr),
    /// Through a relay. `reported` is where the relay said the dialer
    /// is, at the end that accepted the connection; the end that dialed
    /// is told nothing of where its machine is.
    Relayed { reported: Option<SocketAddr> },
}

/// Whose limits a connection counts against: an address it came from, or
/// an address a relay said it came from, which is never the same count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Direct(IpAddr),
    /// `None`: a connection this end dialed, of which the relay said
    /// nothing.
    Relayed(Option<IpAddr>),
}

impl Remote {
    /// The address the other end is at, for a connection that goes
    /// straight to it: the only address of a connection that is one.
    pub fn address(&self) -> Option<SocketAddr> {
        match self {
            Remote::Direct(address) => Some(*address),
            Remote::Relayed { .. } => None,
        }
    }

    /// The address as messages carry one (`ip:port`), or nothing for a
    /// connection through a relay, which has no address of its machine.
    pub fn address_text(&self) -> String {
        self.address().map(|address| address.to_string()).unwrap_or_default()
    }

    /// Whose limits it counts against.
    pub fn source(&self) -> Source {
        match self {
            Remote::Direct(address) => Source::Direct(address.ip()),
            Remote::Relayed { reported } => Source::Relayed(reported.map(|address| address.ip())),
        }
    }
}

impl Source {
    /// This source with its address grouped as `group` groups addresses
    /// (an IPv6 address by its /64, say): a direct one stays direct and a
    /// relayed one relayed.
    pub fn grouped(self, group: impl Fn(IpAddr) -> IpAddr) -> Source {
        match self {
            Source::Direct(ip) => Source::Direct(group(ip)),
            Source::Relayed(ip) => Source::Relayed(ip.map(group)),
        }
    }
}

/// What is said after an address a relay gave.
const SAYS_ITS_RELAY: &str = "(as its relay says)";

impl std::fmt::Display for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Remote::Direct(address) => address.fmt(f),
            Remote::Relayed { reported: Some(address) } => write!(f, "{address} {SAYS_ITS_RELAY}"),
            Remote::Relayed { reported: None } => f.write_str("a relay"),
        }
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Direct(ip) => ip.fmt(f),
            Source::Relayed(Some(ip)) => write!(f, "{ip} {SAYS_ITS_RELAY}"),
            Source::Relayed(None) => f.write_str("a relay"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_a_relay_gave_is_never_an_address_to_use_or_the_same_count() {
        let address: SocketAddr = "192.0.2.7:4000".parse().unwrap();
        let (direct, relayed) = (Remote::Direct(address), Remote::Relayed { reported: Some(address) });
        assert_eq!((direct.address(), relayed.address()), (Some(address), None));
        assert_ne!(direct.source(), relayed.source());
        assert_eq!(direct.source(), Source::Direct(address.ip()));
        assert_eq!(relayed.source(), Source::Relayed(Some(address.ip())));
        assert_eq!(Remote::Relayed { reported: None }.source(), Source::Relayed(None));
        assert_eq!((direct.address_text().as_str(), relayed.address_text().as_str()), ("192.0.2.7:4000", ""));
        assert_eq!(direct.to_string(), "192.0.2.7:4000");
        assert_eq!(relayed.to_string(), "192.0.2.7:4000 (as its relay says)");
        assert_eq!(relayed.source().to_string(), "192.0.2.7 (as its relay says)");
    }

    #[test]
    fn grouping_keeps_how_it_came() {
        let ip: IpAddr = "192.0.2.7".parse().unwrap();
        let other: IpAddr = "192.0.2.0".parse().unwrap();
        assert_eq!(Source::Direct(ip).grouped(|_| other), Source::Direct(other));
        assert_eq!(Source::Relayed(Some(ip)).grouped(|_| other), Source::Relayed(Some(other)));
        assert_eq!(Source::Relayed(None).grouped(|_| other), Source::Relayed(None));
    }
}
