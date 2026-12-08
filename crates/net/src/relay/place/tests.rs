//! A dialer's place against a relay of the test's own that takes its
//! proof and says nothing more: which of its sockets a straight move
//! dials from, and when it tells its public
//! address.

use super::*;
use crate::relay::direct::landed::Landed;
use crate::relay::direct::landed::SocketId;
use crate::relay::direct::prober::Proof;
use crate::relay::direct::send_rule::Pair;
use crate::relay::{Checked, Event, Events, Link, Reached, TakeOver};
use futures_util::future::BoxFuture;
use std::task::{Context, Poll};

/// A relay at a loopback address that takes any proof, and whose
/// connection says nothing and takes nothing.
struct QuietRelay;

/// A relay whose first connection is over at once, and which takes no
/// other: the place is left reconnecting. Counts its connections' leaves.
#[derive(Default)]
struct GoneRelay {
    connects: std::sync::atomic::AtomicUsize,
    leaves: Arc<std::sync::atomic::AtomicUsize>,
}

impl Relay for GoneRelay {
    fn host(&self) -> &str {
        "127.0.0.1"
    }

    fn port(&self) -> u16 {
        9
    }

    fn checked(&self) -> Checked {
        Checked::WebRoots
    }

    fn connect<'a>(
        &'a self,
        _: &'a crate::relay::Outgoing,
        _: &'a DeviceKey,
        _: &'a crate::relay::SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, crate::relay::ConnectFailed>> {
        let first = self.connects.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
        let leaves = self.leaves.clone();
        Box::pin(async move {
            if !first {
                let why = crate::relay::Why::Failed(crate::relay::Words::new("the relay is gone"));
                return Err(crate::relay::ConnectFailed { relay: self.host().to_string(), why });
            }
            Ok(Reached { link: Arc::new(QuietLink { leaves }), events: Box::new(OverEvents) })
        })
    }
}

/// A connection that is over at once.
struct OverEvents;

impl Events for OverEvents {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<Event>> {
        Poll::Ready(None)
    }
}

impl Relay for QuietRelay {
    fn host(&self) -> &str {
        "127.0.0.1"
    }

    fn port(&self) -> u16 {
        9
    }

    fn checked(&self) -> Checked {
        Checked::WebRoots
    }

    fn connect<'a>(
        &'a self,
        _: &'a crate::relay::Outgoing,
        _: &'a DeviceKey,
        _: &'a crate::relay::SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, crate::relay::ConnectFailed>> {
        let link = Arc::new(QuietLink { leaves: Arc::default() });
        Box::pin(async { Ok(Reached { link, events: Box::new(QuietEvents) }) })
    }
}

struct QuietLink {
    leaves: Arc<std::sync::atomic::AtomicUsize>,
}

impl Link for QuietLink {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("a dialer listens for nothing".into()) })
    }

    fn dial(&self, _: PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        Box::pin(async { Err(NotDialed::NotThere("nobody listens".into())) })
    }

    fn send(&self, _: DialId, _: &[u8]) -> bool {
        false
    }

    fn send_in_order(&self, _: DialId, _: &[u8]) -> bool {
        false
    }

    fn hang_up(&self, _: DialId) {}

    fn cut_from(&self, _: SocketAddr) -> bool {
        false
    }

    fn public_address(&self) -> Option<SocketAddr> {
        Some("203.0.113.9:4710".parse().unwrap())
    }

    fn over(&self) -> Over {
        Over::Udp
    }

    fn local_address(&self) -> Option<SocketAddr> {
        None
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        Some("127.0.0.1:9".parse().unwrap())
    }

    fn kept_until(&self) -> tokio::time::Instant {
        tokio::time::Instant::now() + std::time::Duration::from_secs(90)
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async { Err(TakeOver::Unreached("a quiet relay reaches nothing again".into())) })
    }

    fn take_over_from<'a>(&'a self, _: &'a crate::relay::Outgoing) -> BoxFuture<'a, Result<(), TakeOver>> {
        self.take_over()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        self.leaves.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Box::pin(async {})
    }
}

struct QuietEvents;

impl Events for QuietEvents {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<Event>> {
        Poll::Pending
    }
}

/// What a pong proved: a path to a loopback port, its pong landed on the
/// place's socket `socket`.
fn proof(socket: SocketId) -> Proof {
    Proof { from: PROVED_FROM, landed: Landed { socket, on: None }, theirs: 0 }
}

/// Where [`proof`]'s pong came from.
const PROVED_FROM: std::net::SocketAddr =
    std::net::SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 47000);

/// The send rule holds (or, `holds` false, fails) for the pair of the
/// place's socket `id` and where [`proof`]'s pong came from, as a look
/// after that pong left it.
fn looked(place: &Place, id: SocketId, holds: bool) {
    let socket = place.sockets.lock().unwrap().get(id).unwrap();
    let pair = Pair::new(socket.local.ip(), PROVED_FROM.ip());
    socket.udp.filter().as_looked(&[(pair, holds)]);
}

/// The place's socket now for the relay's address gives way to a fresh
/// one there, as for a relay that stopped answering: the fresh one.
fn replace_relay_socket(place: &Place) -> Arc<socket::Socket> {
    let relay_socket = place.relaying.borrow().relay_socket().unwrap();
    let mut sockets = place.sockets.lock().unwrap();
    let old = sockets.get(relay_socket).unwrap();
    let with = sockets::With { bind: &place.bind, paths: &place.paths, link: None, relay_socket: Some(relay_socket) };
    sockets.replace(&old, &with).unwrap()
}

#[tokio::test]
async fn a_straight_move_dials_from_the_socket_its_proof_names_while_it_is_open_and_is_refused_once_closed() {
    let place = place_at(Arc::new(QuietRelay)).await;
    let peer = DeviceKey::generate().unwrap().public();
    let first = place.relaying.borrow().relay_socket().unwrap();
    looked(&place, first, true);
    let held = place.straight(proof(first), peer).unwrap();
    assert_eq!(held.socket_id(), first);

    // A fresh socket takes the first's place at its address; the first
    // stays open while the connection dialed from it uses it, and a move
    // proved there dials from it still.
    let second = replace_relay_socket(&place).id;
    looked(&place, second, true);
    assert_ne!(second, first);
    let again = place.straight(proof(first), peer).unwrap();
    assert_eq!(again.socket_id(), first, "a move dialed from another socket than its proof's");

    // Once nothing uses it, it is closed, and a move proved there is
    // refused: the session stays where it was.
    drop((held, again));
    let refused = place.straight(proof(first), peer).map(|_| ());
    assert!(refused.unwrap_err().contains("is closed"));
    assert_eq!(place.straight(proof(second), peer).unwrap().socket_id(), second);
}

#[tokio::test]
async fn a_straight_dial_whose_pair_the_send_rule_fails_for_is_refused_and_one_it_holds_for_goes() {
    let place = place_at(Arc::new(QuietRelay)).await;
    let peer = DeviceKey::generate().unwrap().public();
    let socket = place.relaying.borrow().relay_socket().unwrap();
    looked(&place, socket, false);
    let refused = place.straight(proof(socket), peer).map(|_| ());
    assert!(refused.unwrap_err().contains("no longer goes by the route"));
    looked(&place, socket, true);
    assert!(place.straight(proof(socket), peer).is_ok());
}

/// A place made at `relay`, its sockets the dialer's own.
async fn place_at(relay: Arc<dyn Relay>) -> Arc<Place> {
    let key = DeviceKey::generate().unwrap();
    let made_with = MadeWith { bind: place_sockets(), own: OwnAddresses::Found, placing: Placing::default() };
    Place::reach(relay, &key, made_with).await.unwrap()
}

#[tokio::test]
async fn the_public_address_is_told_only_while_the_relay_connection_is_proved_on_an_open_socket() {
    let place = place_at(Arc::new(QuietRelay)).await;
    assert_eq!(place.public(), Some("203.0.113.9:4710".parse().unwrap()));
    // The socket it was proved on gave way to a fresh one, and closed, the
    // connection not yet taken over from the fresh one: what the relay said
    // is the old socket's, and none is told.
    let now = replace_relay_socket(&place).id;
    assert_eq!(place.public(), None, "an address told before its take-over was proved");
    place.proved_on(now);
    assert_eq!(place.public(), Some("203.0.113.9:4710".parse().unwrap()));
}

#[tokio::test]
async fn a_place_reconnecting_tells_no_address_and_gives_nothing_up_as_it_goes() {
    let relay = Arc::new(GoneRelay::default());
    let leaves = relay.leaves.clone();
    let place = place_at(relay.clone()).await;
    let mut reconnecting = place.relaying.subscribe();
    reconnecting.wait_for(|relaying| matches!(relaying, Relaying::Reconnecting)).await.unwrap();
    assert_eq!(place.public(), None);
    drop(place);
    tokio::task::yield_now().await;
    assert_eq!(leaves.load(std::sync::atomic::Ordering::Relaxed), 0, "said leaving with no connection to say it on");
}
