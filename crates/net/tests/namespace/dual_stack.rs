//! A take-over to a dual-stack relay from a machine that lost IPv4 (the
//! Linux check, automated): in the namespaces of [`super::netns`] with IPv6
//! beside IPv4, a listener in the near one, on a socket of both families, finds
//! its relay in the far one by a name with an address of each family. Its
//! handshakes to both race, and the relay takes exactly one proof: the loser,
//! if its handshake completed at all, goes away before proving anything, and so
//! does a take-over the listener gives up as its addresses change again; no
//! proof is ever turned away. A dialer beside the relay types
//! through it. Then the near namespace loses its IPv4 address and routes:
//! the listener's take-over passes over the relay's IPv4 address, which it
//! has no route to, and goes over IPv6 and UDP (the relay then sees it at
//! its IPv6 address, which it tells only over UDP), not over TCP after
//! UDP's patience. The connection never ends, nothing typed lost.

use super::netns::{FAR, NEAR_V6, Namespaces, RELAY_NAME, SIDE_VAR};
use super::{FAR_PASSED, MOVED, NEAR_PASSED, NEAR_READY, inside, relay_at};
use crate::relay_support::{WAIT, until};
use crate::relayed::{accept, go_to};
use crate::typing::Typing;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Listener, Through, Timers};
use yori_relay_client::RelayAt;
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::pin::Pin;
use yori_test_relay::{Options, TestRelay};

/// What the far side tells the near one: its relay's port and pin.
const RELAY_VAR: &str = "YORI_TEST_NETNS_RELAY";

/// What the near side says once its relay sees it at its IPv6 address.
const OVER_IPV6: &str = "yori-netns-near over ipv6";

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_take_over_from_a_machine_that_lost_ipv4_goes_to_a_dual_stack_relay_over_ipv6_and_udp() {
    let namespaces = Namespaces::make();
    namespaces.dual_stack();
    let mut far = namespaces.run(&namespaces.far, "namespace::dual_stack::relay_side", &[(SIDE_VAR, "far")]);
    let relay = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let relay = relay.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (RELAY_VAR, relay.as_str())];
    let mut near = namespaces.run(&namespaces.near, "namespace::dual_stack::listener_side", &near_vars);
    let key = near.line_starting("yori-netns-near ", Duration::from_secs(60));
    far.tell(key.trim_start_matches("yori-netns-near "));
    far.line_starting(NEAR_READY, Duration::from_secs(60));
    namespaces.near_loses_ipv4();
    near.tell(MOVED);
    near.line_starting(OVER_IPV6, Duration::from_secs(60));
    far.passes(FAR_PASSED, Duration::from_secs(30));
    near.passes(NEAR_PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_take_over_from_a_machine_that_lost_ipv4_goes_to_a_dual_stack_relay_over_ipv6_and_udp"]
async fn relay_side() {
    inside("far");
    yori_proto::timers::use_short();
    let everywhere: SocketAddr = "[::]:0".parse().unwrap();
    // The relay program, in this namespace, which its child inherits.
    let relay = TestRelay::with(Options { listen: Some(everywhere), ..Options::default() }).await;
    println!("yori-netns-far {} {}", relay.udp_addr().port(), relay.pin());
    let key = yori_net::PublicKey::parse(read_line().await.trim()).unwrap();
    until("the listener's place at the relay", || relay.counts_blocking().listening == 1).await;
    // One proof: the race's loser, if its handshake completed at all, is
    // dropped before it proves anything.
    let counts = relay.counts().await;
    assert_eq!(counts.connections, 1, "{counts:?}");
    assert!(counts.gone_unproved <= 1, "{counts:?}");
    assert_eq!(turned_away_proving(&counts), 0, "{counts:?}");

    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let at = SocketAddr::new(FAR.parse::<IpAddr>().unwrap(), relay.udp_addr().port());
    let through = Through { relay: Arc::new(relay_at(at, relay.pin())), key };
    let dialed = dialer.dial_through("near", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    println!("{NEAR_READY}");
    // Until the test is done: typing on through the listener's take-over.
    read_line().await;
    typing.reads_past(typing.written() + 10).await;
    assert!(dialed.ended().is_none());
    let counts = relay.counts().await;
    assert!(counts.taken_over >= 1, "the listener never took its place over: {counts:?}");
    assert_eq!(turned_away_proving(&counts), 0, "a take-over proved more than once: {counts:?}");
    println!("{FAR_PASSED}");
}

#[tokio::test]
#[ignore = "run in its namespace by a_take_over_from_a_machine_that_lost_ipv4_goes_to_a_dual_stack_relay_over_ipv6_and_udp"]
async fn listener_side() {
    inside("near");
    yori_proto::timers::use_short();
    let told = std::env::var(RELAY_VAR).unwrap();
    let (port, pin) = told.split_once(' ').unwrap();
    let relay = RelayAt {
        host: RELAY_NAME.into(),
        port: port.parse().unwrap(),
        check: Check::Pinned(Pin::parse(pin).unwrap()),
        udp_patience: WAIT,
    };
    let key = DeviceKey::generate().unwrap();
    let both: SocketAddr = "[::]:0".parse().unwrap();
    let mut listener =
        Listener::bind(both, &key, Timers::default(), Arc::new(|line| eprintln!("{line}")), None).unwrap();
    go_to(&listener, relay).await;
    // What the test is of: a listener at its relay over IPv4, which then
    // loses it.
    let at_relay = listener.relay();
    let seen = at_relay.public_address().map(|seen| seen.ip().to_canonical());
    assert!(seen.is_some_and(|seen| seen.is_ipv4()), "the relay first sees the listener at {seen:?}, not over IPv4");
    println!("yori-netns-near {}", key.public());
    let arrived = accept(&mut listener).await;
    let (mut send, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let echoing = tokio::spawn(async move { tokio::io::copy(&mut recv, &mut send).await });

    assert_eq!(read_line().await.trim(), MOVED);
    let v6: IpAddr = NEAR_V6.parse().unwrap();
    until("the relay sees the listener at its IPv6 address, over UDP", || {
        at_relay.public_address().is_some_and(|seen| seen.ip() == v6)
    })
    .await;
    println!("{OVER_IPV6}");
    // Until the far side has typed on through it.
    read_line().await;
    assert!(!echoing.is_finished(), "the connection ended: {:?}", echoing.await);
    assert!(arrived.ended().is_none());
    println!("{NEAR_PASSED}");
}

/// What the relay turned away besides the connections that went away, or
/// were ended, before proving anything: a proof among them, which a
/// take-over that proved twice has.
fn turned_away_proving(counts: &yori_test_relay::counts::Counts) -> u64 {
    counts.refused - counts.gone_unproved - counts.unproved_ended
}

/// The next line the test tells this side.
async fn read_line() -> String {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    tokio::time::timeout(WAIT * 6, line).await.expect("never told").unwrap().unwrap()
}
