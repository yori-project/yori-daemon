//! QUIC over UDP to a relay: a handshake to each of its addresses at once
//! ([`race::first`]), within the relay's UDP patience, which runs from the
//! first handshake sent (a lookup of its name slow to answer that ends in
//! no address is said as that, never as silence); then, on the one that
//! finished, the stream the relay opens with its challenge, in the protocol
//! major the handshake settled by its application protocol name. What each
//! attempt came to is kept, so an answer one got (a refusal, a
//! certificate) is said even while another is still silent.
//!
//! Nothing a QUIC handshake that failed says is the relay's for certain:
//! a refusal comes in a packet anyone on the path can send, and a
//! certificate past its dates is shown before anything proves its key is
//! there. So only this machine's own setup failing, a name with no
//! address, or the relay saying which protocol majors it speaks once the
//! handshake has checked its certificate, ends the attempt; for anything
//! else TCP is tried too, where the relay's word comes inside TLS that
//! checked.

use super::cut::Cut;
use super::open::{Found, Opened, Outward, Relays, Transport, race, until};
use quinn::{ConnectionError, TransportErrorCode};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use yori_net::relay::{Why, Words};
use yori_relay_protocol::handshake::quic::{self, Accepting, Connecting};

/// How long a relay has, once its QUIC handshake is done, to open the
/// connection's stream: as long as it has to answer over TCP.
const STREAM_PATIENCE: Duration = Duration::from_secs(10);

/// What QUIC to a relay came to, when it gave no connection.
pub(super) enum UdpFailed {
    /// This machine's own setup failed, or the relay's name has no
    /// address: TCP is no use.
    Ends(Why),
    /// The relay, or something on the path to it, said this or nothing:
    /// TCP is tried.
    Unreached(Udp),
}

/// What UDP to a relay came to, when TCP is tried after it.
pub(super) enum Udp {
    /// The certificate shown is past its dates (or not yet good), or
    /// this machine's clock is wrong, and how.
    Expired(Words),
    /// Something answered, and the connection failed: in words.
    Answered(Words),
    /// Nothing answered, in words.
    Silent(Words),
}

/// QUIC to each of the relay's addresses this machine has a route to, at
/// once, from `outward`, checked with `tls`, within `patience` of the
/// first handshake sent and never past `relays.by`: the first to connect
/// is the one used; the addresses are those kept and those `lookup`, the
/// connection's one lookup of the relay's name, finds. With no time left
/// for it, before it starts or once the lookup answers, nothing is sent:
/// a handshake given up at once may still reach the relay and take a
/// place there, which the attempt over TCP after it would then find taken.
pub(super) async fn over_udp(
    relays: Relays<'_>,
    tls: &rustls::ClientConfig,
    outward: Outward<'_>,
    patience: Duration,
    lookup: impl Future<Output = Found>,
) -> Result<Opened, UdpFailed> {
    let Relays { cached, port, host, by } = relays;
    if until(patience, by) <= tokio::time::Instant::now() {
        return Err(chosen(Vec::new()));
    }
    let reaches = Reaches::of(outward);
    let attempt = |ip: IpAddr| handshake(SocketAddr::new(ip, port), tls.clone(), host, outward);
    let patience = race::Patience { most: patience, by };
    let raced = race::first(cached, lookup, |ip| reaches.reaches(ip), attempt, patience);
    let lost = match raced.await {
        Ok(connection) => return stream(connection).await,
        Err(lost) => lost,
    };
    match lost.unresolved {
        // Nothing was tried, and nothing can be: the name has no address.
        Some(why) if lost.failed.is_empty() && cached.addresses().is_empty() => {
            Err(UdpFailed::Ends(Why::Unresolved(why)))
        }
        _ => Err(chosen(lost.failed)),
    }
}

/// What QUIC came to when no attempt connected: the most telling of what
/// the attempts that finished said (this machine's own setup failing,
/// then a certificate past its dates, then any other answer, then
/// silence), or silence when none finished.
fn chosen(failed: Vec<UdpFailed>) -> UdpFailed {
    let rank = |failed: &UdpFailed| match failed {
        UdpFailed::Ends(_) => 0,
        UdpFailed::Unreached(Udp::Expired(_)) => 1,
        UdpFailed::Unreached(Udp::Answered(_)) => 2,
        UdpFailed::Unreached(Udp::Silent(_)) => 3,
    };
    let silence = || UdpFailed::Unreached(Udp::Silent(Words::new("no answer")));
    failed.into_iter().min_by_key(rank).unwrap_or_else(silence)
}

/// Which of the relay's addresses an endpoint can send to: one bound to
/// an IPv4 address only those of IPv4; one bound to one IPv6 address only
/// those of IPv6; one bound to every IPv6 address (which on Linux and
/// macOS takes IPv4 too) or a socket of its own, either family.
#[derive(Clone, Copy)]
enum Reaches {
    Ipv4Only,
    Ipv6Only,
    Both,
}

impl Reaches {
    fn of(outward: Outward<'_>) -> Reaches {
        match outward.local() {
            Some(local) if local.is_ipv4() => Reaches::Ipv4Only,
            Some(local) if !local.ip().is_unspecified() => Reaches::Ipv6Only,
            Some(_) | None => Reaches::Both,
        }
    }

    fn reaches(self, ip: IpAddr) -> bool {
        match self {
            Reaches::Ipv4Only => ip.is_ipv4(),
            Reaches::Ipv6Only => ip.is_ipv6(),
            Reaches::Both => true,
        }
    }
}

/// One QUIC handshake with the relay at `relay`, from the endpoint
/// `outward` gives.
async fn handshake(
    relay: SocketAddr,
    tls: rustls::ClientConfig,
    host: &str,
    outward: Outward<'_>,
) -> Result<quinn::Connection, UdpFailed> {
    let unsent = |why: String| UdpFailed::Unreached(Udp::Silent(Words::new(why)));
    let endpoint = match outward {
        Outward::On(outgoing) => outgoing.endpoint.clone(),
        Outward::Own => {
            let from: IpAddr =
                if relay.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
            let opened = quinn::Endpoint::client(SocketAddr::new(from, 0));
            opened.map_err(|e| unsent(format!("opening a UDP socket: {e}")))?
        }
    };
    quic::connect(&endpoint, relay, host, tls).await.map_err(|failed| match failed {
        Connecting::Setup(why) => UdpFailed::Ends(Why::Failed(Words::new(why))),
        Connecting::Start(e) => unsent(format!("starting the connection: {e}")),
        Connecting::Connection(e) => classified(e),
    })
}

/// What a QUIC connection to a relay that failed was: a refusal (QUIC's,
/// as the relay turns a connection away at a limit, or anything on the
/// path could), a certificate past its dates (this machine's TLS said
/// so), an answer of another kind, or no word in time (or an end of the
/// machine's own making).
fn classified(e: ConnectionError) -> UdpFailed {
    let words = Words::new(e.to_string());
    let expired = TransportErrorCode::crypto(rustls::AlertDescription::CertificateExpired.into());
    UdpFailed::Unreached(match &e {
        ConnectionError::ConnectionClosed(close) if close.error_code == TransportErrorCode::CONNECTION_REFUSED => {
            Udp::Answered(Words::new(REFUSED))
        }
        ConnectionError::TransportError(local) if local.code == expired => Udp::Expired(words),
        ConnectionError::TimedOut | ConnectionError::LocallyClosed | ConnectionError::CidsExhausted => {
            Udp::Silent(words)
        }
        _ => Udp::Answered(words),
    })
}

/// What a machine says of a QUIC refusal.
const REFUSED: &str = "it refused the connection, in a packet anything on the path could have sent";

/// The stream the relay opens on `connection`, its handshake done: the
/// relay answered over UDP, so one that doesn't come in time is said as an
/// answer, never as silence.
async fn stream(connection: quinn::Connection) -> Result<Opened, UdpFailed> {
    let (link, exported) = match tokio::time::timeout(STREAM_PATIENCE, quic::accept(&connection)).await {
        Ok(Ok(accepted)) => accepted,
        Ok(Err(not)) => return Err(not_accepted(not)),
        Err(_) => {
            let why = "its QUIC handshake finished, and it opened no stream in time";
            return Err(UdpFailed::Unreached(Udp::Answered(Words::new(why))));
        }
    };
    let cut = Some(Cut::Quic(connection));
    Ok(Opened { link, exported, transport: Transport::Udp, cut, from: None })
}

/// What a QUIC connection whose handshake finished and that gave no link
/// came to. The relay saying which protocol majors it speaks, none of them
/// this machine's, is its own word, inside TLS that checked: TCP would be
/// told the same. Anything else that answered may be cleared up over TCP.
fn not_accepted(not: Accepting) -> UdpFailed {
    let answered = |why: String| UdpFailed::Unreached(Udp::Answered(Words::new(why)));
    match not {
        Accepting::Connection(e) => classified(e),
        Accepting::Export => UdpFailed::Ends(Why::Failed(Words::new("the TLS session exported nothing"))),
        Accepting::NoMajorInCommon(majors) => UdpFailed::Ends(Why::NoMajorInCommon(majors)),
        Accepting::NotMajors(not) => answered(format!("it shares no protocol major with this machine, and {not}")),
        Accepting::Unsettled => answered("its QUIC handshake agreed on no protocol this machine offered".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(failed: &UdpFailed) -> &'static str {
        match failed {
            UdpFailed::Ends(_) => "ends",
            UdpFailed::Unreached(Udp::Expired(_)) => "expired",
            UdpFailed::Unreached(Udp::Answered(_)) => "answered",
            UdpFailed::Unreached(Udp::Silent(_)) => "silent",
        }
    }

    #[test]
    fn an_answer_any_attempt_got_is_said_over_silence() {
        let silent = || UdpFailed::Unreached(Udp::Silent(Words::new("no answer")));
        let answered = || UdpFailed::Unreached(Udp::Answered(Words::new("closed")));
        let expired = || UdpFailed::Unreached(Udp::Expired(Words::new("expired")));
        let setup = || UdpFailed::Ends(Why::Failed(Words::new("no TLS")));
        assert_eq!(case(&chosen(vec![answered(), silent()])), "answered");
        assert_eq!(case(&chosen(vec![silent(), answered()])), "answered");
        assert_eq!(case(&chosen(vec![answered(), expired(), silent()])), "expired");
        assert_eq!(case(&chosen(vec![expired(), setup()])), "ends");
        assert_eq!(case(&chosen(vec![silent()])), "silent");
        // None finished in time: silence.
        assert_eq!(case(&chosen(vec![])), "silent");
    }
}
