//! A listener's place at its relay: the relay is reached from the socket the
//! direct traffic uses, over TCP where its UDP gives no answer; a relay that
//! goes away is silence to the connections through it, while the listener comes
//! back to it and the log says so once; a listener that closes tells
//! the machines it reached through the relay before it leaves it; and a
//! listener that leaves its relay, or goes to another, gives its place
//! there up, so the relay forgets it at once.

use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{Meddled, WAIT, on_loopback, until};
use crate::relayed::{accept, go_to, listener, through};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Binder, Dialer, Ended, Remote, Timers, Via, bind_for};
use yori_net::relay::Relay as _;
use yori_net::tls::Expect;
use yori_test_relay::TestRelay;

#[tokio::test]
async fn the_relay_is_reached_from_the_socket_the_direct_traffic_uses() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    // The listener: the relay sees it at the address it listens on.
    assert_eq!(l.relay().public_address(), Some(l.local_addr()));

    // That one socket takes a direct dial and a relayed one.
    let key = DeviceKey::generate().unwrap();
    let bound: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
    let binder: Binder = Arc::new({
        let bound = bound.clone();
        move |to| {
            let socket = bind_for(to)?;
            bound.lock().unwrap().push(socket.local_addr()?);
            Ok(socket)
        }
    });
    let placed: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
    let placing = placed.clone();
    let dialer =
        Dialer::new(key, Timers::default()).telling(on_loopback()).binding(binder).placing(Arc::new(move |ip| {
            let socket = std::net::UdpSocket::bind((ip, 0))?;
            placing.lock().unwrap().push(socket.local_addr()?);
            quinn::default_runtime().ok_or_else(|| std::io::Error::other("no runtime"))?.wrap_udp_socket(socket)
        }));
    let direct =
        dialer.dial("studio", &[l.local_addr().to_string()], Expect::Key(studio.public()), ALPN).await.unwrap();
    assert_eq!((direct.via(), accept(&mut l).await.via()), (Via::Direct, Via::Direct));
    let relayed = dialer.dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert_eq!((relayed.via(), arrived.via()), (Via::Relayed, Via::Relayed));

    // The dialer: one socket for the direct dial, one for its place at the
    // relay, and the relay told the listener the dialer is at that
    // socket's address.
    let (bound, placed) = (bound.lock().unwrap().clone(), placed.lock().unwrap().clone());
    assert_eq!((bound.len(), placed.len()), (1, 1), "the direct dial's {bound:?}, the place's {placed:?}");
    assert_eq!(arrived.remote(), Remote::Relayed { reported: Some(placed[0]) });

    // A second machine dialed through the same relay shares the place.
    let (mut other, other_key, _) = listener(Timers::default());
    go_to(&other, relay.at()).await;
    let second = dialer.dial_through("den", &[], &through(relay.at(), &other_key), ALPN).await.unwrap();
    assert_eq!(accept(&mut other).await.remote(), arrived.remote());
    assert_eq!(second.via(), Via::Relayed);
}

#[tokio::test]
async fn where_the_relays_udp_gives_no_answer_the_path_goes_over_tcp() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at_over_tcp()).await;
    // What the relay sees of a TCP connection says nothing of the
    // listener's UDP socket.
    assert_eq!(l.relay().public_address(), None);

    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at_over_tcp(), &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    let (mut send, _recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"over tcp").await.unwrap();
    let (_back, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    let mut got = [0u8; 8];
    recv.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"over tcp");
}

#[tokio::test]
async fn a_relay_that_goes_away_is_silence_and_the_listener_comes_back_to_it() {
    yori_proto::timers::use_short();
    let mut relay = TestRelay::start().await;
    let at = relay.at();
    let timers = Timers { idle_timeout: Duration::from_secs(3), keepalive: Duration::from_secs(1) };
    let (mut l, studio, lines) = listener(timers);
    go_to(&l, at.clone()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), timers);
    let dialed = dialer.dial_through("studio", &[], &through(at.clone(), &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;

    // The relay goes: the listener knows it is no longer there.
    relay.stop().await;
    let mut listening = l.relay().listening();
    tokio::time::timeout(WAIT, listening.wait_for(|listening| !*listening)).await.expect("still at the relay").unwrap();

    // It comes back, and the listener with it, by itself.
    relay.start_again().await;
    tokio::time::timeout(WAIT, listening.wait_for(|listening| *listening)).await.expect("never came back").unwrap();
    assert_eq!(relay.listening(), 1);
    // The log says it was lost, once, and that it is back.
    let said = lines.lock().unwrap().clone();
    let lost = "yori: lost the relay 127.0.0.1: trying again until it is back";
    assert_eq!(said, [lost, "yori: listening at the relay 127.0.0.1 again"]);

    // The connection that went through it heard nothing more: it ends as
    // on a cut network, at both ends, and is never told it was closed.
    assert_eq!(tokio::time::timeout(WAIT, dialed.closed()).await.unwrap(), Ended::TimedOut);
    assert_eq!(tokio::time::timeout(WAIT, arrived.closed()).await.unwrap(), Ended::TimedOut);

    // A new dial goes by the relay again.
    let again = dialer.dial_through("studio", &[], &through(at, &studio), ALPN).await.unwrap();
    assert_eq!((again.via(), accept(&mut l).await.via()), (Via::Relayed, Via::Relayed));
}

#[tokio::test]
async fn a_relay_that_cant_be_listened_at_is_tried_again_and_said_once() {
    yori_proto::timers::use_short();
    let mut relay = TestRelay::start().await;
    // Its UDP is given little time, so each try is short.
    let at = yori_relay_client::RelayAt { udp_patience: Duration::from_millis(200), ..relay.at() };
    relay.stop().await;

    let (l, _, lines) = listener(Timers::default());
    let tried = Meddled::new(at);
    let meddling = tried.meddling.clone();
    l.relay().go_to(Arc::new(tried));
    // Twice it can't, and the log says so once.
    meddling.connected_times(2).await;
    relay.start_again().await;
    let mut listening = l.relay().listening();
    tokio::time::timeout(WAIT, listening.wait_for(|listening| *listening)).await.expect("never at the relay").unwrap();
    assert_eq!(relay.listening(), 1);

    let said = lines.lock().unwrap().clone();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].starts_with("yori: can't listen at the relay 127.0.0.1: "), "{said:?}");
    assert_eq!(said[1], "yori: listening at the relay 127.0.0.1 again");
}

#[tokio::test]
async fn a_listener_that_closes_tells_the_machines_it_reached_through_the_relay_then_leaves_it() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert_eq!(relay.listening(), 1);

    // Its close goes out through the relay it is still at.
    l.closer().close_to_restart_by(tokio::time::Instant::now() + WAIT).await;
    assert_eq!(tokio::time::timeout(WAIT, dialed.closed()).await.unwrap(), Ended::Restarting);

    // Then nothing is listened for there any more.
    drop((arrived, l));
    until("the listener leaving its relay", || relay.listening() == 0).await;
}

#[tokio::test]
async fn a_relay_that_takes_a_listener_and_drops_it_is_tried_no_faster_each_time() {
    yori_proto::timers::use_short();
    let timers = yori_proto::timers::get();
    let relay = TestRelay::start().await;
    let (l, _, lines) = listener(Timers::default());
    let drops = Meddled::new(relay.at());
    let meddling = drops.meddling.clone();
    meddling.loses_listeners.store(true, std::sync::atomic::Ordering::Relaxed);
    l.relay().go_to(Arc::new(drops));

    // Each time it listens it is dropped at once, and the wait before
    // the next try is twice the last, up to the most: never the first
    // again, as it would be after a connection that had lasted.
    let tried = meddling.connected_times(6).await;
    let mut wait = timers.relay_retry_first;
    for (earlier, later) in tried.iter().zip(&tried[1..]) {
        assert!(later.duration_since(*earlier) >= wait, "tried again sooner than {wait:?}: {tried:?}");
        wait = (wait * 2).min(timers.relay_retry_most);
    }
    assert_eq!(wait, timers.relay_retry_most, "the tries never reached the longest wait");
    // Every loss is in the log.
    let said = lines.lock().unwrap().clone();
    let lost = said.iter().filter(|line| line.starts_with("yori: lost the relay 127.0.0.1")).count();
    assert!(lost >= 5 && said.iter().all(|line| !line.contains("can't listen")), "{said:?}");
}

#[tokio::test]
async fn the_relay_never_carries_a_connection_to_it_to_a_machine_s_new_address() {
    let relay = TestRelay::start().await;
    let endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let key = DeviceKey::generate().unwrap();
    let networks = yori_net::relay::SystemNetworks::new(Arc::new(|_| {}));
    let from = yori_net::relay::Outgoing::unfiltered(endpoint.clone());
    let reached = relay.at().connect(&from, &key, &networks).await.unwrap();
    let nobody = DeviceKey::generate().unwrap().public();
    assert!(reached.link.dial(nobody).await.is_err(), "answered: nobody listens there");
    // The machine's address changes: what it sends from there now is
    // nothing of that connection's to the relay.
    endpoint.rebind(std::net::UdpSocket::bind("127.0.0.1:0").unwrap()).unwrap();
    let answered = tokio::time::timeout(Duration::from_secs(2), reached.link.dial(nobody)).await;
    assert!(answered.is_err(), "the relay followed it to its new address");
}

#[tokio::test]
async fn a_listener_told_to_leave_its_relay_gives_its_place_up_at_once() {
    let relay = TestRelay::start().await;
    let (l, _, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;

    l.relay().leave().await;
    until("the listener giving its place up", || relay.counts_blocking().left == 1).await;
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.listening, counts.quiet), (0, 0, 0), "{counts:?}");
}

#[tokio::test]
async fn a_listener_that_goes_to_another_relay_gives_its_place_at_the_first_up() {
    let (first, second) = (TestRelay::start().await, TestRelay::start().await);
    let (l, _, _) = listener(Timers::default());
    go_to(&l, first.at()).await;

    go_to(&l, second.at()).await;
    until("the listener giving its place at the first up", || first.counts_blocking().left == 1).await;
    let counts = first.counts().await;
    assert_eq!((counts.connections, counts.listening, counts.quiet), (0, 0, 0), "{counts:?}");
    assert_eq!(second.listening(), 1);
}

#[tokio::test]
async fn a_connection_whose_listening_the_relay_refuses_is_given_up_not_left_waiting() {
    let relay = TestRelay::start().await;
    let (l, studio, lines) = listener(Timers::default());
    // Another connection of its key listens there already.
    let (other, _events) = yori_relay_client::connect(&relay.at(), &studio).await.unwrap();
    other.listen().await.unwrap();

    l.relay().go_to(Arc::new(relay.at()));
    until("the refused connection given up", || relay.counts_blocking().left == 1).await;
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.listening, counts.quiet), (1, 1, 0), "{counts:?}");
    assert!(lines.lock().unwrap().iter().any(|line| line.starts_with("yori: can't listen at the relay")));
}

#[tokio::test]
async fn a_listener_closed_to_stop_or_restart_has_left_its_relay_once_its_closer_is_done() {
    let relay = TestRelay::start().await;
    let (l, _, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;

    // What a daemon waits for before its process ends.
    l.closer().close_to_restart_by(tokio::time::Instant::now() + WAIT).await;
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.listening, counts.quiet, counts.left), (0, 0, 0, 1), "{counts:?}");
    drop(l);
}
