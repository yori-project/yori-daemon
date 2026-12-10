//! Pairing across protocol majors over real QUIC on loopback: a machine
//! that speaks only legacy's `yori-pair` (as 0.1.1 does) pairs with this
//! build either way round, in legacy; and a hello at a pairing version from
//! before 0.1.1 is refused in words that say which machine to update.
//! Between two of this build pairing goes in major 1 (`pair.rs`).

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use yori_net::pair::{self, EXPORTED, EXPORTER_LABEL, Msg, Session, Side, Wire};
use yori_net::quic::{ALPN, ALPN_MOVABLE, ALPN_MOVE, ALPN_PAIR, Alpn, Dialer, Listener, Timers};
use yori_net::tls::{self, Expect};
use yori_net::{DeviceKey, Secret};
use yori_proto::major::Major;

const WAIT: Duration = Duration::from_secs(10);

/// The names 0.1.1 listens on: no major among them.
const LISTED_BY_0_1_1: [&[u8]; 4] = [ALPN_MOVABLE, ALPN, ALPN_PAIR, ALPN_MOVE];

#[tokio::test]
async fn a_dialer_that_speaks_only_legacy_pairs_with_this_listener_in_legacy() {
    yori_proto::timers::use_short();
    let (studio, mut listener) = this_listener();
    let laptop = DeviceKey::generate().unwrap();
    let dialed = legacy_dials(&laptop, listener.local_addr(), &studio).await;
    let (send, recv) = dialed.open_bi().await.unwrap();
    let mut d = Wire::new(Major::Legacy, recv, send);
    // A stream is announced to the other end by its first bytes.
    d.send(&Msg::Confirm(true)).await.unwrap();
    let arrived = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    assert_eq!(arrived.alpn(), Alpn::Pair(Major::Legacy), "0.1.1 offers no major");
    let (send, recv) = arrived.accept_stream(WAIT).await.unwrap();
    let mut a = Wire::new(arrived.major().unwrap(), recv, send);
    assert_eq!(a.recv().await.unwrap(), Msg::Confirm(true));
    let laptop_sees = Session::new(laptop.public(), studio.public(), exported(&dialed)).unwrap();
    let studio_sees = Session::of(&arrived, Side::Accepter, studio.public()).unwrap();
    let (l, s) = tokio::join!(
        pair::exchange(Side::Dialer, &laptop_sees, &mut d),
        pair::exchange(Side::Accepter, &studio_sees, &mut a)
    );
    assert_eq!(l.unwrap(), s.unwrap());
}

#[tokio::test]
async fn this_dialer_pairs_with_a_listener_that_speaks_only_legacy_in_legacy() {
    yori_proto::timers::use_short();
    let studio = DeviceKey::generate().unwrap();
    let server = legacy_listener(&studio);
    let at = [server.local_addr().unwrap().to_string()];
    let accepting = tokio::spawn(async move {
        let conn = server.accept().await.unwrap().await.unwrap();
        (server, conn)
    });
    let laptop = DeviceKey::generate().unwrap();
    let dialer = Dialer::new(laptop.clone(), Timers::default());
    let dialed = dialer.dial("studio", &at, Expect::Key(studio.public()), ALPN_PAIR).await.unwrap();
    assert_eq!(dialed.alpn(), Alpn::Pair(Major::Legacy), "the newest major both speak");
    let (send, recv) = dialed.open_stream().await.unwrap();
    let mut d = Wire::new(dialed.major().unwrap(), recv, send);
    d.send(&Msg::Confirm(true)).await.unwrap();
    let (_server, arrived) = timeout(WAIT, accepting).await.unwrap().unwrap();
    let (send, recv) = timeout(WAIT, arrived.accept_bi()).await.unwrap().unwrap();
    let mut a = Wire::new(Major::Legacy, recv, send);
    assert_eq!(a.recv().await.unwrap(), Msg::Confirm(true));
    let laptop_sees = Session::of(&dialed, Side::Dialer, laptop.public()).unwrap();
    let studio_sees = Session::new(laptop.public(), studio.public(), exported(&arrived)).unwrap();
    let (l, s) = tokio::join!(
        pair::exchange(Side::Dialer, &laptop_sees, &mut d),
        pair::exchange(Side::Accepter, &studio_sees, &mut a)
    );
    assert_eq!(l.unwrap(), s.unwrap());
}

#[tokio::test]
async fn a_hello_at_a_pairing_version_from_before_0_1_1_is_refused_saying_which_machine_to_update() {
    yori_proto::timers::use_short();
    let (studio, mut listener) = this_listener();
    let dialed = legacy_dials(&DeviceKey::generate().unwrap(), listener.local_addr(), &studio).await;
    let (mut send, recv) = dialed.open_bi().await.unwrap();
    // Legacy's `Hello` at pairing version 2, to pair, every text empty and
    // no addresses: postcard writes its variant, the version, the purpose's
    // variant and `both`, and each text and list's length.
    let hello = [0, 2, 0, 0, 0, 0, 0];
    send.write_all(&[&(hello.len() as u32).to_be_bytes()[..], &hello].concat()).await.unwrap();
    let arrived = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let (a_send, a_recv) = arrived.accept_stream(WAIT).await.unwrap();
    let mut a = Wire::new(arrived.major().unwrap(), a_recv, a_send);
    let why = format!("{:#}", a.recv().await.unwrap_err());
    let mut d = Wire::new(Major::Legacy, recv, send);
    let Msg::Refused(told) = d.recv().await.unwrap() else { panic!("not refused") };
    for words in [&why, &told] {
        assert!(words.contains("speaks pairing version 2"), "{words}");
        assert!(words.contains("update yori on the device that dialed"), "{words}");
    }
}

/// A machine of this build: its key, and its listener on loopback.
fn this_listener() -> (DeviceKey, Listener) {
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    (key.clone(), Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap())
}

/// `from` dials `to`, which holds `key`, offering legacy's `yori-pair`
/// alone, as 0.1.1 does.
async fn legacy_dials(from: &DeviceKey, to: SocketAddr, key: &DeviceKey) -> quinn::Connection {
    let (tls, _) = tls::client(from, Expect::Key(key.public()), &[ALPN_PAIR]).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
    timeout(WAIT, endpoint.connect(to, tls::SERVER_NAME).unwrap()).await.unwrap().unwrap()
}

/// A listener of 0.1.1, holding `key`, on loopback: its names, no major
/// among them.
fn legacy_listener(key: &DeviceKey) -> quinn::Endpoint {
    let crypto =
        quinn::crypto::rustls::QuicServerConfig::try_from(tls::server(key, &LISTED_BY_0_1_1).unwrap()).unwrap();
    let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap()
}

/// What pairing exports from `conn`'s TLS session, as both ends do.
fn exported(conn: &quinn::Connection) -> Secret<[u8; EXPORTED]> {
    let mut out = [0u8; EXPORTED];
    conn.export_keying_material(&mut out, EXPORTER_LABEL, b"").unwrap();
    Secret::new(out)
}
