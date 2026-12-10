//! Reaching a relay: QUIC over UDP ([`super::udp`])
//! to each of its addresses at once, and TLS over TCP when the relay's UDP
//! port gives no connection within a second, as on a network that lets
//! only web traffic out ([`super::tcp`]). Its addresses are those last
//! looked up, raced with a fresh lookup ([`race`]). Each offers every
//! protocol major this release speaks, newest first, and the relay settles
//! the newest it speaks too, before any frame: over QUIC by the application
//! protocol name, over TCP by the request's `Upgrade`. Both end in the same
//! [`Link`], in the major settled, not yet proved to be anyone's; one that
//! doesn't says why, as a case ([`Why`]).

use super::cut::Cut;
use super::tcp::{TcpFailed, over_tcp};
use super::udp::{Udp, UdpFailed, over_udp};
use anyhow::{Context as _, Result, anyhow, bail};
use futures_util::FutureExt as _;
use race::Cached;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::time::Instant;
use yori_net::relay::{ConnectFailed, Outgoing, Why, Words};
use yori_relay_protocol::frame::{FromRelay, ToRelay};
use yori_relay_protocol::handshake::check::{self, Check};
use yori_relay_protocol::link::Link;
use yori_relay_protocol::major::{SPOKEN, quic_names};
use yori_relay_protocol::proof::Exported;
use yori_relay_protocol::proof::KnownAs;
use yori_relay_protocol::upgrade;
use yori_relay_protocol::upgrade::answer::TurnedAway;

pub(super) mod race;

/// How long the relay's UDP port has to give a connection before TCP is
/// tried, from the first handshake sent to it (never from the lookup of its
/// name): what [`RelayAt::udp_patience`] is, outside tests.
pub const UDP_PATIENCE: Duration = Duration::from_secs(1);

/// Where a relay is, and how its certificate is checked.
#[derive(Clone, Debug)]
pub struct RelayAt {
    /// Its name, or its address.
    pub host: String,
    /// Its port, for QUIC over UDP and for TLS over TCP alike.
    pub port: u16,
    pub check: Check,
    /// How long its UDP port has to give a connection before TCP is
    /// tried: [`UDP_PATIENCE`]. (A test that means to go over UDP gives
    /// it longer, so a busy machine doesn't send it over TCP.)
    pub udp_patience: Duration,
}

impl RelayAt {
    /// The relay written as `address` (`network.relay`, a machine's
    /// entry in the trust store, a `y1:` address): checked by its pin
    /// when the address has one, and as the web checks a name when not.
    pub fn of(address: &yori_net::relay::RelayAddress) -> RelayAt {
        let check = address.pin.map_or(Check::Web, Check::Pinned);
        let (host, port) = (address.host.clone(), address.port);
        RelayAt { host, port, check, udp_patience: UDP_PATIENCE }
    }

    /// A connection to it that wasn't made, and `why`.
    pub(super) fn failed(&self, why: Why) -> ConnectFailed {
        ConnectFailed { relay: self.host.clone(), why }
    }

    /// How a proof names it, as its certificate is checked: by its pin
    /// when it is pinned, by its name otherwise.
    pub fn known_as(&self) -> KnownAs {
        KnownAs::of(&self.check, &self.host)
    }
}

/// What a connection to a relay goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
}

/// Where the QUIC to a relay goes out from.
#[derive(Clone, Copy)]
pub enum Outward<'a> {
    /// A UDP socket of the connection's own.
    Own,
    /// This endpoint, whose UDP socket the connection then shares: the
    /// address the relay sees is that socket's; by the send rule its flows go
    /// by.
    On(&'a Outgoing),
}

impl Outward<'_> {
    /// Where it goes out on, for one that has an endpoint.
    pub(super) fn outgoing(&self) -> Option<Outgoing> {
        match self {
            Outward::Own => None,
            Outward::On(outgoing) => Some((*outgoing).clone()),
        }
    }

    /// Where the endpoint it goes out on is bound, for one that has one.
    pub(super) fn local(&self) -> Option<SocketAddr> {
        match self {
            Outward::Own => None,
            Outward::On(outgoing) => outgoing.endpoint.local_addr().ok(),
        }
    }

    /// Whether a flow from where it goes out may go toward `to` now: from
    /// a socket of its own, anywhere; from an endpoint, where its send
    /// rule holds.
    pub(super) fn sends_toward(&self, to: IpAddr) -> bool {
        match self {
            Outward::Own => true,
            Outward::On(outgoing) => outgoing.rule.holds_toward(to),
        }
    }

    /// The one local address its endpoint is bound to, if it is bound to
    /// one: what a connection over TCP in its place is bound to as well,
    /// so it leaves from that address alone.
    pub(super) fn bound(&self) -> Option<IpAddr> {
        self.local().map(|local| local.ip()).filter(|ip| !ip.is_unspecified())
    }
}

/// A connection to a relay that has proved nothing yet: the relay's
/// [`FromRelay::Challenge`] is the first thing on it.
pub struct Opened {
    pub link: Link<ToRelay, FromRelay>,
    /// What this TLS session exports for the key proof.
    pub exported: Exported,
    pub transport: Transport,
    /// What ends it at once ([`Cut`]): nothing for a stream of no
    /// network's (a test's, in memory).
    pub(crate) cut: Option<Cut>,
    /// Where the endpoint it went out from is bound, if it went out from
    /// one: what [`super::Connection::cut_from`] knows it by.
    pub(crate) from: Option<SocketAddr>,
}

/// Reach the relay at `at`, over UDP from `outward` if it answers and
/// TCP if not. [`super::connect`] is this and the proof; what speaks the
/// protocol frame by frame starts here.
#[cfg(feature = "by-hand")]
pub async fn open(at: &RelayAt, outward: Outward<'_>) -> Result<Opened, Why> {
    open_by(at, outward, &Cached::default(), None).await
}

/// [`open`], with `addresses` kept for the relay already, as if a lookup
/// had found them: a test's way to have a machine try addresses its name
/// never gives.
#[cfg(feature = "by-hand")]
pub async fn open_to(at: &RelayAt, addresses: &[IpAddr], outward: Outward<'_>) -> Result<Opened, Why> {
    let cached = Cached::default();
    cached.found(addresses);
    open_by(at, outward, &cached, None).await
}

/// [`open`], racing the addresses `cached` keeps for the relay with a
/// fresh lookup's ([`race::first`]), the cache taking what the lookup
/// finds; every wait cut to what is left before `by`, when there is one:
/// the time the relay keeps the place a take-over is for. The name is
/// looked up once: TCP takes what UDP's lookup found, or waits on that same
/// lookup.
pub(super) async fn open_by(
    at: &RelayAt,
    outward: Outward<'_>,
    cached: &Cached,
    by: Option<Instant>,
) -> Result<Opened, Why> {
    let failed = |e: anyhow::Error| Why::Failed(Words::new(format!("{e:#}")));
    let relays = Relays { cached, port: at.port, host: at.host.as_str(), by };
    let from = outward.local();
    let tls = check::tls(&at.check, quic_names(&SPOKEN)).map_err(failed)?;
    let lookup = addresses(relays).map(|found| found.map_err(|e| Words::new(format!("{e:#}")))).shared();
    let over_udp = match over_udp(relays, &tls, outward, at.udp_patience, lookup.clone()).await {
        Ok(opened) => return Ok(Opened { from, ..opened }),
        Err(UdpFailed::Ends(why)) => return Err(why),
        Err(UdpFailed::Unreached(udp)) => udp,
    };
    let tls = check::tls(&at.check, vec![upgrade::ALPN.to_vec()]).map_err(failed)?;
    match over_tcp(relays, tls, outward, lookup).await {
        Ok(opened) => Ok(Opened { from, ..opened }),
        Err(over_tcp) => Err(unreached(over_udp, over_tcp)),
    }
}

/// Why the relay wasn't reached, by what each transport came to. What
/// TCP met that ends it (the relay turning it away or speaking no
/// protocol major this machine does, a certificate past its dates) is the
/// case. A certificate past its dates over UDP is next, unless TCP was
/// shown one that isn't the relay's: that may be a network reading the
/// traffic, which UDP's certificate, shown before anything proved its
/// key, never hides, so each is said. Otherwise, where nothing
/// answered over UDP, what TCP met is; where something did, each is said
/// as it is.
fn unreached(over_udp: Udp, over_tcp: TcpFailed) -> Why {
    match (over_udp, over_tcp) {
        (_, TcpFailed::TurnedAway(TurnedAway::Busy)) => Why::Busy,
        (_, TcpFailed::TurnedAway(TurnedAway::TooFast)) => Why::TooFast,
        (_, TcpFailed::TurnedAway(TurnedAway::NearlyFull)) => Why::NearlyFull,
        (_, TcpFailed::NoMajorInCommon(majors)) => Why::NoMajorInCommon(majors),
        (_, TcpFailed::Expired(why)) => Why::Expired(Words::new(why)),
        (Udp::Expired(udp), TcpFailed::Certificate(tcp)) => Why::Unreachable { udp, tcp: Words::new(tcp) },
        (Udp::Expired(why), _) => Why::Expired(why),
        (Udp::Silent(udp), tcp) => nothing_answered_over_udp(udp, tcp),
        (Udp::Answered(udp), tcp) => Why::Unreachable { udp, tcp: Words::new(tcp.to_string()) },
    }
}

/// Why the relay wasn't reached when nothing answered over UDP (`udp`
/// says how): what TCP met, where that names its cause.
fn nothing_answered_over_udp(udp: Words, over_tcp: TcpFailed) -> Why {
    match over_tcp {
        TcpFailed::Unresolved(why) => Why::Unresolved(why),
        TcpFailed::Unconnected(tcp) => Why::Blocked { udp, tcp: Words::new(tcp) },
        TcpFailed::Stalled => Why::Stalled { udp },
        TcpFailed::Certificate(certificate) => Why::NotItsCertificate { udp, certificate: Words::new(certificate) },
        tcp => Why::Unreachable { udp, tcp: Words::new(tcp.to_string()) },
    }
}

/// What the one lookup of a relay's name found: its addresses, or why it
/// found none.
pub(super) type Found = Result<Vec<IpAddr>, Words>;

/// `most` from now, and never past `by`.
pub(super) fn until(most: Duration, by: Option<Instant>) -> Instant {
    let until = Instant::now() + most;
    by.map_or(until, |by| by.min(until))
}

/// A relay's cached addresses, its port and its name, and when the place
/// a take-over is for is given up, if it is one.
#[derive(Clone, Copy)]
pub(super) struct Relays<'a> {
    pub cached: &'a Cached,
    pub port: u16,
    pub host: &'a str,
    pub by: Option<Instant>,
}

/// The addresses the relay has: its name's, or the address it is written
/// as, and that address through the network's NAT64 where this machine
/// reaches no IPv4 ([`synthesized`]). Looked for no longer than the
/// take-over can wait, or a TCP connection's patience, so a resolver that
/// never answers is said as a name with no address and holds up nothing.
async fn addresses(relays: Relays<'_>) -> Result<Vec<IpAddr>> {
    let host = relays.host;
    let by = relays.by.unwrap_or_else(|| Instant::now() + super::tcp::CONNECT_PATIENCE);
    let found = found_by(host, by, tokio::net::lookup_host((host, 0))).await?;
    let mut addresses: Vec<IpAddr> = found.map(|address| address.ip()).collect();
    addresses.extend(synthesized(relays, by).await);
    if addresses.is_empty() {
        bail!("{host} has no address");
    }
    Ok(addresses)
}

/// What `looking_up`, the system's lookup of `host`, found by `by`: a
/// lookup with no answer then is one that found nothing.
async fn found_by<I>(host: &str, by: Instant, looking_up: impl Future<Output = std::io::Result<I>>) -> Result<I> {
    let found = tokio::time::timeout_at(by, looking_up).await;
    let found = found.map_err(|_| anyhow!("looking up {host}: no answer in time"))?;
    found.with_context(|| format!("looking up {host}"))
}

/// A relay written as an IPv4 address, as this machine reaches it through
/// its network's NAT64 when it has no route for that address (an IPv6-only
/// network), looked for no later than `by`.
async fn synthesized(relays: Relays<'_>, by: Instant) -> Option<IpAddr> {
    let IpAddr::V4(v4) = relays.host.parse().ok()? else { return None };
    if race::has_route(v4.into()) {
        return None;
    }
    relays.cached.networks()?.synthesize(v4, by).await.map(IpAddr::V6)
}

#[cfg(test)]
mod tests;
