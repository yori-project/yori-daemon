//! The relay path over loopback: a dialer
//! reaches a listener through a real relay when no address of it
//! answers, and by whichever path finishes its handshake first when both
//! do; the key proved between the two machines decides, whatever the
//! relay does; the listener's limits count where the relay says a dialer
//! is; no relayed packet is bigger than a relay carries; the relay is
//! reached from the socket the direct traffic uses; and a dial through a
//! relay alone says what is true of a relay, and why it wasn't reached as
//! a case.

use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{Meddled, WAIT, on_loopback};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{
    ALPN, Connection, DialError, Dialer, Ended, HANDSHAKES_PER_ADDRESS, Listener, Remote, Through, Timers, Via,
    handshake_time,
};
use yori_net::relay::{Relay, Why};
use yori_relay_protocol::frame::MAX_PACKET;
use yori_test_relay::TestRelay;

/// A listener on 127.0.0.1, on loopback alone, its key, and what it
/// logged. Its networks are the test's ([`on_loopback`]), never the
/// machine's: a change of the machine's own networks while a test runs
/// would otherwise be in its log.
pub fn listener(timers: Timers) -> (Listener, DeviceKey, Arc<Mutex<Vec<String>>>) {
    let key = DeviceKey::generate().unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let log = lines.clone();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let l = Listener::on(socket, &key, timers, Arc::new(move |s| log.lock().unwrap().push(s)), None).unwrap();
    l.relay().tells(on_loopback());
    (l, key, lines)
}

/// Send `listener` to `relay`, and wait until it listens there.
pub async fn go_to(listener: &Listener, relay: impl Relay + 'static) {
    let at_relay = listener.relay();
    at_relay.go_to(Arc::new(relay));
    let mut listening = at_relay.listening();
    tokio::time::timeout(WAIT, listening.wait_for(|listening| *listening)).await.expect("never at the relay").unwrap();
}

pub fn through(relay: impl Relay + 'static, key: &DeviceKey) -> Through {
    Through { relay: Arc::new(relay), key: key.public() }
}

pub async fn accept(listener: &mut Listener) -> Connection {
    tokio::time::timeout(WAIT, listener.accept()).await.expect("nothing arrived").expect("the listener closed")
}

fn dialer() -> Dialer {
    Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
}

/// An address where a UDP socket is and nothing ever answers.
fn silent() -> (UdpSocket, Vec<String>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap().to_string();
    (socket, vec![address])
}

/// `bytes` written by `from` on a stream of its own arrive whole at `to`.
async fn carries(from: &Connection, to: &Connection, bytes: &[u8]) {
    let (mut send, _recv) = from.open_stream().await.unwrap();
    send.write_all(bytes).await.unwrap();
    send.shutdown().await.unwrap();
    let (_back, mut recv) = to.accept_stream(WAIT).await.unwrap();
    let mut got = Vec::new();
    tokio::time::timeout(WAIT, recv.read_to_end(&mut got)).await.expect("the bytes never came").unwrap();
    assert!(got == bytes, "what arrived isn't what was sent");
}

#[tokio::test]
async fn a_dialer_reaches_a_listener_through_a_relay_when_no_address_of_it_answers() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let laptop = DeviceKey::generate().unwrap();
    let dialer = Dialer::new(laptop.clone(), Timers::default());
    let (_nobody, addresses) = silent();

    let started = Instant::now();
    let dialed = dialer.dial_through("studio", &addresses, &through(relay.at(), &studio), ALPN).await.unwrap();
    assert!(started.elapsed() < handshake_time(), "the address that never answers wasn't waited out");
    let arrived = accept(&mut l).await;

    assert_eq!((dialed.via(), arrived.via()), (Via::Relayed, Via::Relayed));
    assert_eq!(dialed.peer(), studio.public());
    assert_eq!(arrived.peer(), laptop.public(), "the key the dialer proved to the listener");
    carries(&dialed, &arrived, b"hello").await;

    // With no address at all, too.
    let again = dialer.dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap();
    assert_eq!(again.via(), Via::Relayed);
}

#[tokio::test]
async fn of_a_direct_path_and_a_relay_the_first_handshake_to_finish_is_kept() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let direct = vec![l.local_addr().to_string()];

    // A relay that passes nothing: the direct path isn't held up by it.
    let passes_nothing = Meddled::new(relay.at());
    passes_nothing.meddling.sends.store(0, Ordering::Relaxed);
    let started = Instant::now();
    let dialed = dialer().dial_through("studio", &direct, &through(passes_nothing, &studio), ALPN).await.unwrap();
    assert!(started.elapsed() < handshake_time(), "the relay that passes nothing wasn't waited out");
    assert_eq!((dialed.via(), accept(&mut l).await.via()), (Via::Direct, Via::Direct));

    // A relay where nobody listens for the key: direct, as before.
    let elsewhere = TestRelay::start().await;
    let dialed = dialer().dial_through("studio", &direct, &through(elsewhere.at(), &studio), ALPN).await.unwrap();
    assert_eq!(dialed.via(), Via::Direct);
    drop(accept(&mut l).await);

    // Both work: one connection, by one of them, that carries bytes.
    let dialed = dialer().dial_through("studio", &direct, &through(relay.at(), &studio), ALPN).await.unwrap();
    let (mut send, _recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"either way").await.unwrap();
    // The path that lost may have arrived too, and is closed: the one
    // kept is the one the bytes come on.
    let mut got = [0u8; 10];
    loop {
        let arrived = accept(&mut l).await;
        let Ok((_back, mut recv)) = arrived.accept_stream(WAIT).await else { continue };
        recv.read_exact(&mut got).await.unwrap();
        assert_eq!(arrived.via(), dialed.via());
        break;
    }
    assert_eq!(&got, b"either way");
}

#[tokio::test]
async fn the_key_proved_between_the_machines_decides_whatever_the_relay_does() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;

    // The listener refuses a key it doesn't trust, and the dialer is
    // told why, through the relay.
    let dialed = dialer().dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap();
    accept(&mut l).await.refuse("this machine doesn't trust your key");
    let ended = tokio::time::timeout(WAIT, dialed.closed()).await.unwrap();
    assert_eq!(ended, Ended::Refused("this machine doesn't trust your key".into()));

    // A relay that passes the dial to another machine: that machine
    // can't prove the key dialed, and no connection is made.
    let (other, other_key, _) = listener(Timers::default());
    go_to(&other, relay.at()).await;
    let misled = Meddled::new(relay.at());
    *misled.meddling.dials_instead.lock().unwrap() = Some(other_key.public());
    let refused = dialer().dial_through("studio", &[], &through(misled, &studio), ALPN).await.unwrap_err();
    let DialError::WrongKey(why) = refused else { panic!("{refused:?}") };
    let passed =
        format!("passed this dial to a machine with key {}, not to studio", other_key.public().fingerprint().short());
    assert!(why.contains(&passed), "{why}");
}

#[tokio::test]
async fn a_relay_that_changes_packets_gets_nothing_through() {
    let relay = TestRelay::start().await;
    let timers = Timers { idle_timeout: Duration::from_secs(2), keepalive: Duration::from_millis(500) };
    let (mut l, studio, _) = listener(timers);
    go_to(&l, relay.at()).await;

    // From the first packet: no handshake finishes, and the listener is
    // handed nothing.
    let changing = Meddled::new(relay.at());
    changing.meddling.corrupts.store(true, Ordering::Relaxed);
    let impatient = Dialer::new(DeviceKey::generate().unwrap(), timers).patience(Duration::from_secs(2));
    let unreached = impatient.dial_through("studio", &[], &through(changing, &studio), ALPN).await.unwrap_err();
    // Nothing answered the handshake; or, on a machine so busy that
    // reaching the relay took all the dialer's patience, the relay didn't.
    assert!(matches!(unreached, DialError::NoAnswer(_) | DialError::Unreachable(_)), "{unreached:?}");

    // On a connection already made: what is changed never arrives as
    // anything, and the connection ends as one that hears nothing.
    let changing = Meddled::new(relay.at());
    let meddling = changing.meddling.clone();
    let honest = DeviceKey::generate().unwrap();
    let (dialer, through) = (Dialer::new(honest.clone(), timers), through(changing, &studio));
    let dialed = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert_eq!(arrived.peer(), honest.public(), "the first connection handed over is the honest one");
    meddling.corrupts.store(true, Ordering::Relaxed);
    let (mut send, _recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"changed on the way").await.unwrap();
    assert!(arrived.accept_stream(WAIT).await.is_err(), "a stream opened from changed packets");
    assert_eq!(tokio::time::timeout(WAIT, arrived.closed()).await.unwrap(), Ended::TimedOut);
    // The dialer still hears the listener, which by then has no such
    // connection and says so (QUIC's stateless reset), unless that is
    // lost and the dialer's own timeout ends it.
    let ended = tokio::time::timeout(WAIT, dialed.closed()).await.unwrap();
    assert!(matches!(ended, Ended::Lost(_) | Ended::TimedOut), "{ended:?}");
}

#[tokio::test]
async fn the_limits_count_where_the_relay_says_a_dialer_is() {
    let relay = TestRelay::start().await;
    let (mut l, studio, lines) = listener(Timers::default());
    // The listener's relay says the first five dialers are at one
    // address, and the sixth at another.
    let (one, another): (SocketAddr, SocketAddr) =
        ("203.0.113.7:4000".parse().unwrap(), "203.0.113.8:4000".parse().unwrap());
    let says = Meddled::new(relay.at());
    says.meddling.arrive_from.lock().unwrap().extend([one, one, one, one, one, another]);
    go_to(&l, says).await;

    // As many handshakes as one address may have in progress, each
    // stopped after its first packet.
    let mut stalled = Vec::new();
    for _ in 0..HANDSHAKES_PER_ADDRESS {
        let stalls = Meddled::new(relay.at());
        let meddling = stalls.meddling.clone();
        meddling.sends.store(1, Ordering::Relaxed);
        let through = through(stalls, &studio);
        stalled.push(tokio::spawn(async move { dialer().dial_through("studio", &[], &through, ALPN).await }));
        meddling.heard_a_packet().await;
    }

    // One more from that address is turned away, though it came by a
    // dial, and a stable address, of its own.
    let turned_away = dialer().dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap_err();
    assert!(matches!(turned_away, DialError::Busy(_)), "{turned_away:?}");
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("refused a connection from 203.0.113.7 (as its relay says): 4 handshakes"), "{said}");

    // One from another address gets in, and is known by that address.
    let dialed = dialer().dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert_eq!(arrived.remote(), Remote::Relayed { reported: Some(another) });
    assert_eq!(arrived.path().remote(), arrived.remote());
    // Never an address of the machine: nothing to dial, show or record.
    assert_eq!((arrived.remote().address(), dialed.remote().address()), (None, None));
    assert_eq!(dialed.remote(), Remote::Relayed { reported: None });
    drop(dialed);
    for dial in stalled {
        dial.abort();
    }
}

#[tokio::test]
async fn a_relayed_connection_sends_no_packet_bigger_than_a_relay_carries() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    let (listens, dials) = (Meddled::new(relay.at()), Meddled::new(relay.at()));
    let (listener_sent, dialer_sent) = (listens.meddling.clone(), dials.meddling.clone());
    go_to(&l, listens).await;
    let dialed = dialer().dial_through("studio", &[], &through(dials, &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;

    // Enough each way that a connection looking for a bigger path would
    // have tried one.
    let much: Vec<u8> = (0..512 << 10).map(|i| i as u8).collect();
    let (mut send, mut recv) = dialed.open_stream().await.unwrap();
    let to_listener = async {
        send.write_all(&much).await.unwrap();
        send.shutdown().await.unwrap();
    };
    let at_listener = async {
        let (mut back, mut got) = arrived.accept_stream(WAIT).await.unwrap();
        let mut there = Vec::new();
        got.read_to_end(&mut there).await.unwrap();
        back.write_all(&much).await.unwrap();
        back.shutdown().await.unwrap();
        // Kept until the dialer has read it all.
        (there, back)
    };
    let from_listener = async {
        let mut here = Vec::new();
        recv.read_to_end(&mut here).await.unwrap();
        here
    };
    let both_ways = async { tokio::join!(to_listener, at_listener, from_listener) };
    let ((), (there, _back), here) = tokio::time::timeout(4 * WAIT, both_ways).await.expect("the bytes never came");
    assert!(there == much && here == much, "what arrived isn't what was sent");

    // A handshake's first packet is exactly the most a relay carries.
    assert_eq!(dialer_sent.biggest_sent.load(Ordering::Relaxed), MAX_PACKET);
    assert!(listener_sent.biggest_sent.load(Ordering::Relaxed) <= MAX_PACKET);
}

#[tokio::test]
async fn a_dial_through_a_relay_alone_says_what_is_true_of_a_relay_not_of_a_router() {
    let relay = TestRelay::start().await;
    let studio = DeviceKey::generate().unwrap();
    let impatient = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).patience(Duration::from_secs(2));

    // Nobody listens there for studio's key: it is off, or lets nobody in
    // through its relay.
    let unreached = impatient.dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap_err();
    let why = unreached.to_string();
    assert!(why.starts_with(&format!("can't reach studio at the relay {}", relay.at().host())), "{why}");
    assert!(why.ends_with("studio is at its relay only while it runs and lets this device in through it"), "{why}");
    assert!(!why.contains("router") && !why.contains("UDP port"), "{why}");

    // With an address of its own tried too, the router in front of it is
    // what to look at.
    let (_nobody, addresses) = silent();
    let unreached =
        impatient.dial_through("studio", &addresses, &through(relay.at(), &studio), ALPN).await.unwrap_err();
    let why = unreached.to_string();
    assert!(why.contains("if it's behind a router, its UDP port"), "{why}");
}

#[tokio::test]
async fn a_dial_through_a_relay_alone_that_isnt_reached_carries_why_as_a_case() {
    let key = DeviceKey::generate().unwrap();
    // A pin of a certificate made here, as a relay showing it would have.
    let pin = yori_test_relay::certificates::Certificates::new().shown.pin;
    let at = |host: &str, port| yori_relay_client::RelayAt {
        host: host.to_string(),
        port,
        check: yori_relay_protocol::handshake::check::Check::Pinned(pin),
        udp_patience: Duration::from_millis(200),
    };
    let reached = async |at| {
        let (dialer, through) = (dialer(), through(at, &key));
        let dialing = dialer.dial_through("studio", &[], &through, ALPN);
        tokio::time::timeout(4 * WAIT, dialing).await.expect("the dial never ended").unwrap_err()
    };

    // A name with no address.
    let unnamed = reached(at("relay.yori.invalid", 443)).await;
    let DialError::RelayUnreached { failed, .. } = &unnamed else { panic!("{unnamed:?}") };
    assert!(matches!(failed.why, Why::Unresolved(_)), "{unnamed:?}");

    // A port where UDP is silent and TCP refused (bound, not listening):
    // neither got through. TCP's port is the OS's pick, and one whose UDP
    // was taken meanwhile is let go for another.
    let (_silent, _refusing, port) = (0..16)
        .find_map(|_| {
            let refusing = tokio::net::TcpSocket::new_v4().unwrap();
            refusing.bind("127.0.0.1:0".parse().unwrap()).unwrap();
            let port = refusing.local_addr().unwrap().port();
            UdpSocket::bind(("127.0.0.1", port)).ok().map(|silent| (silent, refusing, port))
        })
        .expect("no port was free for UDP where TCP's was");
    let blocked = reached(at("127.0.0.1", port)).await;
    let DialError::RelayUnreached { failed, .. } = &blocked else { panic!("{blocked:?}") };
    assert!(matches!(failed.why, Why::Blocked { .. }), "{blocked:?}");
    assert!(blocked.to_string().contains("neither UDP nor TCP to the relay 127.0.0.1 got through"), "{blocked}");
}
