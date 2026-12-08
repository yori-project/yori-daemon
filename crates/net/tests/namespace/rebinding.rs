//! A NAT that rebinds a relayed dialer (the Linux check, automated): in the
//! namespaces of [`Namespaces::behind_a_router`], the dialer reaches the relay
//! through a router that masquerades it. While the connection is relayed, first
//! idle and then typing, the router forgets its mappings (`conntrack -F`), so
//! what the dialer's place sends next leaves from a new port the relay
//! drops, and the relay's answers miss the old one. The dialer sees
//! nothing change on its own interfaces; the relay's silence says it, and
//! the place takes its connection over from a fresh socket. The
//! connection never ends, and nothing typed is lost.

use super::netns::{Namespaces, SIDE_VAR};
use super::{FAR_PASSED, FAR_VAR, Far, MOVED, NEAR_PASSED, NEAR_READY, RELAYED_VAR, inside, relay_at};
use crate::relay_support::{WAIT, until};
use crate::typing::Typing;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Through, Timers, Via};

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_relayed_dialer_whose_nat_forgets_its_mapping_takes_its_relay_over_idle_and_typing() {
    let namespaces = Namespaces::behind_a_router();
    let far_vars = [(SIDE_VAR, "far"), (RELAYED_VAR, "1")];
    let far = namespaces.run(&namespaces.far, "namespace::far_side", &far_vars);
    let told = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let told = told.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (FAR_VAR, told.as_str())];
    let mut near = namespaces.run(&namespaces.near, "namespace::rebinding::near_side", &near_vars);
    for _ in ["idle", "typing"] {
        near.line_starting(NEAR_READY, Duration::from_secs(60));
        namespaces.router_forgets();
        near.tell(MOVED);
    }
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_relayed_dialer_whose_nat_forgets_its_mapping_takes_its_relay_over_idle_and_typing"]
async fn near_side() {
    inside("near");
    let far = Far::parse(&std::env::var(FAR_VAR).unwrap());
    yori_proto::timers::use_short();
    let made = Arc::new(AtomicUsize::new(0));
    let making = made.clone();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).placing(Arc::new(move |ip| {
        let socket = std::net::UdpSocket::bind((ip, 0))?;
        making.fetch_add(1, Ordering::Relaxed);
        quinn::default_runtime().ok_or_else(|| std::io::Error::other("no runtime"))?.wrap_udp_socket(socket)
    }));
    let sockets = || made.load(Ordering::Relaxed);
    let through = Through { relay: Arc::new(relay_at(far.relay, far.pin)), key: far.key };
    let dialed = dialer.dial_through("far", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();

    // Idle: the relay's silence is found by its periodic ping.
    let before = sockets();
    println!("{NEAR_READY}");
    told_moved().await;
    // Its ping every 10 s, and the answer wait after it.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while sockets() == before {
        assert!(tokio::time::Instant::now() < deadline, "never taken over while idle");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Typing: found by the early ping after what was sent went unheard.
    let typing = Typing::start(send, recv);
    typing.reads_past(typing.written() + 10).await;
    let before = sockets();
    println!("{NEAR_READY}");
    told_moved().await;
    until("the place takes its relay over while typing", || sockets() > before).await;
    typing.reads_past(typing.written() + 10).await;
    assert_eq!(dialed.via(), Via::Relayed);
    assert!(dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

/// Once the test says it made the router forget.
async fn told_moved() {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    let line = tokio::time::timeout(WAIT * 6, line).await.expect("never told").unwrap().unwrap();
    assert_eq!(line.trim(), MOVED);
}
