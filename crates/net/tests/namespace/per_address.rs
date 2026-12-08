//! A dialer's place with a socket for each address and epoch, in the
//! namespaces of [`super::netns`] (the
//! Linux checks): a link deleted and made again with its name and address
//! is another interface, and nothing leaves the old sockets after the look
//! that sees it; a connection to the relay over TCP whose epoch ends sends
//! one reset from its old port, and one more for each relay segment still
//! in flight, then nothing; and a carrier flap on a second network the
//! machine is on touches nothing of the first: no take-over, and nothing
//! from the first's socket crosses the second.

use super::capture::{Capture, Segment};
use super::netns::{FAR_LINK, FAR_SECOND_LINK, NEAR_FIRST, NEAR_ON_SECOND_LINK, Namespaces, SIDE_VAR};
use super::recording::{Recorded, moved, sent_by_sockets_upto};
use super::{EVERY_ADDRESS_VAR, FAR_PASSED, FAR_VAR, Far, NEAR_PASSED, NEAR_READY, RELAYED_VAR, inside, relay_at};
use super::{MOVED, netns};
use crate::relay_support::until;
use crate::typing::Typing;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt as _;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Through, Timers, Via};
use yori_net::relay::{RelayPlaces, SystemNetworks};

/// What the near side of the second-network check says of the socket its
/// connection to the relay goes out of.
const FIRST_PORT: &str = "yori-netns-near first port ";

/// What the near side of the TCP check says once a look begun after its
/// link bounced is done: when, in microseconds since the Unix epoch, on
/// the clock tcpdump stamps what it captures by.
const LOOKED: &str = "yori-netns-near looked ";

/// The far side, run with the variables `far` adds, and the near side
/// `near` (a test of `module`): both, the near one once it is ready to
/// move, and what the far one told.
pub(super) fn sides_of(
    namespaces: &Namespaces,
    module: &str,
    near: &str,
    far: &[(&str, &str)],
) -> (netns::Side, netns::Side, Far) {
    let far_vars = [&[(SIDE_VAR, "far")], far].concat();
    let far = namespaces.run(&namespaces.far, "namespace::far_side", &far_vars);
    let told = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let told = told.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (FAR_VAR, told.as_str())];
    let near = namespaces.run(&namespaces.near, &format!("namespace::{module}::{near}"), &near_vars);
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    (far, near, Far::parse(&told))
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_link_made_again_with_its_name_and_address_sends_nothing_from_the_old_sockets() {
    let namespaces = Namespaces::make();
    let (far, mut near, _) = sides(&namespaces, "near_made_again", &[]);
    namespaces.near_link_made_again();
    near.tell(MOVED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
}

#[tokio::test]
#[ignore = "run in its namespace by a_link_made_again_with_its_name_and_address_sends_nothing_from_the_old_sockets"]
async fn near_made_again() {
    inside("near");
    let near = Near::dials(Duration::from_secs(5)).await;
    until("the connection goes direct", || near.dialed.via() == Via::Direct).await;
    near.typing.reads_past(near.typing.written()).await;
    let (carried, before) = (near.dialed.carried_by(), near.recorded.made());
    println!("{NEAR_READY}");
    moved().await;
    // Another interface where the first was: its sockets close at the look
    // that sees it, and the place goes on from a new one there.
    until("the place goes on from a new socket", || near.recorded.made() > before).await;
    let saw = near.recorded.made.lock().unwrap()[before].0;
    let direct_again = || near.dialed.via() == Via::Direct && !near.dialed.carried_by().is(&carried);
    until("the connection goes direct again from the new socket", direct_again).await;
    near.typing.reads_past(near.typing.written()).await;
    let older = sent_by_sockets_upto(&near.recorded.sent, before, None, saw);
    assert!(older.is_empty(), "an old socket sent once the new link was seen, to {older:?}");
    assert!(near.dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_relay_connection_over_tcp_whose_epoch_ends_sends_one_reset_from_its_port_then_nothing() {
    let namespaces = Namespaces::make();
    let capture = Capture::tcp(&namespaces.far, FAR_LINK);
    let (far, mut near, told) = sides(&namespaces, "near_over_tcp", &[(RELAYED_VAR, "1")]);
    let SocketAddr::V4(relay) = told.relay else { panic!("the far side's relay is not on IPv4") };
    namespaces.near_link_bounces();
    near.tell(MOVED);
    let looked = near.line_starting(LOOKED, Duration::from_secs(60));
    let looked = UNIX_EPOCH + Duration::from_micros(looked.trim_start_matches(LOOKED).trim().parse().unwrap());
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(60));
    one_reset_then_nothing(&capture.stop_tcp(), relay, looked);
}

/// The near side's first connection to `relay` over TCP ended with a reset
/// from its port, never a FIN; after the look that saw its epoch end
/// (`looked`, done by then), nothing left that port but resets to the
/// relay, at most one and one more for each segment the relay sent it
/// meanwhile. A later connection from another port, opened once the old
/// one was reset, took its place: the take-over that follows the look,
/// which may come before the near side's own look after the move is done.
fn one_reset_then_nothing(segments: &[Segment], relay: SocketAddrV4, looked: SystemTime) {
    let near: Ipv4Addr = NEAR_FIRST.parse().unwrap();
    let opened = segments.iter().find(|segment| segment.from.ip() == &near && segment.to == relay && segment.opens());
    let old = opened.expect("no connection to the relay over TCP").from;
    assert!(!segments.iter().any(|segment| segment.from == old && segment.is_fin()), "the old port sent a FIN");
    let reset = segments.iter().find(|segment| segment.from == old && segment.is_reset());
    let reset = reset.expect("the old port sent no reset").at;
    let after: Vec<&Segment> = segments.iter().filter(|segment| segment.at > looked).collect();
    let from_old: Vec<&&Segment> = after.iter().filter(|segment| segment.from == old).collect();
    assert!(from_old.iter().all(|segment| segment.is_reset() && segment.to == relay), "after the look: {from_old:?}");
    let answered = after.iter().filter(|segment| segment.from == relay && segment.to == old).count();
    assert!(from_old.len() <= 1 + answered, "{} resets for {answered} segments in flight", from_old.len());
    let opened_since = |segment: &&Segment| segment.at > reset && segment.from.ip() == &near && segment.from != old;
    let again = segments.iter().filter(opened_since).any(Segment::opens);
    assert!(again, "no connection from another port took the old one's place");
}

#[tokio::test]
#[ignore = "run in its namespace by a_relay_connection_over_tcp_whose_epoch_ends_sends_one_reset_from_its_port_then_nothing"]
async fn near_over_tcp() {
    inside("near");
    let near = Near::dials(Duration::ZERO).await;
    near.typing.reads_past(near.typing.written() + 20).await;
    let before = near.recorded.made();
    println!("{NEAR_READY}");
    moved().await;
    // The link drops and comes back: a new epoch. The connection over TCP
    // from the old socket's address is reset at the look that sees it, and
    // the place takes it over from a new socket, over TCP again, nothing
    // typed lost.
    near.networks.looked_again().await;
    let looked = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    println!("{LOOKED}{}", looked.as_micros());
    until("the place goes on from a new socket", || near.recorded.made() > before).await;
    near.typing.reads_past(near.typing.written() + 20).await;
    assert_eq!(near.dialed.via(), Via::Relayed);
    assert!(near.dialed.ended().is_none());
    println!("{NEAR_PASSED}");
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_carrier_flap_on_a_second_network_moves_nothing_on_the_first() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    namespaces.second_default_route();
    // The connection's path is on the first network, the one the flap
    // must leave alone: the far listener is on the second too, and a pong
    // there could otherwise come back first.
    namespaces.second_link_answers_nothing();
    let capture = Capture::start(&namespaces.far, FAR_SECOND_LINK);
    let first_link = Capture::start(&namespaces.far, FAR_LINK);
    // The far listener is bound to every address, as a daemon's is, so it
    // is on the second network too: one bound to its first address alone
    // sends nothing over its second link.
    let (far, mut near, _) = sides(&namespaces, "near_on_two", &[(EVERY_ADDRESS_VAR, "1")]);
    namespaces.second_link_bounces();
    near.tell(MOVED);
    let first = near.line_starting(FIRST_PORT, Duration::from_secs(120));
    let first: u16 = first.trim_start_matches(FIRST_PORT).parse().unwrap();
    near.passes(NEAR_PASSED, Duration::from_secs(60));
    far.passes(FAR_PASSED, Duration::from_secs(60));
    let seen = capture.stop();
    let near_first: Ipv4Addr = NEAR_FIRST.parse().unwrap();
    let crossed: Vec<_> = seen.iter().filter(|seen| seen.port == first || seen.from == near_first).collect();
    assert!(crossed.is_empty(), "the first network's socket crossed the second: {crossed:?}");
    // The far side pinged the second network's socket, which it was told:
    // the capture saw that link at work.
    let second: Ipv4Addr = NEAR_ON_SECOND_LINK.parse().unwrap();
    assert!(seen.iter().any(|seen| *seen.to.ip() == second), "nothing crossed the second link");
    // Each network sees probes of its own pair of sockets: probes went on each,
    // never under an id the other network saw.
    let probe_ids = |seen: &[super::capture::Seen]| -> std::collections::HashSet<[u8; 8]> {
        seen.iter().filter_map(|seen| crate::wire::probe_id(&seen.bytes)).collect()
    };
    let (on_first, on_second) = (probe_ids(&first_link.stop()), probe_ids(&seen));
    assert!(
        !on_first.is_empty() && !on_second.is_empty(),
        "{} probe ids on the first, {} on the second",
        on_first.len(),
        on_second.len()
    );
    assert!(on_first.is_disjoint(&on_second), "a probe id seen on both networks");
}

#[tokio::test]
#[ignore = "run in its namespace by a_carrier_flap_on_a_second_network_moves_nothing_on_the_first"]
async fn near_on_two() {
    inside("near");
    let near = Near::dials(Duration::from_secs(5)).await;
    until("the connection goes direct", || near.dialed.via() == Via::Direct).await;
    near.typing.reads_past(near.typing.written()).await;
    let relay_socket = near.socket_sending_to(near.far.relay).expect("nothing went to the relay");
    let (carried, before) = (near.dialed.carried_by(), near.recorded.made());
    println!("{NEAR_READY}");
    moved().await;
    let second = IpAddr::from(NEAR_ON_SECOND_LINK.parse::<Ipv4Addr>().unwrap());
    let rebound = || near.recorded.made.lock().unwrap()[before..].iter().any(|(_, local)| local.ip() == second);
    until("the second network's socket is bound again", rebound).await;
    let flapped = std::time::Instant::now();
    // The path and the connection to the relay stay where they were, past
    // the time a path unanswered counts as quiet.
    let carrying_until = tokio::time::Instant::now() + yori_proto::timers::get().direct_quiet * 2;
    while tokio::time::Instant::now() < carrying_until {
        near.typing.reads_past(near.typing.written() + 20).await;
        assert!(near.dialed.via() == Via::Direct && near.dialed.carried_by().is(&carried), "the path moved");
    }
    // No take-over: no handshake to the relay since, from any socket, and
    // nothing to it from another socket than the one it was on.
    let sent = near.recorded.sent.lock().unwrap();
    let to_relay = sent.iter().filter(|s| s.to == near.far.relay && s.at > flapped);
    let moved: Vec<_> = to_relay.filter(|s| s.long_header || s.socket != relay_socket).collect();
    assert!(moved.is_empty(), "the connection to the relay was taken over: {moved:?}");
    drop(sent);
    let port = near.recorded.made.lock().unwrap()[relay_socket - 1].1.port();
    println!("{FIRST_PORT}{port}");
    println!("{NEAR_PASSED}");
}

/// [`sides_of`], for a test of this module.
fn sides(namespaces: &Namespaces, near: &str, far: &[(&str, &str)]) -> (netns::Side, netns::Side, Far) {
    sides_of(namespaces, "per_address", near, far)
}

/// The near side's dialer, its place's sockets recorded and what it says
/// kept, dialed through the far side's relay (its UDP given
/// `udp_patience`), typing through.
pub(super) struct Near {
    pub far: Far,
    pub recorded: Recorded,
    pub said: Arc<std::sync::Mutex<Vec<String>>>,
    /// The process's networks, whose looks a test waits on.
    pub networks: SystemNetworks,
    pub dialed: Connection,
    pub typing: Typing,
    _dialer: Dialer,
}

impl Near {
    pub(super) async fn dials(udp_patience: Duration) -> Near {
        let far = Far::parse(&std::env::var(FAR_VAR).unwrap());
        yori_proto::timers::use_short();
        let recorded = Recorded::default();
        let networks = SystemNetworks::new(Arc::new(|line| eprintln!("{line}")));
        let said: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let saying = said.clone();
        let log = Arc::new(move |line: String| saying.lock().unwrap().push(line));
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
            .placed(RelayPlaces::new(Some(log), Some(networks.clone())))
            .placing(recorded.placing());
        let relay = yori_relay_client::RelayAt { udp_patience, ..relay_at(far.relay, far.pin) };
        let through = Through { relay: Arc::new(relay), key: far.key };
        let dialed = dialer.dial_through("far", &[], &through, ALPN).await.unwrap();
        let (mut send, recv) = dialed.open_stream().await.unwrap();
        send.write_all(b"hello").await.unwrap();
        let typing = Typing::start(send, recv);
        Near { far, recorded, said, networks, dialed, typing, _dialer: dialer }
    }

    /// The number of the socket that first sent to `to`.
    fn socket_sending_to(&self, to: SocketAddr) -> Option<usize> {
        self.recorded.sent.lock().unwrap().iter().find(|sent| sent.to == to).map(|sent| sent.socket)
    }
}
