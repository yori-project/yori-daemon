//! A dialer whose real address disappears (the Linux check, automated): two
//! network namespaces of the test's own, joined by a veth pair; the relay and
//! the listener in one, the dialer in the other, each a process of this test
//! binary run there as this user. While the connection is direct, the dialer's
//! namespace gains a second address and loses the first (`ip addr del`), as a
//! machine does when it moves to another network. The connection goes
//! back through the relay and then direct again from the new address,
//! never ending, nothing typed lost. On the wire, captured by tcpdump in
//! the listener's namespace, nothing seen from the new address carries an
//! id seen from the old one: no packet of the old connections, to the
//! listener or the relay, and no probe.
//!
//! It needs root, through passwordless sudo, for the namespaces and the
//! capture, so it is ignored by plain test runs and run by `just
//! root-tests` (docs/engineering/daemon-testing.md, "Where tests run"), where it
//! fails, never skips, without sudo. The two sides are ignored too, and
//! fail at once when run anywhere but in their namespace.

mod capture;
mod dual_stack;
mod epochs;
mod netns;
mod per_address;
mod rebinding;
mod recording;
mod same_address;
mod send_rule;

use crate::direct_pair::Taking;
use crate::relay_support::{WAIT, until};
use crate::relayed::{accept, go_to};
use crate::typing::Typing;
use capture::{Capture, Seen};
use netns::{FAR, FAR_LINK, NEAR_FIRST, NEAR_SECOND, Namespaces, SIDE_VAR};
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Listener, Through, Timers, Via};
use yori_relay_client::RelayAt;
use yori_relay_protocol::handshake::check::Check;
use yori_relay_protocol::pin::Pin;
use yori_test_relay::{Options, TestRelay};

/// What the far side tells the near one: its relay, the relay's pin, the
/// listener's key, and where it listens.
const FAR_VAR: &str = "YORI_TEST_NETNS_FAR";

/// Set for a far side that keeps its connection relayed, never letting it
/// go direct.
const RELAYED_VAR: &str = "YORI_TEST_NETNS_RELAYED";

/// Set for a far side whose listener is bound as a daemon's is: to every
/// address, telling each the machine has.
const EVERY_ADDRESS_VAR: &str = "YORI_TEST_NETNS_EVERY_ADDRESS";

/// What each side says once it has passed.
const FAR_PASSED: &str = "yori-netns-far passed";
const NEAR_PASSED: &str = "yori-netns-near passed";

/// What the near side says once its connection is direct, for the test to
/// move it to another network; and what the test tells it once it has.
const NEAR_READY: &str = "yori-netns-near ready to move";
const MOVED: &str = "moved";

/// How many bytes quinn's own connection ids are: the listener's and the
/// relay's.
const ID: usize = 8;

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_dialer_whose_real_address_disappears_goes_back_to_the_relay_then_direct_from_where_it_is_now() {
    let namespaces = Namespaces::make();
    let capture = Capture::start(&namespaces.far, FAR_LINK);
    let far = namespaces.run(&namespaces.far, "namespace::far_side", &[(SIDE_VAR, "far")]);
    let told = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let told = told.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (FAR_VAR, told.as_str())];
    let mut near = namespaces.run(&namespaces.near, "namespace::near_side", &near_vars);
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    namespaces.near_moves();
    near.tell(MOVED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(30));
    nothing_links_the_two_addresses(&capture.stop(), &Far::parse(&told));
}

#[tokio::test]
#[ignore = "run in its namespace by a_dialer_whose_real_address_disappears_goes_back_to_the_relay_then_direct_from_where_it_is_now"]
async fn far_side() {
    inside("far");
    yori_proto::timers::use_short();
    let at: SocketAddr = format!("{FAR}:0").parse().unwrap();
    // The relay program, in this namespace, which its child inherits.
    let relay = TestRelay::with(Options { listen: Some(at), ..Options::default() }).await;
    let key = DeviceKey::generate().unwrap();
    let listening = match std::env::var_os(EVERY_ADDRESS_VAR) {
        Some(_) => "0.0.0.0:0".parse().unwrap(),
        None => at,
    };
    let mut listener = Listener::bind(listening, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    go_to(&listener, relay_at(relay.udp_addr(), relay.pin())).await;
    println!("yori-netns-far {} {} {} {}", relay.udp_addr(), relay.pin(), key.public(), listener.local_addr());

    let arrived = accept(&mut listener).await;
    let (mut send, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let _taking = Taking::moves_at(listener);
    if std::env::var_os(RELAYED_VAR).is_none() {
        arrived.go_direct();
    }
    let echoing = tokio::spawn(async move { tokio::io::copy(&mut recv, &mut send).await });
    // Until the test is done with it.
    let done = tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()));
    tokio::time::timeout(Duration::from_secs(300), done).await.expect("never told the test is done").unwrap().unwrap();
    assert!(!echoing.is_finished(), "the connection ended: {:?}", echoing.await);
    assert!(arrived.ended().is_none());
    println!("{FAR_PASSED}");
}

#[tokio::test]
#[ignore = "run in its namespace by a_dialer_whose_real_address_disappears_goes_back_to_the_relay_then_direct_from_where_it_is_now"]
async fn near_side() {
    inside("near");
    let far = Far::parse(&std::env::var(FAR_VAR).unwrap());
    yori_proto::timers::use_short();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let through = Through { relay: Arc::new(relay_at(far.relay, far.pin)), key: far.key };
    let dialed = dialer.dial_through("far", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    // What it types comes back, each number once and in order.
    let typing = Typing::start(send, recv);
    until("the connection goes direct", || dialed.via() == Via::Direct).await;
    let (first, back) = (dialed.carried_by(), dialed.times_back_through_the_relay());
    typing.reads_past(typing.written()).await;

    // The test moves this namespace to another network.
    println!("{NEAR_READY}");
    let moved = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    let moved = tokio::time::timeout(Duration::from_secs(60), moved).await.expect("never moved").unwrap().unwrap();
    assert_eq!(moved.trim(), MOVED);
    // Counted, not sampled: a path from the new address proved while the
    // move back is under way takes the connection again within
    // milliseconds of it.
    until("the connection goes back through the relay", || dialed.times_back_through_the_relay() > back).await;
    until("the connection goes direct again", || dialed.via() == Via::Direct && !dialed.carried_by().is(&first)).await;
    typing.reads_past(typing.written()).await;
    assert!(dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

/// The far side's relay at `address`, known by its pin.
fn relay_at(address: SocketAddr, pin: Pin) -> RelayAt {
    RelayAt { host: address.ip().to_string(), port: address.port(), check: Check::Pinned(pin), udp_patience: WAIT }
}

/// Make sure this side runs as `side`, in its namespace.
fn inside(side: &str) {
    let told = std::env::var(SIDE_VAR).ok();
    assert_eq!(told.as_deref(), Some(side), "run only in its namespace, by the test that makes it");
}

/// What the far side told.
struct Far {
    relay: SocketAddr,
    pin: Pin,
    key: yori_net::PublicKey,
    listener: SocketAddr,
}

impl Far {
    fn parse(told: &str) -> Far {
        let parts: Vec<&str> = told.split_whitespace().collect();
        let [relay, pin, key, listener] = parts[..] else { panic!("the far side told {told:?}") };
        Far {
            relay: relay.parse().unwrap(),
            pin: Pin::parse(pin).unwrap(),
            key: yori_net::PublicKey::parse(key).unwrap(),
            listener: listener.parse().unwrap(),
        }
    }
}

/// Nothing seen from the near side's new address carries an id seen
/// from its old one: no connection id the listener or the relay was sent
/// to, and no probe's id; and no port the dialer sent from there.
fn nothing_links_the_two_addresses(seen: &[Seen], far: &Far) {
    let (old, new): (Ipv4Addr, Ipv4Addr) = (NEAR_FIRST.parse().unwrap(), NEAR_SECOND.parse().unwrap());
    let from = |address: Ipv4Addr| seen.iter().filter(move |seen| seen.from == address);
    for (to, whose) in [(far.listener, "the listener"), (far.relay, "the relay")] {
        let ids = |address| -> HashSet<Vec<u8>> {
            let to_them = from(address).filter(|seen| SocketAddr::V4(seen.to) == to);
            to_them.filter_map(|seen| crate::wire::short_header_id(&seen.bytes, ID)).collect()
        };
        let (before, after) = (ids(old), ids(new));
        assert!(
            !before.is_empty() && !after.is_empty(),
            "to {whose}: {} ids before, {} after",
            before.len(),
            after.len()
        );
        assert!(before.is_disjoint(&after), "an id of an old connection to {whose} was seen from the new address");
    }
    // The dialer's place is on a socket of its own on each network: no
    // port it used from the old address shows from the new, to the relay,
    // in a probe or on a straight dial alike.
    let ports = |address| -> HashSet<u16> { from(address).map(|seen| seen.port).collect() };
    let (before, after) = (ports(old), ports(new));
    assert!(before.is_disjoint(&after), "the same port from both addresses: {before:?}, {after:?}");
    let probes =
        |address| -> HashSet<[u8; 8]> { from(address).filter_map(|seen| crate::wire::probe_id(&seen.bytes)).collect() };
    let (before, after) = (probes(old), probes(new));
    assert!(!before.is_empty() && !after.is_empty(), "{} probe ids before, {} after", before.len(), after.len());
    assert!(before.is_disjoint(&after), "a probe from the new address carried an id seen from the old one");
}
