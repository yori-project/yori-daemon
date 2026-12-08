//! The process's networks by state, on Linux (tests run as root): in network
//! namespaces of the test's own, a near one joined through a bridge (in a
//! namespace of its own, the switch) to a router, its default route through it.
//! A listener in the near namespace, at a relay there, holds the process's
//! looks, whose log says each epoch that ends. The near link dropped and
//! brought back ends its epoch, for its carrier: once, or twice when a look
//! falls between the drop and the return, each carrier change a look sees being
//! a move; the router swapped for another at the same address, with
//! another hardware address, the near link's carrier never changing, ends the
//! epoch too, for its router.

use super::inside;
use super::netns::{Namespaces, SIDE_VAR, sudo};
use crate::relay_support::TestRelayExt as _;
use crate::relayed::go_to;
use std::sync::Arc;
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::quic::{Listener, Timers};
use yori_net::relay::SystemNetworks;
use yori_test_relay::TestRelay;

const NEAR: &str = "10.80.0.11";
const ROUTER: &str = "10.80.0.1";
const NEAR_LINK: &str = "n0";

/// What the near side says once it is at its relay, before each line of
/// its process's log, and once a look begun after the test said the link
/// is back is done; and what the test says then.
const SIDE: &str = "yori-netns-epochs ";
const READY: &str = "yori-netns-epochs ready";
const SAID: &str = "yori-netns-epochs said ";
const LOOKED: &str = "yori-netns-epochs looked";
const PASSED: &str = "yori-netns-epochs passed";
const BACK: &str = "back";

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_link_dropped_and_back_ends_its_epoch_and_a_router_swapped_at_the_same_address_ends_one_without_a_carrier_change() {
    let namespaces = behind_a_switch();
    let mut near = namespaces.run(&namespaces.near, "namespace::epochs::near_side", &[(SIDE_VAR, "near")]);
    near.line_starting(READY, Duration::from_secs(60));
    ping_the_router(&namespaces);
    // The router's hardware address is known, and the looks remember it.
    std::thread::sleep(Duration::from_secs(1));

    sudo(&[
        "sh",
        "-c",
        &format!("ip -n {0} link set {NEAR_LINK} down && ip -n {0} link set {NEAR_LINK} up", namespaces.near),
    ]);
    sudo(&["ip", "-n", &namespaces.near, "route", "replace", "default", "via", ROUTER, "dev", NEAR_LINK]);
    near.tell(BACK);
    let said = said_until_looked(&near);
    let carrier = format!("{SAID}yori: the network on {NEAR_LINK} changed (carrier)");
    assert!(!said.is_empty() && said.iter().all(|line| *line == carrier), "{said:?}");
    ping_the_router(&namespaces);
    std::thread::sleep(Duration::from_secs(1));

    // Another router at the same address: the near link's carrier stays,
    // its neighbour entry for the router forgotten and found again.
    // Its link first, which takes its peer on the switch with it at once:
    // a namespace deleted is torn down later, its links with it.
    let router = namespaces.router.as_deref().unwrap();
    sudo(&["ip", "-n", router, "link", "del", "r0"]);
    sudo(&["ip", "netns", "del", router]);
    router_joins(&namespaces);
    sudo(&["ip", "-n", &namespaces.near, "neigh", "flush", "dev", NEAR_LINK]);
    ping_the_router(&namespaces);
    let said = near.line_starting(SAID, Duration::from_secs(10));
    assert_eq!(said, format!("{SAID}yori: the network on {NEAR_LINK} changed (router)"), "or before it, a second");
    near.passes(PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_link_dropped_and_back_ends_its_epoch_and_a_router_swapped_at_the_same_address_ends_one_without_a_carrier_change"]
async fn near_side() {
    inside("near");
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let networks = SystemNetworks::new(Arc::new(|line| println!("{SAID}{line}")));
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let key = DeviceKey::generate().unwrap();
    let listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), Some(networks.clone())).unwrap();
    go_to(&listener, relay.at()).await;
    println!("{READY}");
    assert_eq!(read_line().await.trim(), BACK);
    networks.looked_again().await;
    println!("{LOOKED}");
    read_line().await;
    println!("{PASSED}");
}

/// The next line the test tells this side.
async fn read_line() -> String {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    line.await.unwrap().unwrap()
}

/// What the near side's log said until it said it looked again.
fn said_until_looked(near: &super::netns::Side) -> Vec<String> {
    let mut said = Vec::new();
    loop {
        let line = near.line_starting(SIDE, Duration::from_secs(10));
        if line == LOOKED {
            return said;
        }
        said.push(line);
    }
}

/// The near namespace, a switch (the far namespace, holding a bridge) and
/// a router at [`ROUTER`], the near one's default route through it.
fn behind_a_switch() -> Namespaces {
    let namespaces = Namespaces::three();
    let (near, switch) = (namespaces.near.as_str(), namespaces.far.as_str());
    sudo(&["ip", "-n", near, "link", "add", NEAR_LINK, "type", "veth", "peer", "name", "s0", "netns", switch]);
    sudo(&["ip", "-n", near, "addr", "add", &format!("{NEAR}/24"), "dev", NEAR_LINK]);
    sudo(&["ip", "-n", switch, "link", "add", "br0", "type", "bridge"]);
    sudo(&["ip", "-n", switch, "link", "set", "s0", "master", "br0"]);
    for (name, link) in [(near, "lo"), (near, NEAR_LINK), (switch, "s0"), (switch, "br0")] {
        sudo(&["ip", "-n", name, "link", "set", link, "up"]);
    }
    router_joins(&namespaces);
    sudo(&["ip", "-n", near, "route", "replace", "default", "via", ROUTER, "dev", NEAR_LINK]);
    namespaces
}

/// A router namespace, made anew, at [`ROUTER`] on the switch: its link
/// gets a hardware address of its own each time.
fn router_joins(namespaces: &Namespaces) {
    let (router, switch) = (namespaces.router.as_deref().unwrap(), namespaces.far.as_str());
    sudo(&["ip", "netns", "add", router]);
    sudo(&["ip", "-n", router, "link", "add", "r0", "type", "veth", "peer", "name", "s1", "netns", switch]);
    sudo(&["ip", "-n", router, "addr", "add", &format!("{ROUTER}/24"), "dev", "r0"]);
    sudo(&["ip", "-n", router, "link", "set", "r0", "up"]);
    sudo(&["ip", "-n", switch, "link", "set", "s1", "master", "br0"]);
    sudo(&["ip", "-n", switch, "link", "set", "s1", "up"]);
}

/// The near namespace reaches the router, so it holds a neighbour entry
/// for it.
fn ping_the_router(namespaces: &Namespaces) {
    sudo(&["ip", "netns", "exec", &namespaces.near, "ping", "-c", "1", "-W", "2", ROUTER]);
}
