//! The protocol major, settled by the handshake's protocol name, for the
//! client protocol, pairing and moving alike:
//! the listener's order decides, so the newest major both ends speak wins
//! with no retry; a dialer that shares none settles on `yori-majors`, is
//! told the listener's majors (never its release) and names the machine
//! to update.

use crate::dialing::{Dialed, dialed_and_accepted};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use yori_net::DeviceKey;
use yori_net::quic::{
    ALPN, ALPN_1, ALPN_MAJORS, ALPN_MOVABLE, ALPN_MOVABLE_1, ALPN_MOVE, ALPN_MOVE_1, ALPN_PAIR, ALPN_PAIR_1, Alpn,
    DialError, Dialer, Listener, PAIR_CONNECTIONS, Timers,
};
use yori_net::tls::{self, Expect};
use yori_proto::major::{Major, Majors, SPOKEN};
use yori_proto::settle::majors::{MajorsFrame, encode_majors, read_majors};

const WAIT: Duration = Duration::from_secs(30);

fn listener(key: &DeviceKey) -> Listener {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    Listener::on(socket, key, Timers::default(), Arc::new(|_| {}), None).unwrap()
}

/// A handshake offering `offered`, in that order, to `listener`: the
/// connection and the name it settled on.
async fn offering(listener: &Listener, key: &DeviceKey, offered: &[&[u8]]) -> (quinn::Connection, Vec<u8>) {
    let (tls, _) = tls::client(&DeviceKey::generate().unwrap(), Expect::Key(key.public()), offered).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
    let connecting = endpoint.connect(listener.local_addr(), tls::SERVER_NAME).unwrap();
    let conn = timeout(WAIT, connecting).await.unwrap().unwrap();
    let data = conn.handshake_data().unwrap().downcast::<quinn::crypto::rustls::HandshakeData>().unwrap();
    (conn, data.protocol.unwrap())
}

#[tokio::test]
async fn the_listeners_order_decides_so_the_newest_major_both_speak_wins() {
    let key = DeviceKey::generate().unwrap();
    let listener = listener(&key);
    let cases: [(&[&[u8]], &[u8]); 9] = [
        // Legacy first in the dialer's offer, major 1 still chosen.
        (&[ALPN, ALPN_1, ALPN_MAJORS], ALPN_1),
        (&[ALPN_MOVABLE, ALPN, ALPN_MOVABLE_1, ALPN_1], ALPN_MOVABLE_1),
        (&[ALPN_PAIR, ALPN_PAIR_1, ALPN_MAJORS], ALPN_PAIR_1),
        (&[ALPN_MOVE, ALPN_MOVE_1, ALPN_MAJORS], ALPN_MOVE_1),
        // A dialer of 0.1.1, which offers no major: legacy.
        (&[ALPN_MOVABLE, ALPN], ALPN_MOVABLE),
        (&[ALPN_PAIR], ALPN_PAIR),
        (&[ALPN_MOVE], ALPN_MOVE),
        // `yori-majors` only when nothing else is shared.
        (&[ALPN_MAJORS, ALPN], ALPN),
        (&[b"yori/2", ALPN_MAJORS], ALPN_MAJORS),
    ];
    for (offered, chosen) in cases {
        let (conn, agreed) = offering(&listener, &key, offered).await;
        assert_eq!(agreed, chosen, "offering {:?}", names(offered));
        conn.close(0u32.into(), b"");
    }
}

fn names(offered: &[&[u8]]) -> Vec<String> {
    offered.iter().map(|n| String::from_utf8_lossy(n).into_owned()).collect()
}

#[tokio::test]
async fn a_listener_says_its_majors_on_yori_majors_unasked_and_never_its_release() {
    let key = DeviceKey::generate().unwrap();
    let listener = listener(&key);
    let (conn, _) = offering(&listener, &key, &[b"yori/2", ALPN_MAJORS]).await;
    // The listener opens the stream: the dialer sends nothing at all.
    let mut recv = timeout(WAIT, conn.accept_uni()).await.unwrap().unwrap();
    let frame = timeout(WAIT, read_majors(&mut recv)).await.unwrap().unwrap();
    assert_eq!(frame.majors, SPOKEN);
    assert_eq!(frame.release, "", "anyone may ask before proving a key: no release");
}

#[tokio::test]
async fn a_listener_closes_a_yori_majors_connection_without_waiting_on_its_dialer() {
    let key = DeviceKey::generate().unwrap();
    let listener = listener(&key);
    let (conn, _) = offering(&listener, &key, &[ALPN_MAJORS]).await;
    let closed = timeout(WAIT, conn.closed()).await.expect("the listener kept a connection its dialer never read");
    assert!(matches!(closed, quinn::ConnectionError::ApplicationClosed(_)), "{closed:?}");
}

#[tokio::test]
async fn strangers_asking_for_majors_from_one_address_never_stop_a_pairing() {
    let key = DeviceKey::generate().unwrap();
    let mut listener = listener(&key);
    // More than every pairing place, each from 127.0.0.1, held open and
    // never read.
    let mut asking = Vec::new();
    for _ in 0..PAIR_CONNECTIONS + 2 {
        asking.push(offering(&listener, &key, &[ALPN_MAJORS]).await);
    }
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let addresses = vec![listener.local_addr().to_string()];
    let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN_PAIR };
    let (dialed, arrived) = dialed_and_accepted(&dialer, &mut listener, to).await;
    assert_eq!((dialed.alpn(), arrived.alpn()), (Alpn::Pair(Major::One), Alpn::Pair(Major::One)));
    drop(asking);
}

#[tokio::test]
async fn a_dialer_that_shares_no_major_is_told_which_machine_to_update() {
    let studio = DeviceKey::generate().unwrap();
    let (at, answering) = newer_listener(&studio).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = timeout(WAIT, dialer.dial("studio", &[at], Expect::Key(studio.public()), ALPN)).await.unwrap();
    let Err(DialError::NoMajorShared(why)) = dialed else { panic!("no major shared: {dialed:?}") };
    assert_eq!(
        why,
        "studio speaks protocol majors 2 to 3, and this machine protocol majors 0 to 1: update this machine"
    );
    answering.abort();
}

/// A listener of a later release, which speaks protocol majors 2 to 3
/// alone: lists only `yori-majors` of this build's names, and says them
/// on the one connection it takes. Where it listens, and its task.
async fn newer_listener(key: &DeviceKey) -> (String, tokio::task::JoinHandle<()>) {
    let tls = tls::server(key, &[b"yori-movable/3", b"yori/3", ALPN_MAJORS]).unwrap();
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let endpoint = quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
    let at = endpoint.local_addr().unwrap().to_string();
    let answering = tokio::spawn(async move {
        let conn = endpoint.accept().await.unwrap().await.unwrap();
        let mut send = conn.open_uni().await.unwrap();
        let frame = MajorsFrame { majors: Majors { lowest: 2, highest: 3 }, release: String::new() };
        send.write_all(&encode_majors(&frame).unwrap()).await.unwrap();
        send.finish().unwrap();
        conn.closed().await;
    });
    (at, answering)
}

#[tokio::test]
async fn a_pairing_dial_offers_yori_majors_last_and_is_told_which_machine_to_update() {
    let studio = DeviceKey::generate().unwrap();
    let (at, answering) = newer_listener(&studio).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = timeout(WAIT, dialer.dial("studio", &[at], Expect::Key(studio.public()), ALPN_PAIR)).await.unwrap();
    let Err(DialError::NoMajorShared(why)) = dialed else { panic!("no major shared: {dialed:?}") };
    assert!(why.ends_with("update this machine"), "{why}");
    answering.abort();
}

/// A join dialed at a plain address that shares no major says that address
/// once, before the machine's own words.
#[tokio::test]
async fn a_join_at_an_address_sharing_no_major_says_the_address_once() {
    let studio = DeviceKey::generate().unwrap();
    let (at, answering) = newer_listener(&studio).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let code = yori_net::code::KeyCode::generate().unwrap();
    let joining = yori_net::join::Joining::begin(&dialer, std::slice::from_ref(&at), &code, "laptop");
    let Err(refused) = timeout(WAIT, joining).await.unwrap() else { panic!("joined") };
    assert_eq!(
        format!("{refused:#}"),
        format!(
            "can't reach the machine at {at}: the machine speaks protocol majors 2 to 3, and this machine protocol \
             majors 0 to 1: update this machine"
        )
    );
    answering.abort();
}

/// A dial on the client protocol offers major 1 first and settles it with
/// a listener of this build; a dialer of 0.1.1, offering legacy's name
/// alone, settles legacy with it.
#[tokio::test]
async fn a_dial_on_the_client_protocol_settles_major_1_and_one_of_0_1_1_legacy() {
    let key = DeviceKey::generate().unwrap();
    let mut listener = listener(&key);
    let this_build = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let of_0_1_1 = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).offering(&[ALPN]);
    let addresses = vec![listener.local_addr().to_string()];
    for (dialer, major) in [(&this_build, Major::One), (&of_0_1_1, Major::Legacy)] {
        let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN };
        let (dialed, arrived) = dialed_and_accepted(dialer, &mut listener, to).await;
        assert_eq!((dialed.alpn(), arrived.alpn()), (Alpn::Yori(major), Alpn::Yori(major)));
    }
    let dialer = this_build;
    let to = Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(key.public()), alpn: ALPN_PAIR };
    let (dialed, _) = dialed_and_accepted(&dialer, &mut listener, to).await;
    assert_eq!(dialed.alpn(), Alpn::Pair(Major::One), "pairing offers major 1 already");
}
