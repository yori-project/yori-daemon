//! How a machine tries a relay: an address of each kind
//! at once, over UDP and over TCP, so a refusal at one is said though the
//! other never answers, and a path that drops everything never keeps the
//! other from being used; nothing said over UDP that anything on the
//! path could say (a refusal, a certificate past its dates) keeps a
//! machine from TCP; and a QUIC handshake that finished is UDP answering,
//! however late the relay's stream comes after it.

use crate::support::answering::{Answers, answering};
use crate::support::{at, at_behind_blocked_udp, machine};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use yori_net::DeviceKey;
use yori_net::relay::Why;
use yori_relay_client::by_hand::{Outward, open, open_to};
use yori_relay_client::{RelayAt, Transport, UDP_PATIENCE, connect};
use yori_relay_protocol::Pin;
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::major::{SPOKEN, quic_names};
use yori_test_relay::TestRelay;
use yori_test_relay::certificates::{Certificates, NAME};
use yori_test_relay::waiting::WAIT;

/// IPv6's loopback first, as a name's lookup often gives it, then IPv4's.
fn both_kinds() -> [IpAddr; 2] {
    [Ipv6Addr::LOCALHOST.into(), "127.0.0.1".parse().unwrap()]
}

#[tokio::test]
async fn a_refusal_over_udp_at_one_address_is_said_though_the_other_kind_never_answers() {
    // The relay at 127.0.0.1 takes one connection and refuses the next; at
    // ::1 that port is silent; TCP is refused at 127.0.0.1.
    let make = async || {
        let (relay, refusing) = TestRelay::where_tcp_is_closed("[relay]\nconnections = 1\n").await;
        let port = relay.udp_addr().port();
        (relay, refusing, port)
    };
    let (relay, _refusing, _silent) = beside_on_v6(make, silent_udp).await;
    let _first = machine(&relay).await;
    let (at, addresses) = (RelayAt { udp_patience: 2 * UDP_PATIENCE, ..at(&relay) }, both_kinds());
    let opening = open_to(&at, &addresses, Outward::Own);
    let why = tokio::time::timeout(4 * WAIT, opening).await.unwrap().err().expect("a full relay was opened");
    let Why::Unreachable { udp, .. } = why else { panic!("{why:?}") };
    assert!(udp.to_string().contains("refused the connection"), "{udp}");
}

#[tokio::test]
async fn what_a_box_on_the_path_answers_over_udp_never_keeps_a_machine_from_tcp() {
    // At the relay's port, something answers UDP in its stead: it refuses
    // every connection, as the relay does when it is busy, or shows a
    // certificate of the relay's name past its dates. TCP there is the
    // relay, which takes the machine.
    for answers in [Answers::Refusing, Answers::Expired] {
        let (relay, _box) = behind_a_box_answering_udp(answers).await;
        let at = RelayAt {
            host: NAME.to_string(),
            port: relay.tcp_addr().port(),
            check: Check::Roots(relay.certificates.roots()),
            udp_patience: WAIT,
        };
        let key = DeviceKey::generate().unwrap();
        let reached = tokio::time::timeout(2 * WAIT, connect(&at, &key)).await.expect("TCP was never tried");
        let (connection, _events) = reached.map_err(|e| format!("{answers:?}: {e}")).unwrap();
        assert_eq!(connection.transport(), Transport::Tcp, "{answers:?}");
    }
}

/// A relay whose TCP is at the port where a box answers UDP as `answers`
/// says, and the box.
async fn behind_a_box_answering_udp(answers: Answers) -> (TestRelay, quinn::Endpoint) {
    for _ in 0..16 {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let Ok(relay) = TestRelay::with_tcp_at(socket.local_addr().unwrap().port()).await else { continue };
        let answering = answering(socket, &relay.certificates, answers);
        return (relay, answering);
    }
    panic!("no port was free for both a box's UDP and the relay's TCP");
}

#[tokio::test]
async fn over_tcp_an_address_of_each_kind_is_tried_at_once() {
    // UDP gets no answer at either address. TCP to ::1 is dropped (its
    // listener's queue is full), and at 127.0.0.1 is the relay: a machine
    // that tried them one after another would spend its patience on ::1.
    let make = async || {
        let (relay, silent) = TestRelay::where_udp_is_blocked().await;
        let port = relay.tcp_addr().port();
        (relay, silent, port)
    };
    let on_v6 = |port| Some((silent_udp(port)?, dropping_tcp(port)?));
    let (relay, _silent, _on_v6) = beside_on_v6(make, on_v6).await;
    let (at, addresses) = (at_behind_blocked_udp(&relay), both_kinds());
    let opening = open_to(&at, &addresses, Outward::Own);
    let opened = tokio::time::timeout(WAIT, opening).await.expect("TCP waited on the address that drops everything");
    let opened = opened.map_err(|why| format!("{why:?}")).unwrap();
    assert_eq!(opened.transport, Transport::Tcp);
}

#[tokio::test]
async fn a_quic_handshake_whose_stream_comes_late_is_udp_answering() {
    let (at, pin, _serving) = slow_to_open_its_stream(UDP_PATIENCE + Duration::from_millis(500)).await;
    let at = RelayAt {
        host: "127.0.0.1".to_string(),
        port: at.port(),
        check: Check::Pinned(pin),
        udp_patience: UDP_PATIENCE,
    };
    let opened = tokio::time::timeout(WAIT, open(&at, Outward::Own)).await.expect("the stream was never waited for");
    let opened = opened.map_err(|why| format!("{why:?}")).unwrap();
    assert_eq!(opened.transport, Transport::Udp);
}

/// What `make` makes (a relay, what holds its ports, and the port a
/// machine reaches it at), with what `on_v6` holds at that port on ::1:
/// made again when ::1 has that port taken.
async fn beside_on_v6<R, H, V>(make: impl AsyncFn() -> (R, H, u16), on_v6: impl Fn(u16) -> Option<V>) -> (R, H, V) {
    for _ in 0..16 {
        let (relay, held, port) = make().await;
        if let Some(beside) = on_v6(port) {
            return (relay, held, beside);
        }
    }
    panic!("no port was free on ::1 beside the relay's");
}

/// A UDP socket on ::1 at `port` that never answers; none when the port
/// is taken there.
fn silent_udp(port: u16) -> Option<UdpSocket> {
    UdpSocket::bind((Ipv6Addr::LOCALHOST, port)).ok()
}

/// A TCP listener on ::1 at `port` whose queue is full, so it drops every
/// connection asked of it, and the connection that fills it; none when
/// the port is taken there.
fn dropping_tcp(port: u16) -> Option<(tokio::net::TcpListener, std::net::TcpStream)> {
    let socket = tokio::net::TcpSocket::new_v6().ok()?;
    socket.bind(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port)).ok()?;
    // A queue of none takes one connection, then drops the rest.
    let listener = socket.listen(0).ok()?;
    let filling = std::net::TcpStream::connect((Ipv6Addr::LOCALHOST, port)).ok()?;
    Some((listener, filling))
}

/// A QUIC server on 127.0.0.1 that finishes each handshake and opens the
/// relay's stream only `after` it, saying a byte on it: where it listens,
/// and the pin a machine knows it by.
async fn slow_to_open_its_stream(after: Duration) -> (SocketAddr, Pin, JoinHandle<()>) {
    let made = Certificates::new().shown;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.certificate_der()], made.key_der())
        .unwrap();
    tls.alpn_protocols = quic_names(&SPOKEN);
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let endpoint = quinn::Endpoint::server(server, "127.0.0.1:0".parse().unwrap()).unwrap();
    let at = endpoint.local_addr().unwrap();
    let serving = tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            tokio::spawn(async move {
                let Ok(connection) = incoming.await else { return };
                tokio::time::sleep(after).await;
                let Ok((mut send, _receive)) = connection.open_bi().await else { return };
                let _ = send.write_all(&[0]).await;
                connection.closed().await;
            });
        }
    });
    (at, made.pin, serving)
}
