//! A dialer whose network changes under the same address (the Linux check,
//! automated): in the namespaces of [`super::netns`], while the connection is
//! direct, the dialer's link drops and comes back with the address it had, as
//! when another network leases the machine the same one; then what it sends to
//! the far side takes another link, from another address, while the first
//! stays, as when a tunnel takes its routes. Each is a move: the dialer's place
//! goes on from a new socket each time, the connection never ending, nothing
//! typed lost. After the first, nothing of a socket from before sends
//! from the address again, the path pinned there stopping with them, and
//! the connection goes direct again from the new socket; after the
//! second, the send rule fails for every pair from the first address to
//! the far side, the relay is taken over over the second link and the
//! connection goes on through it, staying there as typing goes on (the far
//! side's listener, bound to its first address alone, sends nothing on
//! its second link), and from the look that saw the route move none of
//! the dialer's sockets sends anything from the first address. A
//! companion test binds the far side's listener as a daemon does, to
//! every address, telling its second link's too: after the route moves
//! the connection goes direct again, over the second link. Before each
//! move, for as long as the system
//! takes to say so, a datagram pinned there may still go: what the
//! dialer's sockets send is recorded as they send it, since the wire
//! shows when a datagram crossed, not when it was sent (one may wait for
//! its new route's neighbour to answer).

use super::capture::Capture;
use super::netns::{FAR_ON_SECOND_LINK, FAR_SECOND_LINK, NEAR_FIRST, NEAR_ON_SECOND_LINK, Namespaces, SIDE_VAR};
use super::recording::{Recorded, moved, sent_by_sockets_upto};
use super::send_rule::looked_again;
use super::{EVERY_ADDRESS_VAR, FAR_PASSED, FAR_VAR, Far, MOVED, NEAR_PASSED, NEAR_READY, inside, relay_at};
use crate::relay_support::until;
use crate::typing::Typing;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Through, Timers, Via};
use yori_net::relay::{RelayPlaces, SystemNetworks};

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_dialer_whose_network_changes_under_the_same_address_goes_on_from_a_new_socket_each_time() {
    let namespaces = Namespaces::make();
    namespaces.second_link();
    let capture = Capture::start(&namespaces.far, FAR_SECOND_LINK);
    let far = namespaces.run(&namespaces.far, "namespace::far_side", &[(SIDE_VAR, "far")]);
    let told = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let told = told.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (FAR_VAR, told.as_str())];
    let mut near = namespaces.run(&namespaces.near, "namespace::same_address::near_side", &near_vars);
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    namespaces.near_link_bounces();
    near.tell(MOVED);
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    namespaces.near_route_moves();
    near.tell(MOVED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(30));
    let second: Ipv4Addr = NEAR_ON_SECOND_LINK.parse().unwrap();
    let seen = capture.stop();
    assert!(seen.iter().any(|seen| seen.from == second), "nothing went over the second link from its address");
    // The far side's listener, bound to its first address, answers nothing
    // over its second link: the rule fails for that pair there.
    let port = Far::parse(&told).listener.port();
    let answered: Vec<_> = seen.iter().filter(|seen| seen.port == port).collect();
    assert!(answered.is_empty(), "the far listener's port on its second link: {answered:?}");
}

#[tokio::test]
#[ignore = "run in its namespace by a_dialer_whose_network_changes_under_the_same_address_goes_on_from_a_new_socket_each_time"]
async fn near_side() {
    inside("near");
    let far = Far::parse(&std::env::var(FAR_VAR).unwrap());
    yori_proto::timers::use_short();
    let recorded = Recorded::default();
    // This side's process hears what its system says of its networks, as
    // `yori` and the daemon do: a link that comes back with its address is
    // seen only so.
    let networks = SystemNetworks::new(Arc::new(|line| eprintln!("{line}")));
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
        .placed(RelayPlaces::new(None, Some(networks.clone())))
        .placing(recorded.placing());
    let sockets = || recorded.made();
    let (sent, made) = (recorded.sent.clone(), recorded.made.clone());
    let through = Through { relay: Arc::new(relay_at(far.relay, far.pin)), key: far.key };
    let dialed = dialer.dial_through("far", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let typing = Typing::start(send, recv);
    until("the connection goes direct", || dialed.via() == Via::Direct).await;
    typing.reads_past(typing.written()).await;

    let first = IpAddr::from(NEAR_FIRST.parse::<Ipv4Addr>().unwrap());

    // The link drops and comes back (while it is down the machine is on
    // the second link's network alone), its address with it: the place
    // goes on from a new socket, nothing of a socket from before sends
    // from the address again, the path dialed straight there stopping
    // with them, and the connection goes on through the relay and
    // direct again from the new socket, nothing typed lost.
    let (carried, before) = (dialed.carried_by(), sockets());
    println!("{NEAR_READY}");
    moved().await;
    until("the place goes on from a new socket", || sockets() > before).await;
    let saw = made.lock().unwrap()[before].0;
    let direct_again = || dialed.via() == Via::Direct && !dialed.carried_by().is(&carried);
    until("the connection goes direct again from the new socket", direct_again).await;
    typing.reads_past(typing.written()).await;
    // Nothing at all of a socket from before, its connections' closes
    // among it (an epoch ended while a connection was open).
    let older = sent_by_sockets_upto(&sent, before, None, saw);
    assert!(older.is_empty(), "a socket from before sent once the move was seen, to {older:?}");

    // The route to the far side moves: the send rule fails for every pair
    // from the first address there, so nothing goes from it once that is
    // seen; the relay is taken over from the second link's address, and the
    // connection goes on through it. (No path is proved there: the far
    // side's listener is bound to its first address, and its route back to
    // the second link's leaves by its own second link, which the rule
    // holds no pong to go by.)
    let before = sockets();
    println!("{NEAR_READY}");
    moved().await;
    let looked = looked_again(&networks).await;
    until("the place goes on from a new socket", || sockets() > before).await;
    until("the connection goes through the relay", || dialed.via() == Via::Relayed).await;
    // Typing goes on past a retry and the quiet time after it, so the far
    // side has tried every address this side told since the move, its new
    // socket's among them, before the test looks at its second link.
    let timers = yori_proto::timers::get();
    tokio::time::sleep(timers.direct_retry + timers.direct_quiet).await;
    typing.reads_past(typing.written() + 20).await;
    assert_eq!(dialed.via(), Via::Relayed, "went direct with no path that holds");
    assert!(dialed.ended().is_none());
    let after = sent_by_sockets_upto(&sent, usize::MAX, Some(first), looked);
    assert!(after.is_empty(), "sent from the first address once the route was seen to move, to {after:?}");
    println!("{NEAR_PASSED}");
}

#[test]
#[ignore = "needs root, through passwordless sudo: `just root-tests`"]
fn a_dialer_whose_route_moves_to_a_second_link_goes_direct_again_over_it_to_a_listener_bound_as_a_daemon_is() {
    let namespaces = Namespaces::make();
    let far_vars = [(SIDE_VAR, "far"), (EVERY_ADDRESS_VAR, "1")];
    let far = namespaces.run(&namespaces.far, "namespace::far_side", &far_vars);
    let told = far.line_starting("yori-netns-far ", Duration::from_secs(60));
    let told = told.trim_start_matches("yori-netns-far ").to_string();
    let near_vars = [(SIDE_VAR, "near"), (FAR_VAR, told.as_str())];
    let mut near = namespaces.run(&namespaces.near, "namespace::same_address::near_to_every_address", &near_vars);
    near.line_starting(NEAR_READY, Duration::from_secs(60));
    // A second link comes up and takes the route to the far side, as a
    // tunnel would: the far side has an address there too, and tells it.
    namespaces.second_link();
    namespaces.near_route_moves();
    near.tell(MOVED);
    near.passes(NEAR_PASSED, Duration::from_secs(120));
    far.passes(FAR_PASSED, Duration::from_secs(30));
}

#[tokio::test]
#[ignore = "run in its namespace by a_dialer_whose_route_moves_to_a_second_link_goes_direct_again_over_it_to_a_listener_bound_as_a_daemon_is"]
async fn near_to_every_address() {
    inside("near");
    let far = Far::parse(&std::env::var(FAR_VAR).unwrap());
    yori_proto::timers::use_short();
    let recorded = Recorded::default();
    let networks = SystemNetworks::new(Arc::new(|line| eprintln!("{line}")));
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
        .placed(RelayPlaces::new(None, Some(networks.clone())))
        .placing(recorded.placing());
    let through = Through { relay: Arc::new(relay_at(far.relay, far.pin)), key: far.key };
    let dialed = dialer.dial_through("far", &[], &through, ALPN).await.unwrap();
    let (mut send, recv) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let typing = Typing::start(send, recv);
    until("the connection goes direct", || dialed.via() == Via::Direct).await;
    typing.reads_past(typing.written()).await;
    let carried = dialed.carried_by();
    println!("{NEAR_READY}");
    moved().await;
    // The pair from the first address to the far side fails at the look:
    // nothing goes from it after; the far side's second link's address,
    // told, is pinged from this side's address there, and answers from it.
    let looked = looked_again(&networks).await;
    let second_link = IpAddr::from(FAR_ON_SECOND_LINK.parse::<Ipv4Addr>().unwrap());
    let over_the_second = || {
        let now = dialed.carried_by();
        dialed.via() == Via::Direct && !now.is(&carried) && now.remote().ip() == second_link
    };
    until("the connection goes direct again over the second link", over_the_second).await;
    typing.reads_past(typing.written() + 20).await;
    assert!(dialed.ended().is_none());
    let first = IpAddr::from(NEAR_FIRST.parse::<Ipv4Addr>().unwrap());
    let after = sent_by_sockets_upto(&recorded.sent, usize::MAX, Some(first), looked);
    assert!(after.is_empty(), "sent from the first address once the route was seen to move, to {after:?}");
    println!("{NEAR_PASSED}");
}
