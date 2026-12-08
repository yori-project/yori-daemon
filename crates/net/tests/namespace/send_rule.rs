//! The send rule on Linux, in the namespaces of [`super::netns`] (the
//! root tests): a tunnel taking the route to the far side, and apart, a policy
//! by source sending the near side's first address's packets there by another
//! link. At a dialer, the tunnel's look takes the relay connection over from
//! the tunnel's address and ends the path; under the policy, nothing goes
//! toward the far side from the first address, the relay included, until it is
//! lifted. At a listener, the path's packets and its relay connection's stop at
//! the look, under the policy too. Nothing of the old flows leaves from the
//! first address once a look begun after the change is done (the side's
//! own looks say when), as each side's own sockets record it.

use super::netns::{FAR, NEAR_FIRST, NEAR_ON_SECOND_LINK, Namespaces, SIDE_VAR};
use super::per_address::{Near, sides_of};
use super::recording::{Recorded, Sent, moved};
use super::{FAR_PASSED, MOVED, NEAR_PASSED, NEAR_READY, Taking, inside, relay_at};
use crate::relay_support::{WAIT, until};
use crate::relayed::{accept, go_to};
use crate::typing::Typing;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Listener, Through, Timers, Via};
use yori_net::relay::SystemNetworks;
use yori_relay_protocol::pin::Pin;
use yori_test_relay::{Options, TestRelay};

/// What a near side says once nothing goes from the first address any
/// more, for the test to lift the policy; and what the test tells it then.
const STOPPED: &str = "yori-netns-near stopped";
const LIFTED: &str = "lifted";

/// What a listener's near side says once its checks are done: it keeps
/// its listener while the far side's dialer reads back what it typed.
const CHECKED: &str = "yori-netns-near checked";

/// What the far side of a listener's test says of its relay, and the near
/// side of the listener it is, and the variable that tells each the other.
const FAR_RELAY: &str = "yori-netns-far relay ";
const NEAR_KEY: &str = "yori-netns-near key ";
const RELAY_VAR: &str = "YORI_TEST_NETNS_RELAY";

fn first() -> IpAddr {
    IpAddr::from(NEAR_FIRST.parse::<Ipv4Addr>().unwrap())
}

fn far() -> IpAddr {
    IpAddr::from(FAR.parse::<Ipv4Addr>().unwrap())
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_tunnel_taking_a_dialer_s_route_takes_its_relay_over_from_the_tunnel_and_ends_its_path_at_the_look() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    let (far, mut near, _) = sides_of(&namespaces, "send_rule", "near_dials_into_a_tunnel", &[]);
    namespaces.near_route_moves();
    near.tell(MOVED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
}

#[tokio::test]
#[ignore = "run in its namespace by a_tunnel_taking_a_dialer_s_route_takes_its_relay_over_from_the_tunnel_and_ends_its_path_at_the_look"]
async fn near_dials_into_a_tunnel() {
    inside("near");
    let near = Near::dials(Duration::from_secs(5)).await;
    until("the connection goes direct", || near.dialed.via() == Via::Direct).await;
    near.typing.reads_past(near.typing.written()).await;
    let before = near.recorded.made();
    println!("{NEAR_READY}");
    moved().await;
    // The look that sees the tunnel silences every flow from the first
    // address to the far side, then takes the relay over from a socket on
    // the tunnel's address.
    let looked = looked_again(&near.networks).await;
    let tunnel = IpAddr::from(NEAR_ON_SECOND_LINK.parse::<Ipv4Addr>().unwrap());
    let on_tunnel = || near.recorded.made.lock().unwrap()[before..].iter().any(|(_, local)| local.ip() == tunnel);
    until("a socket on the tunnel's address takes the relay over", on_tunnel).await;
    until("the path ends", || near.dialed.via() == Via::Relayed).await;
    near.typing.reads_past(near.typing.written() + 20).await;
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let old = sent_from_since(&near.recorded.sent, first(), far(), looked);
    assert!(old.is_empty(), "sent from the first address to the far side after the look: {old:?}");
    assert!(near.dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_policy_by_source_on_a_dialer_s_first_address_stops_everything_from_it_at_the_look_until_it_is_lifted() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    let (far, mut near, _) = sides_of(&namespaces, "send_rule", "near_dials_under_a_policy", &[]);
    namespaces.near_source_policy();
    near.tell(MOVED);
    near.line_starting(STOPPED, Duration::from_secs(60));
    namespaces.near_source_policy_lifted();
    near.tell(LIFTED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
}

#[tokio::test]
#[ignore = "run in its namespace by a_policy_by_source_on_a_dialer_s_first_address_stops_everything_from_it_at_the_look_until_it_is_lifted"]
async fn near_dials_under_a_policy() {
    inside("near");
    let near = Near::dials(Duration::from_secs(5)).await;
    until("the connection goes direct", || near.dialed.via() == Via::Direct).await;
    near.typing.reads_past(near.typing.written()).await;
    println!("{NEAR_READY}");
    moved().await;
    // The look that sees the policy fails every pair from the first
    // address to the far side (the route from it leaves by the second
    // link): the take-over finds none that holds, and sends nothing.
    let looked = looked_again(&near.networks).await;
    let no_way = || near.said.lock().unwrap().iter().any(|line| line.contains("holds the send rule"));
    until("the take-over finds no way to the relay that holds", no_way).await;
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let old = sent_from_since(&near.recorded.sent, first(), far(), looked);
    assert!(old.is_empty(), "sent from the first address to the far side under the policy: {old:?}");
    println!("{STOPPED}");
    lifted().await;
    let written = near.typing.written();
    near.typing.reads_past(written + 20).await;
    assert!(near.dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_tunnel_taking_a_listener_s_route_stops_its_path_and_its_relay_connection_from_the_first_address_at_the_look() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    let (far, mut near) = listener_sides(&namespaces, "near_listens_into_a_tunnel");
    namespaces.near_route_moves();
    near.tell(MOVED);
    near.line_starting(CHECKED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
    near.passes(NEAR_PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_tunnel_taking_a_listener_s_route_stops_its_path_and_its_relay_connection_from_the_first_address_at_the_look"]
async fn near_listens_into_a_tunnel() {
    inside("near");
    let near = Listening::starts().await;
    moved().await;
    // The look that sees the tunnel silences the path and the relay
    // connection from the first address; the take-over goes from the
    // tunnel's address, set through pktinfo.
    let looked = looked_again(&near.networks).await;
    let tunnel = IpAddr::from(NEAR_ON_SECOND_LINK.parse::<Ipv4Addr>().unwrap());
    let from_tunnel = || near.recorded.sent.lock().unwrap().iter().any(|s| goes(s, tunnel, far()));
    until("the relay is taken over from the tunnel's address", from_tunnel).await;
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let old = sent_from_since(&near.recorded.sent, first(), far(), looked);
    assert!(old.is_empty(), "sent from the first address to the far side after the look: {old:?}");
    assert!(near.arrived.ended().is_none());
    near.passes().await;
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_policy_by_source_on_a_listener_s_first_address_stops_its_path_and_its_relay_connection_until_it_is_lifted() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    let (far, mut near) = listener_sides(&namespaces, "near_listens_under_a_policy");
    namespaces.near_source_policy();
    near.tell(MOVED);
    near.line_starting(STOPPED, Duration::from_secs(60));
    namespaces.near_source_policy_lifted();
    near.tell(LIFTED);
    near.line_starting(CHECKED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
    near.passes(NEAR_PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_policy_by_source_on_a_listener_s_first_address_stops_its_path_and_its_relay_connection_until_it_is_lifted"]
async fn near_listens_under_a_policy() {
    inside("near");
    let near = Listening::starts().await;
    moved().await;
    // The look that sees the policy silences everything from the first
    // address to the far side: its path's keepalives and its relay
    // connection's packets, which went every `direct_keepalive` at most
    // before it.
    let looked = looked_again(&near.networks).await;
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let old = sent_from_since(&near.recorded.sent, first(), far(), looked);
    assert!(old.is_empty(), "sent from the first address to the far side under the policy: {old:?}");
    println!("{STOPPED}");
    lifted().await;
    let last = || near.recorded.sent.lock().unwrap().iter().rev().find(|s| goes(s, first(), far())).map(|s| s.at);
    let again = || last().is_some_and(|last| last > looked);
    until("the relay connection and the session go on from the first address", again).await;
    assert!(near.arrived.ended().is_none());
    near.passes().await;
}

/// Once a look begun after the test moved this side is done, every pair
/// it holds evaluated: when, as this side's clock has it. The look that
/// sees the change is this one or an earlier one, so from here nothing
/// of the old pair may go.
pub(super) async fn looked_again(networks: &SystemNetworks) -> Instant {
    networks.looked_again().await;
    Instant::now()
}

/// Where `sent` went from `from` to `to`'s machine after `since`.
fn sent_from_since(sent: &Mutex<Vec<Sent>>, from: IpAddr, to: IpAddr, since: Instant) -> Vec<SocketAddr> {
    let sent = sent.lock().unwrap();
    sent.iter().filter(|s| s.at > since && goes(s, from, to)).map(|s| s.to).collect()
}

/// Whether `sent` went from `from` to `to`'s machine.
fn goes(sent: &Sent, from: IpAddr, to: IpAddr) -> bool {
    sent.from == from && sent.to.ip().to_canonical() == to
}

/// Once the test says it lifted the policy.
async fn lifted() {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    let line = tokio::time::timeout(WAIT * 6, line).await.expect("never lifted").unwrap().unwrap();
    assert_eq!(line.trim(), LIFTED);
}

/// A listener's test's sides: the far one's relay, and its dialer once it
/// is told the near listener's key; the near one, once it is ready.
fn listener_sides(namespaces: &Namespaces, near: &str) -> (super::netns::Side, super::netns::Side) {
    let mut far = namespaces.run(&namespaces.far, "namespace::send_rule::far_dials", &[(SIDE_VAR, "far")]);
    let relay = far.line_starting(FAR_RELAY, Duration::from_secs(60));
    let relay = relay.trim_start_matches(FAR_RELAY).to_string();
    let near_vars = [(SIDE_VAR, "near"), (RELAY_VAR, relay.as_str())];
    let near = namespaces.run(&namespaces.near, &format!("namespace::send_rule::{near}"), &near_vars);
    let key = near.line_starting(NEAR_KEY, Duration::from_secs(60));
    far.tell(key.trim_start_matches(NEAR_KEY));
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    (far, near)
}

#[tokio::test]
#[ignore = "run in its namespace by the listener's tests of this module"]
async fn far_dials() {
    inside("far");
    yori_proto::timers::use_short();
    let at: SocketAddr = format!("{FAR}:0").parse().unwrap();
    // The relay program, in this namespace, which its child inherits.
    let relay = TestRelay::with(Options { listen: Some(at), ..Options::default() }).await;
    println!("{FAR_RELAY}{} {}", relay.udp_addr(), relay.pin());
    let key = read_line().await;
    let key = yori_net::PublicKey::parse(key.trim()).unwrap();
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let through = Through { relay: Arc::new(relay_at(relay.udp_addr(), relay.pin())), key };
    let dialed = dialer.dial_through("near", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let typing = Typing::start(send, recv);
    // Until the test is done with it.
    let done = tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()));
    tokio::time::timeout(Duration::from_secs(300), done).await.expect("never told the test is done").unwrap().unwrap();
    typing.reads_past(typing.written()).await;
    assert!(dialed.ended().is_none());
    println!("{FAR_PASSED}");
}

/// One line of standard input.
async fn read_line() -> String {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    tokio::time::timeout(WAIT * 6, line).await.expect("never told").unwrap().unwrap()
}

/// The near side's listener, on a socket bound to every address whose
/// sends are recorded, at the far side's relay, its session from the far
/// side's dialer echoed and let go direct.
struct Listening {
    recorded: Recorded,
    networks: SystemNetworks,
    arrived: yori_net::quic::Connection,
    _taking: Taking,
}

impl Listening {
    async fn starts() -> Listening {
        yori_proto::timers::use_short();
        let told = std::env::var(RELAY_VAR).unwrap();
        let (relay, pin) = told.split_once(' ').unwrap();
        let (relay, pin): (SocketAddr, Pin) = (relay.parse().unwrap(), Pin::parse(pin).unwrap());
        let recorded = Recorded::default();
        let udp = recorded.socket(std::net::UdpSocket::bind("0.0.0.0:0").unwrap()).unwrap();
        let key = DeviceKey::generate().unwrap();
        let networks = SystemNetworks::new(Arc::new(|line| eprintln!("{line}")));
        let log = Arc::new(|line| eprintln!("{line}"));
        let mut listener = Listener::on_socket(udp, &key, Timers::default(), log, Some(networks.clone())).unwrap();
        go_to(&listener, relay_at(relay, pin)).await;
        println!("{NEAR_KEY}{}", key.public());
        let arrived = accept(&mut listener).await;
        let (mut send, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
        recv.read_exact(&mut [0u8; 5]).await.unwrap();
        let _taking = Taking::moves_at(listener);
        arrived.go_direct();
        tokio::spawn(async move { tokio::io::copy(&mut recv, &mut send).await });
        until("the connection goes direct", || arrived.via() == Via::Direct).await;
        println!("{NEAR_READY}");
        Listening { recorded, networks, arrived, _taking }
    }

    /// Its checks are done: it keeps its listener until the test is done
    /// with the far side, then says it passed.
    async fn passes(self) {
        println!("{CHECKED}");
        let done = read_line().await;
        assert_eq!(done.trim(), "done");
        assert!(self.arrived.ended().is_none());
        println!("{NEAR_PASSED}");
    }
}
