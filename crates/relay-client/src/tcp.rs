//! TLS over TCP to a relay:
//! straight to it, never through a web proxy, to an address of each kind
//! at once; then TLS, end to end with the relay, and the HTTPS request
//! that switches it to the relay's frames in the newest protocol major
//! both speak ([`yori_relay_protocol::handshake::tcp`]). Its
//! addresses are those the relay was last found at that this machine has
//! a route to, looked up again if there are none; it goes from the address
//! the endpoint it stands in for is bound to alone, when it is, and only
//! to those its send rule holds toward (a relay
//! connection over TCP goes by the rule its socket's flows do).
//!
//! How it failed is told apart ([`TcpFailed`]): the relay's name with no
//! address, no connection made, one made that then said nothing in time,
//! a certificate that isn't the relay's or is past its dates, the relay
//! turning it away at a limit or speaking no protocol major this machine
//! does, or anything else
//! ([`yori_net::relay::Why`] says what each is).

use super::cut::Cuttable;
use super::first::{first, first_of_each};
use super::open::{Found, Opened, Outward, Relays, Transport, race, until};
use anyhow::Context as _;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::net::TcpStream;
use yori_net::relay::Words;
use yori_relay_protocol::handshake::tcp::{self, Opening};
use yori_relay_protocol::major::SPOKEN;
use yori_relay_protocol::majors::Majors;
use yori_relay_protocol::upgrade::answer::{NotSwitched, TurnedAway};

/// How long a TCP connection to the relay has to be made.
pub(super) const CONNECT_PATIENCE: Duration = Duration::from_secs(10);

/// How long the relay has, once connected, for its TLS and its answer.
const ANSWER_PATIENCE: Duration = Duration::from_secs(10);

/// The longest TLS over TCP to a relay takes.
pub(super) const TCP_PATIENCE: Duration = CONNECT_PATIENCE.saturating_add(ANSWER_PATIENCE);

/// Why TLS over TCP gave no connection.
pub enum TcpFailed {
    /// No address of the relay's this machine has a route to was kept, and
    /// the lookup of its name found none, and why.
    Unresolved(Words),
    /// No TCP connection was made at all, and why.
    Unconnected(String),
    /// A connection was made, and its TLS or the relay's answer didn't
    /// come in time.
    Stalled,
    /// The certificate shown isn't the relay's, and why.
    Certificate(String),
    /// The certificate shown is past its dates (or not yet good), or this
    /// machine's clock is wrong, and how.
    Expired(String),
    /// The relay turned the connection away at one of its limits, and
    /// why.
    TurnedAway(TurnedAway),
    /// The relay speaks none of the protocol majors this machine asked
    /// for: those it listed.
    NoMajorInCommon(Majors),
    Other(anyhow::Error),
}

impl std::fmt::Display for TcpFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TcpFailed::Unresolved(why) => why.fmt(f),
            TcpFailed::Unconnected(why) | TcpFailed::Certificate(why) | TcpFailed::Expired(why) => f.write_str(why),
            TcpFailed::Stalled => f.write_str("it connected, then said nothing in time"),
            TcpFailed::TurnedAway(why) => why.fmt(f),
            TcpFailed::NoMajorInCommon(majors) => majors.fmt(f),
            TcpFailed::Other(e) => write!(f, "{e:#}"),
        }
    }
}

/// TLS over TCP to the relay `relays` names, from `outward`, checked
/// with `tls`, then the request that switches to the relay protocol;
/// every wait cut to what is left before `relays.by`. Where no address of
/// the relay's is kept, it takes what `lookup`, the connection's one lookup
/// of its name, found.
pub(super) async fn over_tcp(
    relays: Relays<'_>,
    tls: rustls::ClientConfig,
    outward: Outward<'_>,
    lookup: impl Future<Output = Found>,
) -> Result<Opened, TcpFailed> {
    let stream = connect(relays, outward, lookup).await?;
    match tokio::time::timeout_at(until(ANSWER_PATIENCE, relays.by), opened(relays.host, relays.port, tls, stream))
        .await
    {
        Ok(opened) => opened,
        Err(_) => Err(TcpFailed::Stalled),
    }
}

/// A TCP connection to the relay: to an address of each kind at once of
/// those it goes to ([`over_tcp_to`]), the first made taken.
async fn connect(
    relays: Relays<'_>,
    outward: Outward<'_>,
    lookup: impl Future<Output = Found>,
) -> Result<TcpStream, TcpFailed> {
    let Relays { cached, port, .. } = relays;
    let mut routed = over_tcp_to(cached.addresses(), outward, race::has_route);
    if routed.is_empty() {
        let found = lookup.await.map_err(TcpFailed::Unresolved)?;
        cached.found(&found);
        routed = over_tcp_to(cached.addresses(), outward, |_| true);
    }
    let bound = outward.bound();
    let connecting = first_of_each(&routed).map(|address| tcp_to(SocketAddr::new(address, port), bound));
    let patience = until(CONNECT_PATIENCE, relays.by).saturating_duration_since(tokio::time::Instant::now());
    match first(connecting, patience).await {
        Ok(stream) => Ok(stream),
        Err(failed) if failed.is_empty() => Err(TcpFailed::Unconnected("no answer".to_string())),
        Err(failed) => {
            let said: Vec<String> = failed.iter().map(|e| format!("{e:#}")).collect();
            Err(TcpFailed::Unconnected(said.join("; ")))
        }
    }
}

/// Of `addresses`, those a connection over TCP from `outward` goes to:
/// those `routed` says this machine has a route to, of the family of the
/// address `outward` is bound to when it is, whose send rule holds.
fn over_tcp_to(addresses: Vec<IpAddr>, outward: Outward<'_>, routed: impl Fn(IpAddr) -> bool) -> Vec<IpAddr> {
    let bound = outward.bound();
    let of_family = |ip: &IpAddr| bound.is_none_or(|bound| bound.is_ipv4() == ip.is_ipv4());
    addresses.into_iter().filter(|ip| routed(*ip) && of_family(ip) && outward.sends_toward(*ip)).collect()
}

/// A TCP connection to `relay`, from `bound` when given.
async fn tcp_to(relay: SocketAddr, bound: Option<IpAddr>) -> anyhow::Result<TcpStream> {
    let socket = if relay.is_ipv4() { tokio::net::TcpSocket::new_v4() } else { tokio::net::TcpSocket::new_v6() }?;
    if let Some(bound) = bound {
        socket.bind(SocketAddr::new(bound, 0)).with_context(|| format!("binding to {bound}"))?;
    }
    Ok(socket.connect(relay).await?)
}

/// TLS on `stream`, a TCP connection to the relay `host` on `port`, then
/// the request that switches to the relay protocol.
async fn opened(host: &str, port: u16, tls: rustls::ClientConfig, stream: TcpStream) -> Result<Opened, TcpFailed> {
    // Each frame is a packet someone waits for: never held for the next.
    stream.set_nodelay(true).map_err(|e| TcpFailed::Other(e.into()))?;
    let (stream, cut) = Cuttable::new(stream);
    let (link, exported) = tcp::over_stream(stream, host, port, tls, &SPOKEN).await.map_err(failed)?;
    Ok(Opened { link, exported, transport: Transport::Tcp, cut: Some(cut), from: None })
}

/// What opening a link on a TCP connection that failed was.
fn failed(opening: Opening) -> TcpFailed {
    match opening {
        Opening::Tls(e) => failed_tls(e),
        Opening::Switch(NotSwitched::TurnedAway(why)) => TcpFailed::TurnedAway(why),
        Opening::Switch(NotSwitched::NoMajorInCommon(majors)) => TcpFailed::NoMajorInCommon(majors),
        Opening::Switch(other) => TcpFailed::Other(other.into()),
        Opening::Name(why) => TcpFailed::Other(anyhow::anyhow!(why)),
        Opening::Request(e) => TcpFailed::Other(e.into()),
        Opening::Answer(e) => TcpFailed::Other(e.into()),
        Opening::Export(e) => TcpFailed::Other(e.into()),
    }
}

/// What a failed TLS handshake was: a certificate past its dates, one
/// that isn't the relay's, or anything else.
fn failed_tls(e: std::io::Error) -> TcpFailed {
    use rustls::CertificateError::{Expired, ExpiredContext, NotValidYet, NotValidYetContext};
    match e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()) {
        Some(
            why @ rustls::Error::InvalidCertificate(
                Expired | ExpiredContext { .. } | NotValidYet | NotValidYetContext { .. },
            ),
        ) => TcpFailed::Expired(why.to_string()),
        Some(why @ rustls::Error::InvalidCertificate(_)) => TcpFailed::Certificate(why.to_string()),
        _ => TcpFailed::Other(e.into()),
    }
}

/// Linux holds every address of 127.0.0.0/8 on loopback, so a second one
/// there is an address a connection would not go from unbound.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;
    use std::sync::Arc;
    use yori_net::relay::Outgoing;

    #[tokio::test]
    async fn a_connection_over_tcp_goes_from_the_address_its_endpoint_is_bound_to() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = listener.local_addr().unwrap();
        let bound = IpAddr::from([127, 0, 0, 2]);
        let (dialed, accepted) = tokio::join!(tcp_to(relay, Some(bound)), listener.accept());
        assert_eq!(dialed.unwrap().local_addr().unwrap().ip(), bound);
        assert_eq!(accepted.unwrap().1.ip(), bound, "the relay saw it from elsewhere");
        let unbound = tokio::join!(tcp_to(relay, None), listener.accept()).1.unwrap().1;
        assert_eq!(unbound.ip(), IpAddr::from([127, 0, 0, 1]));
    }

    /// A send rule that holds toward one address alone.
    struct Only(IpAddr);

    impl yori_net::relay::SendsToward for Only {
        fn holds_toward(&self, to: IpAddr) -> bool {
            to == self.0
        }
    }

    #[tokio::test]
    async fn a_connection_over_tcp_goes_only_to_a_relay_s_address_whose_pair_holds() {
        let endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        let holding = IpAddr::from([127, 0, 0, 3]);
        let outgoing = Outgoing { endpoint, rule: Arc::new(Only(holding)) };
        let relay = vec![IpAddr::from([127, 0, 0, 2]), holding, IpAddr::from(Ipv6Addr::LOCALHOST)];
        assert_eq!(over_tcp_to(relay.clone(), Outward::On(&outgoing), |_| true), [holding]);
        // From a socket of its own, nothing filters it but the family.
        assert_eq!(over_tcp_to(relay.clone(), Outward::Own, |_| true), relay);
    }
}
