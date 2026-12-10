//! Why a machine reaches no relay, told apart by its case ([`Why`]) and said
//! truthfully: a proxy that ends the machine's TLS and reads it (the relay
//! doesn't take a proof bound to the proxy's TLS, or the relay's pin doesn't
//! check); a certificate that isn't the one given, which over TCP alone may be
//! either that or a relay whose pin changed; one past its dates, or a
//! clock that is wrong, never said over a certificate over TCP that isn't
//! the relay's; a name with no address; a network that lets
//! nothing out; a TCP connection taken (by the relay or something on the
//! way) and nothing said; and a refusal over UDP that TCP couldn't
//! confirm, said as what it is: never a network that lets nothing out,
//! and never the relay busy, which only the relay's own word over TCP
//! says.

use crate::support::answering::{Answers, answering};
use crate::support::{at, at_behind_blocked_udp, machine};
use rustls::pki_types::ServerName;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::task::JoinHandle;
use yori_net::DeviceKey;
use yori_net::relay::{ConnectFailed, Why};
use yori_relay_client::{RelayAt, connect};
use yori_relay_protocol::handshake::check::{self, Check};
use yori_relay_protocol::upgrade::ALPN;
use yori_test_relay::certificates::{Certificates, NAME};
use yori_test_relay::waiting::WAIT;
use yori_test_relay::{Options, TestRelay};

/// A proxy that reads encrypted traffic, in front of `relay`: it ends
/// each machine's TLS with a certificate of its own for the relay's name
/// (under the authority the test's machines trust), and passes what it
/// reads on in TLS of its own to the relay. Where it listens.
async fn reading_proxy(relay: &TestRelay) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let own = relay.certificates.another();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![own.certificate_der()], own.key_der())
        .unwrap();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let onward = tokio_rustls::TlsConnector::from(Arc::new(
        check::tls(&Check::Roots(relay.certificates.roots()), vec![ALPN.to_vec()]).unwrap(),
    ));
    let relay_at = relay.tcp_addr();
    let reading = tokio::spawn(async move {
        loop {
            let (machine, _) = listener.accept().await.unwrap();
            let (acceptor, onward) = (acceptor.clone(), onward.clone());
            tokio::spawn(async move {
                let Ok(mut machine) = acceptor.accept(machine).await else { return };
                let relay = TcpStream::connect(relay_at).await.unwrap();
                let mut relay = onward.connect(ServerName::try_from(NAME).unwrap(), relay).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut machine, &mut relay).await;
            });
        }
    });
    (at, reading)
}

/// Why a machine with a new key reaches no relay at `at`.
async fn failed(at: &RelayAt) -> ConnectFailed {
    let reached = tokio::time::timeout(4 * WAIT, connect(at, &DeviceKey::generate().unwrap())).await.unwrap();
    reached.err().expect("the machine reached a relay")
}

/// A port where UDP never answers, and what holds it: a UDP socket that
/// says nothing, and a TCP socket bound and not listening, so TCP to it is
/// refused until the test listens on it. TCP's port is the OS's pick, and
/// one whose UDP was taken meanwhile is let go for another.
fn silent_port() -> (std::net::UdpSocket, TcpSocket, u16) {
    for _ in 0..16 {
        let tcp = TcpSocket::new_v4().unwrap();
        tcp.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = tcp.local_addr().unwrap().port();
        if let Ok(silent) = std::net::UdpSocket::bind(("127.0.0.1", port)) {
            return (silent, tcp, port);
        }
    }
    panic!("no port was free for UDP where TCP's was");
}

/// The relay as a machine knows it at `port` on loopback, by a pin no
/// relay has, giving UDP a fifth of a second.
fn at_loopback(port: u16) -> RelayAt {
    RelayAt {
        host: "127.0.0.1".to_string(),
        port,
        check: Check::Pinned(another_pin()),
        udp_patience: Duration::from_millis(200),
    }
}

/// A pin no relay here has.
fn another_pin() -> yori_relay_protocol::Pin {
    Certificates::new().shown.pin
}

#[tokio::test]
async fn a_machine_behind_a_proxy_that_reads_its_traffic_says_so() {
    let relay = TestRelay::start().await;
    let (proxy, _reading) = reading_proxy(&relay).await;
    let at = |check| RelayAt { host: NAME.to_string(), port: proxy.port(), check, udp_patience: Duration::ZERO };

    // Its system trusts the proxy's certificate: the TLS is the proxy's,
    // and the relay doesn't take a proof bound to it.
    let trusting = failed(&at(Check::Roots(relay.certificates.roots()))).await;
    assert!(matches!(trusting.why, Why::Intercepted), "{trusting}");
    assert!(trusting.to_string().starts_with("something on this network reads encrypted traffic;"), "{trusting}");
    // It knows the relay by its pin: the proxy's certificate never checks,
    // which over TCP alone is either cause.
    let pinning = failed(&at(Check::Pinned(relay.pin()))).await;
    assert!(matches!(pinning.why, Why::NotItsCertificate { .. }), "{pinning}");
    assert_eq!(relay.counts().await.connections, 0);
}

#[tokio::test]
async fn a_wrong_pin_over_tcp_alone_says_both_causes_and_with_udp_says_it_is_the_relay() {
    // UDP gives no answer, and the relay over TCP has another pin: the
    // network may read the traffic, or the relay's key changed.
    let (relay, _silent) = TestRelay::where_udp_is_blocked().await;
    let tcp_alone = RelayAt { check: Check::Pinned(another_pin()), ..at_behind_blocked_udp(&relay) };
    let said = failed(&tcp_alone).await;
    assert!(matches!(said.why, Why::NotItsCertificate { .. }), "{said}");
    let words = said.to_string();
    assert!(words.contains("reads encrypted traffic, or the relay isn't the one given"), "{words}");
    assert!(!words.starts_with("something on this network reads encrypted traffic;"), "{words}");

    // Over UDP it answered with the same certificate: the relay as given.
    let relay = TestRelay::start().await;
    let said = failed(&RelayAt { check: Check::Pinned(another_pin()), ..at(&relay) }).await;
    assert!(matches!(said.why, Why::Unreachable { .. }), "{said}");
}

#[tokio::test]
async fn a_machine_whose_network_lets_nothing_out_to_the_relay_is_told_so_plainly() {
    let (_silent, _refusing, port) = silent_port();
    let said = failed(&at_loopback(port)).await;
    assert!(matches!(said.why, Why::Blocked { .. }), "{said}");
    assert!(said.to_string().contains("doesn't go through web proxies"), "{said}");
}

#[tokio::test]
async fn a_refusal_over_udp_alone_is_said_as_it_is_never_as_a_network_that_lets_nothing_out() {
    // It takes one connection; the next is refused over UDP. TCP at that
    // port is refused too: both transports failed, but one was answered.
    let (relay, _refusing) = TestRelay::where_tcp_is_closed("[relay]\nconnections = 1\n").await;
    let _first = machine(&relay).await;
    let said = failed(&at(&relay)).await;
    assert!(matches!(said.why, Why::Unreachable { .. }), "{said}");
    let words = said.to_string();
    assert!(words.contains("over UDP, it refused the connection, in a packet anything on the path"), "{words}");
}

#[tokio::test]
async fn a_relay_whose_name_has_no_address_says_so_over_udp_and_over_tcp_alone() {
    // Over TCP alone it is TCP that looks the name up.
    let over_udp = RelayAt { host: "relay.yori.invalid".to_string(), ..at_loopback(443) };
    let over_tcp = RelayAt { udp_patience: Duration::ZERO, ..over_udp.clone() };
    for at in [over_udp, over_tcp] {
        let said = failed(&at).await;
        assert!(matches!(said.why, Why::Unresolved(_)), "{said}");
        assert!(said.to_string().starts_with("the relay's name relay.yori.invalid has no address"), "{said}");
    }
}

#[tokio::test]
async fn a_relay_whose_certificate_has_expired_says_so_and_that_the_clock_may_be_wrong() {
    // Its TCP is on a port of its own, so what UDP says is all a machine
    // that knows it by its UDP port hears.
    let made = Certificates::new();
    let relay = with_an_expired_certificate(&made).await;
    let check = || Check::Roots(made.roots());
    let over_udp =
        RelayAt { host: NAME.to_string(), port: relay.udp_addr().port(), check: check(), udp_patience: WAIT };
    let over_tcp =
        RelayAt { port: relay.tcp_addr().port(), udp_patience: Duration::ZERO, check: check(), ..over_udp.clone() };
    for at in [over_udp, over_tcp] {
        let said = failed(&at).await;
        assert!(matches!(said.why, Why::Expired(_)), "{said}");
        assert!(
            said.to_string().contains("has expired (or isn't good yet), or this machine's clock is wrong"),
            "{said}"
        );
    }
}

/// A relay on 127.0.0.1 that shows a certificate under `made`'s
/// authority whose dates are past (a relay shows what it is given, with no
/// look at its dates), its TCP on a port apart from its UDP.
async fn with_an_expired_certificate(made: &Certificates) -> TestRelay {
    for _ in 0..16 {
        // A port free for TCP a moment ago: another is tried if it was
        // taken meanwhile.
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let options = Options { tcp_at: Some(tcp), shown: Some(made.expired()), ..Options::default() };
        if let Ok(relay) = TestRelay::try_with(options).await {
            return relay;
        }
    }
    panic!("no port was free for the relay's TCP");
}

#[tokio::test]
async fn a_relay_that_takes_tcp_and_says_nothing_has_stalled() {
    // UDP never answers; TCP is taken, and nothing is ever said on it.
    let (_silent, tcp, port) = silent_port();
    let taking = tcp.listen(16).unwrap();
    let holding = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            held.push(taking.accept().await.unwrap());
        }
    });
    let said = failed(&at_loopback(port)).await;
    assert!(matches!(said.why, Why::Stalled { .. }), "{said}");
    // The relay, or a box on the path to it: the machine can't tell which.
    let words = said.to_string();
    assert!(words.contains(", or something on the path to it, took this machine's TCP connection"), "{words}");
    assert!(words.contains("and then said nothing in time"), "{words}");
    holding.abort();
}

#[tokio::test]
async fn a_certificate_past_its_dates_over_udp_never_hides_one_that_isnt_the_relays_over_tcp() {
    // At one port, over UDP something shows a certificate of the relay's
    // name past its dates, and over TCP one that the machine's roots don't
    // vouch for, as a network that reads traffic with a certificate of its
    // own does. Neither is said over the other: the machine says both.
    let made = Certificates::new();
    let (port, _answering, _showing) = expired_over_udp_and_untrusted_over_tcp(&made).await;
    let at = RelayAt { host: NAME.to_string(), port, check: Check::Roots(made.roots()), udp_patience: WAIT };
    let said = failed(&at).await;
    let Why::Unreachable { udp, tcp } = &said.why else { panic!("{said}") };
    assert!(udp.to_string().contains("certificate expired"), "{said}");
    assert!(tcp.to_string().contains("invalid peer certificate"), "{said}");
}

/// A port on 127.0.0.1 where a box answers QUIC with a certificate under
/// `made`'s authority past its dates, and a TLS server over TCP shows a
/// certificate under another authority; and what holds each.
async fn expired_over_udp_and_untrusted_over_tcp(made: &Certificates) -> (u16, quinn::Endpoint, JoinHandle<()>) {
    for _ in 0..16 {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await else { continue };
        let answering = answering(socket, made, Answers::Expired);
        return (port, answering, tokio::spawn(show_another_authoritys(listener)));
    }
    panic!("no port was free for both UDP and TCP");
}

/// Take every TCP connection to `listener` and show it, in TLS, a
/// certificate for the relay's name under an authority of its own.
async fn show_another_authoritys(listener: TcpListener) {
    let other = Certificates::new().shown;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![other.certificate_der()], other.key_der())
        .unwrap();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    loop {
        let (machine, _) = listener.accept().await.unwrap();
        let acceptor = acceptor.clone();
        tokio::spawn(async move { drop(acceptor.accept(machine).await) });
    }
}
