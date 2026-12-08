//! A dialer's place at a relay and the dials on it: the connections to one
//! machine share its one dial, which is hung up when the last is gone, and the
//! place with it; a dial given up while it is asked for leaves nothing behind;
//! and what a relay says of an address never counts against the machine that is
//! at that address.

use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{Meddled, WAIT, until};
use crate::relayed::{accept, go_to, listener, through};
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, HANDSHAKES_PER_ADDRESS, RecvStream, SendStream, Timers, Via};
use yori_net::relay::Checked;
use yori_net::tls::Expect;
use yori_test_relay::TestRelay;

/// The one stream of the connection `dialed`, opened with `bytes`,
/// which arrive at `arrived`: the dialer's end to write, the other end
/// to read.
async fn stream(dialed: &Connection, arrived: &Connection, bytes: &[u8]) -> (SendStream, RecvStream) {
    let (mut send, _recv) = dialed.open_stream().await.unwrap();
    send.write_all(bytes).await.unwrap();
    let (_back, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    reads(&mut recv, bytes).await;
    (send, recv)
}

/// `bytes` are the next to come on `recv`.
async fn reads(recv: &mut RecvStream, bytes: &[u8]) {
    let mut got = vec![0u8; bytes.len()];
    tokio::time::timeout(WAIT, recv.read_exact(&mut got)).await.expect("the bytes never came").unwrap();
    assert_eq!(got, bytes);
}

#[tokio::test]
async fn connections_to_one_machine_share_its_dial_which_goes_with_the_last_of_them() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let through = through(relay.at(), &studio);

    // Two connections at once: one connection to the relay, one dial.
    let first = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    let first_arrived = accept(&mut l).await;
    let second = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    let second_arrived = accept(&mut l).await;
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.dials), (2, 1), "the listener's and the dialer's: {counts:?}");
    // Each carries its own bytes, though both hear every packet.
    let first_stream = stream(&first, &first_arrived, b"on the first").await;
    let (mut send, mut recv) = stream(&second, &second_arrived, b"on the second").await;

    // One goes: the dial stays for the other.
    drop((first, first_arrived, first_stream));
    send.write_all(b"still here").await.unwrap();
    reads(&mut recv, b"still here").await;
    assert_eq!(relay.counts().await.dials, 1);

    // The last goes: the dial is hung up, and the dialer leaves the relay.
    drop((second, second_arrived, send, recv));
    until("the dial being hung up", || relay.counts_blocking().dials == 0).await;
    until("the dialer leaving the relay", || relay.counts_blocking().connections == 1).await;

    // A later dial takes a new place.
    let again = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    assert_eq!((again.via(), accept(&mut l).await.via()), (Via::Relayed, Via::Relayed));
}

#[tokio::test]
async fn a_dial_given_up_while_it_is_asked_for_leaves_nothing_behind() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    // A relay that doesn't answer a dial until told to.
    let slow = Meddled::new(relay.at());
    let meddling = slow.meddling.clone();
    meddling.dials.send_replace(false);
    let through = through(slow, &studio);

    // The direct path wins while the relay is still asked: the relay's
    // attempt is dropped in the middle of its ask.
    let direct = vec![l.local_addr().to_string()];
    let given_up = tokio::spawn({
        let (dialer, through) = (dialer.clone(), through.clone());
        async move { dialer.dial_through("studio", &[], &through, ALPN).await }
    });
    meddling.asked_for_a_dial().await;
    let dialed = dialer.dial_through("studio", &direct, &through, ALPN).await.unwrap();
    assert_eq!((dialed.via(), accept(&mut l).await.via()), (Via::Direct, Via::Direct));
    given_up.abort();
    assert!(given_up.await.unwrap_err().is_cancelled());
    assert_eq!(relay.counts().await.dials, 0);

    // The relay answers again: the machine is dialed through it as if
    // nothing had been asked before.
    meddling.dials.send_replace(true);
    let relayed = dialer.dial_through("studio", &[], &through, ALPN).await.unwrap();
    assert_eq!((relayed.via(), accept(&mut l).await.via()), (Via::Relayed, Via::Relayed));
    assert_eq!(relay.counts().await.dials, 1);
}

#[tokio::test]
async fn what_a_relay_says_of_an_address_never_counts_against_the_machine_at_it() {
    let relay = TestRelay::start().await;
    let (mut l, studio, lines) = listener(Timers::default());
    // The listener's relay says every dialer is where the direct dialer
    // below really is.
    let says = Meddled::new(relay.at());
    let here: std::net::SocketAddr = "127.0.0.1:4000".parse().unwrap();
    says.meddling.arrive_from.lock().unwrap().extend([here; HANDSHAKES_PER_ADDRESS + 1]);
    go_to(&l, says).await;

    // As many handshakes as one address may have in progress, each
    // stopped after its first packet, and one more, which is turned away.
    let mut stalled = Vec::new();
    for _ in 0..HANDSHAKES_PER_ADDRESS {
        let stalls = Meddled::new(relay.at());
        let meddling = stalls.meddling.clone();
        meddling.sends.store(1, Ordering::Relaxed);
        let through = through(stalls, &studio);
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        stalled.push(tokio::spawn(async move { dialer.dial_through("studio", &[], &through, ALPN).await }));
        meddling.heard_a_packet().await;
    }
    let relayed = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    assert!(relayed.dial_through("studio", &[], &through(relay.at(), &studio), ALPN).await.is_err());
    let said = lines.lock().unwrap().join("\n");
    assert!(said.contains("refused a connection from 127.0.0.1 (as its relay says)"), "{said}");

    // The machine that is at that address dials straight in.
    let key = DeviceKey::generate().unwrap();
    let direct = Dialer::new(key.clone(), Timers::default());
    let addresses = vec![l.local_addr().to_string()];
    let dialed = direct.dial("studio", &addresses, Expect::Key(studio.public()), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert_eq!((dialed.via(), arrived.peer()), (Via::Direct, key.public()));
    assert!(arrived.remote().address().is_some_and(|address| address.ip().is_loopback()));
    for dial in stalled {
        dial.abort();
    }
}

#[tokio::test]
async fn a_relay_known_by_its_pin_and_the_same_relay_checked_otherwise_are_never_one_connection() {
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    go_to(&l, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let pinned = Meddled::new(relay.at());
    let pinned_tries = pinned.meddling.clone();
    let _first = dialer.dial_through("studio", &[], &through(pinned, &studio), ALPN).await.unwrap();
    drop(accept(&mut l).await);
    // The same host and port, checked against web roots: a place of its own.
    let web = Meddled::new(relay.at());
    *web.meddling.checked.lock().unwrap() = Some(Checked::WebRoots);
    let web_tries = web.meddling.clone();
    let _second = dialer.dial_through("studio", &[], &through(web, &studio), ALPN).await.unwrap();
    drop(accept(&mut l).await);
    assert_eq!((pinned_tries.connects(), web_tries.connects()), (1, 1));
    // Checked as the first was: its place, shared.
    let again = Meddled::new(relay.at());
    let again_tries = again.meddling.clone();
    let _third = dialer.dial_through("studio", &[], &through(again, &studio), ALPN).await.unwrap();
    assert_eq!(again_tries.connects(), 0, "the first's connection to the relay is shared");
}
