//! A machine that moves to another network while sessions run through
//! its relay: its connection to the
//! relay is taken over from where it is now, a listener's and a dialer's
//! alike, and every session through it goes on without losing a key
//! typed. The relay sees a new connection, with ids of its own: nothing of
//! the old one leaves the new network. A take-over lost before its machine
//! heard the relay's answer, or left behind by a further move, is made
//! again from where the machine is then, and nothing ends.

use crate::direct_pair::Told;
use crate::host::{Host, address};
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, until, until_it};
use crate::relayed::{accept, go_to, through};
use crate::typing::Typing;
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Listener, Timers};
use yori_relay_client::RelayAt;
use yori_test_relay::TestRelay;

/// Longer than any test runs: a relay reached with this much patience for
/// its UDP is never tried over TCP.
const UDP_ONLY: std::time::Duration = std::time::Duration::from_secs(3600);

/// How many bytes the relay's connection ids are (quinn's own).
const RELAY_ID: usize = 8;

/// The machine moves from `from` to `to`: it has `to` first, then loses
/// `from`, and its own addresses, as `here` lists them, say so.
fn moves(host: &Host, here: &Told, from: IpAddr, to: IpAddr) {
    host.adds(to);
    host.removes(from);
    here.are(&[SocketAddr::new(to, 1)]);
}

/// The ports of the sockets `host` sent to `relay` from `from` on.
fn ports_used(host: &Host, relay: SocketAddr, from: IpAddr) -> HashSet<u16> {
    host.sent().into_iter().filter(|sent| sent.to == relay && sent.from == from).map(|sent| sent.port).collect()
}

/// The ids the packets `host` sent to `relay` from `from` went to.
fn ids_sent(host: &Host, relay: SocketAddr, from: IpAddr) -> HashSet<Vec<u8>> {
    let sent = host.sent().into_iter().filter(|sent| sent.to == relay && sent.from == from);
    sent.filter_map(|sent| sent.short_header_id(RELAY_ID)).collect()
}

/// A connection through `relay` to `listener`, whose key is `key`, from
/// `dialer`, with numbers typed through it: both ends, and the typing.
async fn typing_through(
    relay: &TestRelay,
    listener: &mut Listener,
    key: &DeviceKey,
    dialer: &Dialer,
) -> (Connection, Connection, Typing) {
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), key), ALPN).await.unwrap();
    let (mut send, _) = dialed.open_stream().await.unwrap();
    // A stream the other end hears of once something is written on it.
    send.write_all(b"hello").await.unwrap();
    let arrived = accept(listener).await;
    let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let typing = Typing::start(send, recv);
    typing.reads_past(20).await;
    (dialed, arrived, typing)
}

/// What a move from the first network to the second must leave
/// ([`after_the_moves`]): the relay handed the place over once.
async fn after_the_move(relay: &TestRelay, host: &Host, ends: (Connection, Connection, Typing)) {
    after_the_moves(relay, host, ends, &[address(1), address(2)], 1).await;
}

/// What moves through `networks` must leave: the relay handed the place
/// over `times`, the numbers typed after it came, each once and in order,
/// both ends of the connection are as they were, and no packet of an
/// earlier connection to the relay left a later network.
async fn after_the_moves(
    relay: &TestRelay,
    host: &Host,
    ends: (Connection, Connection, Typing),
    networks: &[IpAddr],
    times: u64,
) {
    let (dialed, arrived, typing) = ends;
    until("the relay hands the place over", || relay.counts_blocking().taken_over == times).await;
    typing.reads_past(typing.written() + 20).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
    let at = relay.udp_addr();
    let ids: Vec<HashSet<Vec<u8>>> = networks.iter().map(|network| ids_sent(host, at, *network)).collect();
    let (first, last) = (&ids[0], &ids[ids.len() - 1]);
    assert!(
        !first.is_empty() && !last.is_empty(),
        "{} ids from the first network, {} from the last",
        first.len(),
        last.len()
    );
    for (n, earlier) in ids.iter().enumerate() {
        for later in &ids[n + 1..] {
            assert!(earlier.is_disjoint(later), "an id of an earlier connection left a later network");
        }
    }
    assert_eq!(relay.counts().await.connections, 2, "an earlier connection is still at the relay");
}

#[tokio::test]
async fn a_listener_that_moves_to_another_network_keeps_every_session_through_its_relay() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (host, here) = (Host::with(address(1)), Told::new());
    here.are(&[SocketAddr::new(address(1), 1)]);
    let key = DeviceKey::generate().unwrap();
    let mut listener = Listener::on_socket(host.socket(), &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    listener.relay().tells(here.own());
    go_to(&listener, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let ends = typing_through(&relay, &mut listener, &key, &dialer).await;

    moves(&host, &here, address(1), address(2));
    after_the_move(&relay, &host, ends).await;
    // Its port is the one it listens and tells its peers on, there too.
    let at = relay.udp_addr();
    assert_eq!(ports_used(&host, at, address(1)), ports_used(&host, at, address(2)), "the listener's port changed");
}

#[tokio::test]
async fn a_dialer_that_moves_to_another_network_keeps_every_session_through_its_relay() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (host, here) = (Host::with(address(1)), Told::new());
    here.are(&[SocketAddr::new(address(1), 1)]);
    let (mut listener, key, _) = crate::relayed::listener(Timers::default());
    go_to(&listener, relay.at()).await;
    let sockets = host.clone();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
        .telling(here.own())
        .placing(Arc::new(move |ip| Ok(sockets.socket_on(ip)?)));
    let ends = typing_through(&relay, &mut listener, &key, &dialer).await;

    moves(&host, &here, address(1), address(2));
    after_the_move(&relay, &host, ends).await;
    // A socket of its own on the new network: nothing it sends there
    // shares a port with what it sent on the old one.
    let at = relay.udp_addr();
    let (old, new) = (ports_used(&host, at, address(1)), ports_used(&host, at, address(2)));
    assert!(!new.is_empty() && old.is_disjoint(&new), "the same port on both networks: {old:?}, {new:?}");
}

#[tokio::test]
async fn a_listener_whose_take_over_is_lost_before_its_proved_takes_its_place_over_again_keeping_every_session() {
    yori_proto::timers::use_short();
    let relay = Arc::new(TestRelay::start().await);
    let (host, here) = (Host::with(address(1)), Told::new());
    here.are(&[SocketAddr::new(address(1), 1)]);
    let key = DeviceKey::generate().unwrap();
    let mut listener = Listener::on_socket(host.socket(), &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    listener.relay().tells(here.own());
    go_to(&listener, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let ends = typing_through(&relay, &mut listener, &key, &dialer).await;

    // The second network's way back breaks the moment the relay has handed
    // the place to the connection from there: its `Proved` never comes.
    let watched = relay.clone();
    host.deafens(address(2), move || watched.counts_blocking().taken_over >= 1);
    moves(&host, &here, address(1), address(2));
    until("the relay hands the place to the second network", || relay.counts_blocking().taken_over == 1).await;
    // The machine is on a third network before it heard: it takes the
    // place over from there with the secret it holds, the one before.
    moves(&host, &here, address(2), address(3));
    after_the_moves(&relay, &host, ends, &[address(1), address(2), address(3)], 2).await;
}

#[tokio::test]
async fn a_listener_that_moves_again_while_it_takes_its_place_over_takes_it_over_from_where_it_is_now() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (host, here) = (Host::with(address(1)), Told::new());
    here.are(&[SocketAddr::new(address(1), 1)]);
    let key = DeviceKey::generate().unwrap();
    let socket = host.socket();
    let mut listener = Listener::on_socket(socket.clone(), &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    listener.relay().tells(here.own());
    // Its relay over UDP only: a take-over that can't finish there never
    // finishes another way.
    go_to(&listener, RelayAt { udp_patience: UDP_ONLY, ..relay.at() }).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let ends = typing_through(&relay, &mut listener, &key, &dialer).await;

    // The second network hears the relay's first answer to the take-over
    // from there, and nothing after: the take-over keeps to it, and can't
    // finish. The machine moves on while it is under way.
    let heard = Arc::new(AtomicUsize::new(0));
    let hearing = heard.clone();
    host.deafens(address(2), move || hearing.fetch_add(1, Ordering::Relaxed) >= 1);
    moves(&host, &here, address(1), address(2));
    until("the take-over from the second network is under way", || heard.load(Ordering::Relaxed) >= 1).await;
    moves(&host, &here, address(2), address(3));
    after_the_moves(&relay, &host, ends, &[address(1), address(2), address(3)], 1).await;
    let third = *socket.reached_at().last().unwrap();
    assert_eq!(listener.relay().public_address(), Some(third), "not at the relay over UDP from the third network");
}

#[tokio::test]
async fn a_dial_ended_while_its_dialer_is_away_is_ended_there_and_its_next_connection_is_made_at_once() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (host, here) = (Host::with(address(1)), Told::new());
    here.are(&[SocketAddr::new(address(1), 1)]);
    let (mut listener, key, _) = crate::relayed::listener(Timers::default());
    go_to(&listener, relay.at()).await;
    let sockets = host.clone();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
        .telling(here.own())
        .placing(Arc::new(move |ip| Ok(sockets.socket_on(ip)?)));
    let (_dialed, _arrived, typing) = typing_through(&relay, &mut listener, &key, &dialer).await;
    drop(typing);

    // The dialer moves, and its new network hears nothing until its dial
    // is ended: the listener leaves its relay and comes back meanwhile, so
    // the relay ends the dial, and says so to the dialer's old connection.
    let ended = Arc::new(AtomicBool::new(false));
    let away = ended.clone();
    host.deafens(address(2), move || !away.load(Ordering::Relaxed));
    moves(&host, &here, address(1), address(2));
    listener.relay().leave().await;
    until("the relay ends the dial", || relay.counts_blocking().dials == 0).await;
    go_to(&listener, relay.at()).await;
    ended.store(true, Ordering::Relaxed);
    until("the dialer's place is taken over", || relay.counts_blocking().taken_over == 1).await;
    until_it("the dialer hears that its dial ended", async || dialer.relay_dials().await == 0).await;

    // Its next connection to the listener is a new dial, not the one that
    // ended.
    let at = through(relay.at(), &key);
    let next = dialer.dial_through("studio", &[], &at, ALPN);
    // Kept until the listener has it: dropped, it would close, perhaps
    // before its last handshake flight went, and the listener would then
    // never take it.
    let _next = tokio::time::timeout(WAIT, next)
        .await
        .expect("the next connection waited")
        .expect("the next connection failed");
    accept(&mut listener).await;
}
