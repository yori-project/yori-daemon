//! A connection dialed straight to a machine that has a relay, the
//! straight handshake winning the race (every connection to such a machine can
//! move): it is a session from its handshake, and when its path is cut at both
//! ends while something is typed, it moves back through the relay and carries
//! on, nothing typed lost or doubled; so it does when the dialer's
//! network changes beneath it, its path working still. A machine that
//! can't move such a connection,
//! and a dial with no relay, connect straight as before.

use crate::direct_pair::{Taking, Told};
use crate::network::Network;
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, on_loopback, until};
use crate::relayed::{accept, go_to, listener, through};
use crate::typing::Typing;
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Timers, Via};
use yori_net::tls::{self, Expect};
use yori_test_relay::TestRelay;

#[tokio::test]
async fn a_connection_dialed_straight_first_moves_to_the_relay_when_its_path_is_cut_and_loses_nothing_typed() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    let network = Network::to(l.local_addr()).await;
    // The listener tells the address in front of it, which passes nothing
    // once cut: the session stays through the relay from then on.
    let told = Told::new();
    told.are(&[network.front]);
    l.relay().tells(told.own());
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback());
    // Dialed before the listener is at its relay, so the straight
    // handshake is the one that finishes.
    let at = [network.front.to_string()];
    let dialed = dialer.dial_through("studio", &at, &through(relay.at(), &studio), ALPN).await.unwrap();
    assert_eq!(dialed.via(), Via::Direct, "the straight handshake won");
    go_to(&l, relay.at()).await;
    let arrived = accept(&mut l).await;
    arrived.go_direct();
    let _taking = Taking::moves_at(l);
    // A stream is heard of once something is written on it.
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let typing = Typing::start(send, recv);
    typing.reads_past(50).await;

    network.cut();
    let both = || dialed.via() == Via::Relayed && arrived.via() == Via::Relayed;
    until("both ends move back through the relay", both).await;
    typing.reads_past(typing.written() + 50).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
}

#[tokio::test]
async fn a_connection_dialed_straight_first_moves_to_the_relay_when_its_dialer_changes_network_losing_nothing() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (mut l, studio, _) = listener(Timers::default());
    // The listener tells no address: once through the relay, the session
    // stays there.
    let told = Told::new();
    told.are(&[]);
    l.relay().tells(told.own());
    let here = Told::new();
    here.are(&[]);
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(here.own());
    // Dialed before the listener is at its relay, so the straight
    // handshake is the one that finishes.
    let at = [l.local_addr().to_string()];
    let dialed = dialer.dial_through("studio", &at, &through(relay.at(), &studio), ALPN).await.unwrap();
    assert_eq!(dialed.via(), Via::Direct, "the straight handshake won");
    go_to(&l, relay.at()).await;
    let arrived = accept(&mut l).await;
    arrived.go_direct();
    let _taking = Taking::moves_at(l);
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let typing = Typing::start(send, recv);
    // Once the dialer's place is at the relay, the session's upkeep runs
    // and reads the networks its first connection is on, well within the
    // numbers typed after.
    until("the dialer's place is at the relay", || relay.counts_blocking().connections == 2).await;
    typing.reads_past(typing.written() + 50).await;
    assert_eq!(dialed.via(), Via::Direct, "its path works, and its networks are as they were");

    // The dialer's interface is on another network: its first connection,
    // which still works, is left for the relay.
    here.are_on_network(&[], 1);
    let both = || dialed.via() == Via::Relayed && arrived.via() == Via::Relayed;
    until("both ends move to the relay", both).await;
    typing.reads_past(typing.written() + 50).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
}

#[tokio::test]
async fn a_machine_that_cant_move_connections_dialed_straight_is_dialed_straight_as_before() {
    let relay = TestRelay::start().await;
    // A machine of before: the client protocol alone.
    let key = DeviceKey::generate().unwrap();
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls::server(&key, &[ALPN]).unwrap()).unwrap();
    let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let server = quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
    let at = [server.local_addr().unwrap().to_string()];
    let reading = tokio::spawn(async move {
        let conn = server.accept().await.unwrap().await.unwrap();
        let (_, mut recv) = conn.accept_bi().await.unwrap();
        let mut got = [0u8; 5];
        recv.read_exact(&mut got).await.unwrap();
        got
    });
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback());
    let dialed = dialer.dial_through("studio", &at, &through(relay.at(), &key), ALPN).await.unwrap();
    assert_eq!(dialed.via(), Via::Direct);
    assert!(dialed.told_addresses().is_none(), "a connection that can't move");
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let got = tokio::time::timeout(WAIT, reading).await.expect("nothing came").unwrap();
    assert_eq!(&got, b"hello", "the bytes go as they are, in no frame");
}

#[tokio::test]
async fn a_machine_dialed_straight_without_a_relay_is_dialed_as_before() {
    let (mut l, studio, _) = listener(Timers::default());
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let at = [l.local_addr().to_string()];
    let dialed = dialer.dial("studio", &at, Expect::Key(studio.public()), ALPN).await.unwrap();
    let arrived = accept(&mut l).await;
    assert!(dialed.told_addresses().is_none() && arrived.told_addresses().is_none(), "a connection that can't move");
}
