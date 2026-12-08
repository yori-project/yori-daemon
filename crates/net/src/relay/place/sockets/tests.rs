//! A place's sockets against snapshots of the test's making: which
//! addresses get one, in what order they are told, what closes when an
//! interface changes, and the cap.

use super::*;
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::paths::Making;
use crate::relay::direct::system_networks::snapshot::Holding;
use crate::relay::{DialId, NotDialed, Over, TakeOver};
use futures_util::future::BoxFuture;
use quinn::UdpPoller;
use quinn::udp::{RecvMeta, Transmit};
use std::io::IoSliceMut;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

/// A socket bound where it was asked to be, which sends nowhere and hears
/// nothing.
#[derive(Debug)]
struct Nowhere(SocketAddr);

#[derive(Debug)]
struct Ready;

impl UdpPoller for Ready {
    fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl quinn::AsyncUdpSocket for Nowhere {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Ready)
    }

    fn try_send(&self, _: &Transmit) -> std::io::Result<()> {
        Ok(())
    }

    fn poll_recv(&self, _: &mut Context, _: &mut [IoSliceMut<'_>], _: &mut [RecvMeta]) -> Poll<std::io::Result<usize>> {
        Poll::Pending
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok(self.0)
    }
}

/// Binds a [`Nowhere`] at each address asked, each on a port of its own.
fn binding() -> PlaceSockets {
    let ports = Arc::new(AtomicU16::new(41000));
    Arc::new(move |ip| Ok(Arc::new(Nowhere(SocketAddr::new(ip, ports.fetch_add(1, Ordering::Relaxed)))) as _))
}

fn paths() -> Arc<Paths> {
    let own = OwnAddresses::Listed("/nonexistent/yori-sockets".into());
    let unbound = SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0);
    Arc::new(Paths::new(Making { own, quiet: Duration::from_secs(3), local: unbound, log: None, networks: None }))
}

/// A connection to the relay that says which of its sockets it was cut
/// from.
#[derive(Default)]
struct Cuts(Mutex<Vec<SocketAddr>>);

impl Link for Cuts {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn dial(&self, _: crate::key::PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        Box::pin(async { Err(NotDialed::NotThere("nobody".into())) })
    }

    fn send(&self, _: DialId, _: &[u8]) -> bool {
        false
    }

    fn send_in_order(&self, _: DialId, _: &[u8]) -> bool {
        false
    }

    fn hang_up(&self, _: DialId) {}

    fn cut_from(&self, from: SocketAddr) -> bool {
        self.0.lock().unwrap().push(from);
        true
    }

    fn public_address(&self) -> Option<SocketAddr> {
        None
    }

    fn over(&self) -> Over {
        Over::Udp
    }

    fn local_address(&self) -> Option<SocketAddr> {
        None
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        None
    }

    fn kept_until(&self) -> tokio::time::Instant {
        tokio::time::Instant::now()
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async { Err(TakeOver::Unreached("nowhere".into())) })
    }

    fn take_over_from<'a>(&'a self, _: &'a crate::relay::Outgoing) -> BoxFuture<'a, Result<(), TakeOver>> {
        self.take_over()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn held(text: &str, state: AddressState) -> Holding {
    Holding { ip: ip(text), state, port: None }
}

/// An interface numbered `index` in `epoch`, settled, with a default route
/// of `metric` if it has one, holding `addresses`.
fn tracked(index: u32, epoch: u64, metric: Option<u32>, addresses: Vec<Holding>) -> Tracked {
    Tracked { index, epoch, settled: true, default_route: metric, addresses }
}

fn snapshot(interfaces: Vec<Tracked>) -> Snapshot {
    Snapshot { number: 1, interfaces, unreadable: false }
}

/// The addresses of the open sockets, each once, in order.
fn bound(sockets: &Sockets) -> Vec<IpAddr> {
    let mut bound: Vec<IpAddr> = sockets.alive().map(|socket| socket.local.ip()).collect();
    bound.sort();
    bound
}

const IDLE: Duration = Duration::from_secs(30);

#[tokio::test]
async fn sockets_go_on_each_preferred_address_another_machine_reaches_of_settled_interfaces_with_a_default_route() {
    let (bind, paths) = (binding(), paths());
    let with = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let mut unsettled = tracked(5, 5, Some(50), vec![held("198.18.0.1", AddressState::Preferred)]);
    unsettled.settled = false;
    let networks = snapshot(vec![
        tracked(
            2,
            2,
            Some(600),
            vec![
                held("198.51.100.2", AddressState::Preferred),
                held("198.51.100.3", AddressState::Deprecated),
                held("198.51.100.4", AddressState::Tentative),
            ],
        ),
        tracked(
            3,
            3,
            Some(100),
            vec![held("203.0.113.5", AddressState::Preferred), held("fe80::1", AddressState::Preferred)],
        ),
        tracked(4, 4, None, vec![held("192.0.2.9", AddressState::Preferred)]),
        unsettled,
    ]);
    let mut sockets = Sockets::default();
    sockets.look(&networks, &with, IDLE);
    assert_eq!(bound(&sockets), [ip("198.51.100.2"), ip("203.0.113.5")]);
    let told = ToldSocket::addresses(&sockets.told(&networks, &OwnAddresses::Found, None, None));
    let told: Vec<IpAddr> = told.iter().map(SocketAddr::ip).collect();
    assert_eq!(told, [ip("203.0.113.5"), ip("198.51.100.2")], "by the default route's metric");
    let ports: std::collections::HashSet<u16> = sockets.alive().map(|socket| socket.local.port()).collect();
    assert_eq!(ports.len(), 2, "a port of its own for each");
    sockets.look(&networks, &with, IDLE);
    assert_eq!(sockets.alive().count(), 2, "bound again at the next look");
}

#[tokio::test]
async fn a_change_on_one_interface_closes_only_its_sockets_and_the_relays_only_with_its_own() {
    let (bind, paths, link) = (binding(), paths(), Arc::new(Cuts::default()));
    let held_link: Arc<dyn Link> = link.clone();
    let mut sockets = Sockets::default();
    let first = snapshot(vec![
        tracked(2, 2, Some(100), vec![held("198.51.100.2", AddressState::Preferred)]),
        tracked(
            3,
            3,
            Some(600),
            vec![held("203.0.113.5", AddressState::Preferred), held("203.0.113.6", AddressState::Preferred)],
        ),
    ]);
    let relay = Wanted {
        ip: ip("198.51.100.2"),
        on: On { index: 2, epoch: 2 },
        kind: Kind::Eager { metric: 100 },
        relay: true,
    };
    let none = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let relay_socket = sockets.bind(relay, &none).unwrap();
    let with = With { bind: &bind, paths: &paths, link: Some(&held_link), relay_socket: Some(relay_socket.id) };
    assert_eq!(sockets.look(&first, &with, IDLE), Looked::default());
    let on_three = sockets.current(ip("203.0.113.5")).unwrap();

    // Interface 3 takes another epoch: its sockets close, gate first, and
    // are bound again in the new one; the relay's is untouched.
    let changed = snapshot(vec![first.interfaces[0].clone(), Tracked { epoch: 7, ..first.interfaces[1].clone() }]);
    assert_eq!(sockets.look(&changed, &with, IDLE), Looked::default(), "the relay's socket closed");
    assert!(on_three.is_closed(), "a socket of an ended epoch stays open");
    assert!(!relay_socket.is_closed());
    assert_ne!(sockets.current(ip("203.0.113.5")).unwrap().id, on_three.id, "not bound again in the new epoch");
    assert!(link.0.lock().unwrap().contains(&on_three.local));

    // An address leaves: its socket closes. Then the relay's interface goes.
    let left = snapshot(vec![
        changed.interfaces[0].clone(),
        Tracked { addresses: vec![held("203.0.113.5", AddressState::Preferred)], ..changed.interfaces[1].clone() },
    ]);
    sockets.look(&left, &with, IDLE);
    assert_eq!(bound(&sockets), [ip("198.51.100.2"), ip("203.0.113.5")]);
    let gone = snapshot(vec![left.interfaces[1].clone()]);
    assert!(sockets.look(&gone, &with, IDLE).relay_closed, "the relay's interface went and nothing said so");
    assert!(relay_socket.is_closed());
    assert!(link.0.lock().unwrap().contains(&relay_socket.local), "the connection to the relay goes on from it");
}

#[tokio::test(start_paused = true)]
async fn a_socket_bound_on_demand_is_told_ahead_of_eager_ones_and_closes_once_unused_for_the_idle_time() {
    let (bind, paths) = (binding(), paths());
    let with = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let networks = snapshot(vec![
        tracked(2, 2, Some(100), vec![held("198.51.100.2", AddressState::Preferred)]),
        tracked(4, 4, None, vec![held("192.0.2.9", AddressState::Preferred)]),
    ]);
    let mut sockets = Sockets::default();
    sockets.look(&networks, &with, IDLE);
    let wanted = Wanted { ip: ip("192.0.2.9"), on: On { index: 4, epoch: 4 }, kind: Kind::OnDemand, relay: false };
    let flow = sockets.bind(wanted, &with).unwrap();
    let told = ToldSocket::addresses(&sockets.told(&networks, &OwnAddresses::Found, None, None));
    let told: Vec<IpAddr> = told.iter().map(SocketAddr::ip).collect();
    assert_eq!(told, [ip("192.0.2.9"), ip("198.51.100.2")]);

    // While a flow uses it, it stays, however long; once none has for the
    // idle time, it closes, and the eager one stays.
    tokio::time::advance(IDLE * 2).await;
    sockets.look(&networks, &with, IDLE);
    assert!(!flow.is_closed(), "closed while a flow used it");
    flow.used();
    drop(flow);
    tokio::time::advance(IDLE / 2).await;
    sockets.look(&networks, &with, IDLE);
    assert_eq!(bound(&sockets), [ip("192.0.2.9"), ip("198.51.100.2")], "closed before the idle time");
    tokio::time::advance(IDLE / 2).await;
    sockets.look(&networks, &with, IDLE);
    assert_eq!(bound(&sockets), [ip("198.51.100.2")]);
}

#[tokio::test]
async fn a_socket_a_flow_wanted_before_its_interface_settled_is_bound_at_the_look_that_finds_it_settled() {
    // A link without a default route comes up; the other end's address on
    // it is pinged before it has settled, so no socket could be bound on
    // demand then: it is bound once the link settles, so this end
    // tells it, and the try runs again from it.
    let (bind, paths) = (binding(), paths());
    let with = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let mut link = tracked(4, 4, None, vec![held("192.0.2.9", AddressState::Preferred)]);
    link.settled = false;
    let mut sockets = Sockets::default();
    sockets.look(&snapshot(vec![link.clone()]), &with, IDLE);
    sockets.bind_once_settled(ip("192.0.2.9"));
    sockets.look(&snapshot(vec![link.clone()]), &with, IDLE);
    assert!(bound(&sockets).is_empty(), "bound before its link settled");
    link.settled = true;
    sockets.look(&snapshot(vec![link.clone()]), &with, IDLE);
    assert_eq!(bound(&sockets), [ip("192.0.2.9")]);
    let told = ToldSocket::addresses(&sockets.told(&snapshot(vec![link]), &OwnAddresses::Found, None, None));
    assert_eq!(told.iter().map(SocketAddr::ip).collect::<Vec<_>>(), [ip("192.0.2.9")], "not told");
}

#[tokio::test]
async fn a_socket_waited_for_is_forgotten_once_its_address_leaves() {
    let (bind, paths) = (binding(), paths());
    let with = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let mut link = tracked(4, 4, None, vec![held("192.0.2.9", AddressState::Preferred)]);
    link.settled = false;
    let mut sockets = Sockets::default();
    sockets.bind_once_settled(ip("192.0.2.9"));
    sockets.look(&snapshot(vec![tracked(4, 4, None, Vec::new())]), &with, IDLE);
    link.settled = true;
    sockets.look(&snapshot(vec![link]), &with, IDLE);
    assert!(bound(&sockets).is_empty(), "bound for a flow that wanted it before its address left");
}

#[tokio::test]
async fn at_the_cap_no_more_are_bound_the_relays_stays_and_it_is_said_once() {
    let (bind, paths) = (binding(), paths());
    let addresses: Vec<Holding> = (1..=20).map(|n| held(&format!("198.51.100.{n}"), AddressState::Preferred)).collect();
    let networks = snapshot(vec![tracked(2, 2, Some(100), addresses)]);
    let mut sockets = Sockets::default();
    let none = With { bind: &bind, paths: &paths, link: None, relay_socket: None };
    let relay = Wanted {
        ip: ip("198.51.100.20"),
        on: On { index: 2, epoch: 2 },
        kind: Kind::Eager { metric: 100 },
        relay: true,
    };
    let relay_socket = sockets.bind(relay, &none).unwrap();
    let with = With { bind: &bind, paths: &paths, link: None, relay_socket: Some(relay_socket.id) };
    assert!(sockets.look(&networks, &with, IDLE).full);
    assert_eq!(sockets.alive().count(), crate::relay::place::ranking::MOST);
    assert!(!relay_socket.is_closed(), "the relay's socket made way");
    assert!(!sockets.look(&networks, &with, IDLE).full, "said again");
    assert_eq!(sockets.alive().count(), crate::relay::place::ranking::MOST);
}
