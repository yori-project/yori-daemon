//! Going direct: a connection dialed through a
//! relay between two machines that can also reach each other moves to
//! the direct path, on a new connection with a handshake of its own, once
//! the listener's daemon lets the dialer in, and back to the relay when
//! that path is cut or stops carrying the connection, without ending and
//! losing or repeating nothing written meanwhile; one gone direct outlives
//! its relay; it tries again at the retry
//! and as soon as an address changes; nothing is told or probed before
//! the daemon's word, or ever for a pairing; and an address whose owner
//! can't answer as the other end never becomes its path.

use crate::direct_pair::Pair;
use crate::relay_support::{WAIT, until};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::quic::{ALPN, ALPN_PAIR, Via};
use yori_relay_protocol::frame::MAX_PACKET;

#[tokio::test]
async fn a_relayed_connection_goes_direct_and_back_to_the_relay_when_cut_without_ending() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;

    // What is sent now goes straight there: a few packets at most still
    // pass the relay (those sent as the path changed), not the transfer.
    let bulk = vec![7u8; 256 << 10];
    let before = pair.relayed_packets().await;
    pair.carries(&bulk).await;
    let passed = pair.relayed_packets().await - before;
    assert!(passed < 16, "{passed} packets of a direct transfer went through the relay");
    // A connection of its own on the direct path, which finds that path
    // carries bigger packets than a relay does.
    let mtu = || usize::from(pair.dialed.path().stats().path.current_mtu);
    until("the direct path's packets grow past what a relay carries", || mtu() > MAX_PACKET).await;

    // The direct path is cut: both ends go back to the relay, and the
    // same connection carries on.
    pair.network.cut();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    let before = pair.relayed_packets().await;
    pair.carries(&bulk).await;
    // Counted just after each is handed on: waited for.
    until("something to go through the relay", || pair.relay.counts_blocking().packets > before).await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn bytes_written_through_every_move_arrive_once_and_in_order() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    let (mut send, mut recv) = pair.stream();
    // The dialer writes all the time, a number at a time, while the
    // connection goes direct, its direct path dies under it and it goes
    // back to the relay, and it goes direct again.
    let written = Arc::new(AtomicU32::new(0));
    let writing = tokio::spawn({
        let written = written.clone();
        async move {
            loop {
                let next = written.load(Ordering::Relaxed);
                send.write_all(&next.to_be_bytes()).await.unwrap();
                written.store(next + 1, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    });
    let reading = tokio::spawn(async move {
        let mut expected = 0u32;
        let mut number = [0u8; 4];
        loop {
            recv.read_exact(&mut number).await.unwrap();
            assert_eq!(u32::from_be_bytes(number), expected, "a number lost, or come twice");
            expected += 1;
        }
    });
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.network.cut();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    pair.network.heal();
    until("both ends go direct again", || pair.both(Via::Direct)).await;
    writing.abort();
    let sent = written.load(Ordering::Relaxed);
    assert!(sent > 100, "only {sent} numbers were written");
    assert!(!reading.is_finished(), "the reader stopped: {:?}", reading.await);
    reading.abort();
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_move_to_a_path_slower_than_the_relay_never_ends_the_connection() {
    // The old connection, through the relay, is closed long before the
    // answer that the new one carries on comes back on the slow path:
    // the end that dialed must not take that close for the connection's.
    let mut pair = Pair::admitted(|front| vec![front]).await;
    pair.network.delays(Duration::from_millis(200));
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.carries(b"after the move").await;
    assert!(!pair.dialed.path().is_closed() && !pair.arrived.path().is_closed());
}

#[tokio::test]
async fn a_connection_gone_direct_outlives_its_relay_and_its_listener_leaving_it() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.relay_stops().await;
    pair.carries(b"the relay is gone").await;
    pair.at_relay.leave().await;
    pair.carries(b"and the listener left it").await;
    assert!(pair.both(Via::Direct));
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_direct_path_that_passes_probes_but_not_the_connection_is_left_for_the_relay() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.network.passes_only_probes();
    let bytes = vec![3u8; 64 << 10];
    pair.carries(&bytes).await;
    assert!(pair.both(Via::Relayed), "the bytes came, through the relay");
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_direct_path_that_comes_back_is_taken_again_at_the_retry() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.network.cut();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    let fell_back = Instant::now();

    pair.network.heal();
    until("both ends go direct again", || pair.both(Via::Direct)).await;
    let retry = yori_proto::timers::get().direct_retry;
    assert!(fell_back.elapsed() >= retry / 2, "tried again before the retry: nothing changed to try sooner");
    pair.carries(b"again").await;
}

#[tokio::test]
async fn an_address_told_later_is_tried_at_once_not_at_the_retry() {
    let mut pair = Pair::admitted(|_| Vec::new()).await;
    assert!(pair.both(Via::Relayed));
    // The network comes to join the machines: the listener's address
    // there is told as soon as it is seen, and tried.
    let joined = Instant::now();
    pair.told.are(&[pair.network.front]);
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let retry = yori_proto::timers::get().direct_retry;
    assert!(joined.elapsed() < retry, "it waited for the retry: {:?}", joined.elapsed());
    pair.carries(b"direct").await;
}

#[tokio::test]
async fn nothing_is_told_or_probed_until_the_listener_s_daemon_lets_the_dialer_in() {
    let mut pair = Pair::new(|front| vec![front], ALPN).await;
    pair.carries(b"not let in yet").await;
    pair.carries(b"and still not").await;
    assert_eq!((pair.datagrams_heard(), pair.network.passed()), (0, 0), "an address told, or a probe sent");
    assert!(pair.both(Via::Relayed));
    // Its daemon lets it in: it goes direct.
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
}

#[tokio::test]
async fn a_pairing_through_a_relay_never_goes_direct() {
    let mut pair = Pair::new(|front| vec![front], ALPN_PAIR).await;
    pair.arrived.go_direct();
    pair.dialed.go_direct();
    pair.carries(b"the codes").await;
    pair.carries(b"and the answers").await;
    assert_eq!((pair.datagrams_heard(), pair.network.passed()), (0, 0), "an address told, or a probe sent");
    assert!(pair.both(Via::Relayed));
}

/// An address that is told but answers as nobody can: it sends each
/// ping back where it came from, a pong it made up for it, and the ping
/// again. When each ping came.
fn impostor() -> (SocketAddr, Arc<Mutex<Vec<Instant>>>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    // It ends once nothing has come for a while.
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let at = socket.local_addr().unwrap();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let kept = heard.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        while let Ok((len, from)) = socket.recv_from(&mut buf) {
            kept.lock().unwrap().push(Instant::now());
            let ping = &buf[..len];
            let mut pong = ping.to_vec();
            if let Some(kind) = pong.get_mut(4) {
                *kind = 2;
            }
            for answer in [ping, &pong, ping] {
                let _ = socket.send_to(answer, from);
            }
        }
    });
    (at, heard)
}

#[tokio::test]
async fn an_address_whose_owner_cant_answer_as_the_other_end_never_becomes_the_path() {
    let (impostor, heard) = impostor();
    let mut pair = Pair::admitted(|_| vec![impostor]).await;
    // Every round of one try goes, and is answered as the impostor can:
    // none of it counts.
    let rounds = 3;
    until("the try's every round went", || heard.lock().unwrap().len() >= rounds).await;
    pair.carries(b"still relayed").await;
    assert!(pair.both(Via::Relayed));
    // One try pings each address a few times, no more: a round that goes
    // before the other end said it has this end's socket sends nothing, so a
    // try may send fewer.
    let heard = heard.lock().unwrap().clone();
    let quiet = yori_proto::timers::get().direct_quiet;
    let in_the_try = heard.iter().filter(|at| at.duration_since(heard[0]) < quiet).count();
    assert!(in_the_try <= rounds, "{in_the_try} pings in one try");
}

#[tokio::test]
async fn what_the_listener_tells_is_passed_on_only_where_another_machine_could_reach_it_and_where_it_was_reached() {
    let public: SocketAddr = "203.0.113.9:4710".parse().unwrap();
    let nobodys: Vec<SocketAddr> = ["240.0.0.9:4710", "224.0.0.1:4710", "0.0.0.0:4710", "192.0.2.7:0"]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
    let pair = Pair::admitted(|front| [vec![front, public], nobodys].concat()).await;
    let mut told = pair.dialed.told_addresses().unwrap();
    // Its address on the network here is loopback: no other machine's,
    // until a connection reached it there.
    tokio::time::timeout(WAIT, told.wait_for(|told| *told == [public])).await.expect("never told").unwrap();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let front = pair.network.front;
    let reached = tokio::time::timeout(WAIT, told.wait_for(|told| *told == [front, public])).await.is_ok();
    assert!(reached, "told {:?}", *told.borrow());
}
