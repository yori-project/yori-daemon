//! A dialer's place at a relay on a socket of its own on each network: the
//! socket it moved off sends from then on only what is pinned to where it was
//! heard, so nothing leaves a later network on its port; it is read for as long
//! as a connection made on it needs it; and the first one closes once nothing
//! uses it. Another network is one numbered otherwise in the test's file (a new
//! epoch of its one interface); an address
//! gained or lost on the same network moves the place only when its
//! connection to the relay goes from the address that left.

use crate::direct_pair::{Taking, Told};
use crate::host::{Host, HostSocket, address};
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, until, until_within};
use crate::relayed::{accept, go_to, listener, through};
use crate::typing::Typing;
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Timers, Via};
use yori_net::relay::RelayPlaces;
use yori_test_relay::TestRelay;

/// A connection through a relay from a dialer whose place's sockets are
/// `host`'s, telling the addresses `here` lists; and the sockets made for
/// it, oldest first.
struct Placed {
    /// While set, the place gets no new socket: as when the system has
    /// none to give.
    no_sockets: Arc<AtomicBool>,
    /// How many sockets the place asked for.
    asked: Arc<std::sync::atomic::AtomicUsize>,
    /// What the dialer said, in order.
    said: Arc<Mutex<Vec<String>>>,
    relay: TestRelay,
    host: Host,
    here: Told,
    /// The number of the network the machine is on.
    network: std::sync::atomic::AtomicU64,
    sockets: Arc<Mutex<Vec<Weak<HostSocket>>>>,
    /// Where the listener listens.
    at: SocketAddr,
    dialed: Connection,
    arrived: Connection,
    typing: Typing,
    /// Numbers typed the other way, from the listener to the dialer.
    back: Typing,
    _listener_told: Told,
    _taking: Taking,
}

impl Placed {
    async fn new() -> Placed {
        yori_proto::timers::use_short();
        let relay = TestRelay::start().await;
        let (mut listener, key, _) = listener(Timers::default());
        let at = listener.local_addr();
        let listener_told = Told::new();
        listener_told.are(&[at]);
        listener.relay().tells(listener_told.own());
        go_to(&listener, relay.at()).await;
        let (host, here) = (Host::with(address(1)), Told::new());
        here.are(&[SocketAddr::new(address(1), 1)]);
        let sockets: Arc<Mutex<Vec<Weak<HostSocket>>>> = Arc::default();
        let (no_sockets, asked) = (Arc::<AtomicBool>::default(), Arc::<std::sync::atomic::AtomicUsize>::default());
        let making = (host.clone(), sockets.clone(), no_sockets.clone(), asked.clone());
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let saying = said.clone();
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default())
            .telling(here.own())
            .placed(RelayPlaces::new(Some(Arc::new(move |line| saying.lock().unwrap().push(line))), None))
            .placing(Arc::new(move |ip| {
                making.3.fetch_add(1, Ordering::Relaxed);
                if making.2.load(Ordering::Relaxed) {
                    return Err(std::io::Error::other("no sockets left"));
                }
                let socket = making.0.socket_on(ip)?;
                making.1.lock().unwrap().push(Arc::downgrade(&socket));
                Ok(socket)
            }));
        let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
        let (mut send, back_recv) = dialed.open_stream().await.unwrap();
        send.write_all(b"hello").await.unwrap();
        let arrived = accept(&mut listener).await;
        let (back_send, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
        recv.read_exact(&mut [0u8; 5]).await.unwrap();
        // Both ways on the one stream: the dialer takes none the listener
        // opens.
        let back = Typing::start(back_send, back_recv);
        let (_taking, typing) = (Taking::moves_at(listener), Typing::start(send, recv));
        let _listener_told = listener_told;
        Placed {
            no_sockets,
            asked,
            said,
            relay,
            host,
            here,
            network: std::sync::atomic::AtomicU64::new(0),
            sockets,
            at,
            dialed,
            arrived,
            typing,
            back,
            _listener_told,
            _taking,
        }
    }

    /// The machine has the addresses `on` from now on, on the network it
    /// is on: it has those of them it didn't, loses those it had and
    /// hasn't now, and tells them.
    fn is_on(&self, had: &[IpAddr], on: &[IpAddr]) {
        on.iter().filter(|ip| !had.contains(ip)).for_each(|ip| self.host.adds(*ip));
        had.iter().filter(|ip| !on.contains(ip)).for_each(|ip| self.host.removes(*ip));
        let told: Vec<SocketAddr> = on.iter().map(|ip| SocketAddr::new(*ip, 1)).collect();
        self.here.are_on_network(&told, self.network.load(Ordering::Relaxed));
    }

    /// The machine moves to another network, where it has the addresses
    /// `on` ([`Placed::is_on`]).
    fn moves_to(&self, had: &[IpAddr], on: &[IpAddr]) {
        self.network.fetch_add(1, Ordering::Relaxed);
        self.is_on(had, on);
    }

    /// The `n`th socket made for the place, while it is open.
    fn socket(&self, n: usize) -> Option<Arc<HostSocket>> {
        self.sockets.lock().unwrap().get(n).and_then(Weak::upgrade)
    }

    /// The ports of what left `from`, to anywhere.
    fn ports_from(&self, from: IpAddr) -> HashSet<u16> {
        self.host.sent().into_iter().filter(|sent| sent.from == from).map(|sent| sent.port).collect()
    }

    /// How many places the relay has handed over so far: a moment read,
    /// from a synchronous closure too.
    fn taken_over(&self) -> u64 {
        self.relay.counts_blocking().taken_over
    }
}

#[tokio::test]
async fn a_socket_the_place_moved_off_sends_nothing_from_a_later_network_but_what_was_heard_there() {
    let placed = Placed::new().await;
    // The second network never answers: the take-over from there, from
    // the place's second socket, is heard nowhere, so nothing of it is
    // pinned to an address.
    placed.host.deafens(address(2), || true);
    placed.moves_to(&[address(1)], &[address(2)]);
    let at = placed.relay.udp_addr();
    until("the take-over from the second network is tried", || {
        placed.host.sent().iter().any(|sent| sent.from == address(2) && sent.to == at)
    })
    .await;
    placed.moves_to(&[address(2)], &[address(3)]);
    until("the place is taken over from the third network", || placed.taken_over() == 1).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;

    let third = placed.socket(2).expect("no third socket").port();
    let ports = placed.ports_from(address(3));
    assert_eq!(ports, HashSet::from([third]), "a socket from before sent from the third network");
}

#[tokio::test]
async fn a_straight_path_from_a_socket_moved_off_keeps_carrying_and_the_first_closes_once_unused() {
    let placed = Placed::new().await;
    let (dialed, arrived) = (&placed.dialed, &placed.arrived);
    arrived.go_direct();
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;
    let first = arrived.carried_by();

    // To the second network: direct again from the place's second socket.
    placed.moves_to(&[address(1)], &[address(2)]);
    until("the place is taken over from the second network", || placed.taken_over() == 1).await;
    let direct_again =
        || dialed.via() == Via::Direct && arrived.via() == Via::Direct && !arrived.carried_by().is(&first);
    until("the connection goes direct again", direct_again).await;
    let second = arrived.carried_by();
    // The first path's connection lasts until it idles out: the other
    // end's close goes to an address this machine no longer has.
    let idles_out = yori_proto::timers::get().idle_timeout + WAIT;
    until_within("the first socket closes", idles_out, || placed.socket(0).is_none()).await;

    // A third address too, the second staying: the path from the second
    // socket goes on carrying past the time a path unanswered counts as
    // quiet, both ways, and the place's connection
    // to the relay stays where it is.
    placed.is_on(&[address(2)], &[address(2), address(3)]);
    let carrying_until = tokio::time::Instant::now() + yori_proto::timers::get().direct_quiet * 2;
    while tokio::time::Instant::now() < carrying_until {
        placed.typing.reads_past(placed.typing.written() + 20).await;
        placed.back.reads_past(placed.back.written() + 20).await;
        assert_eq!((dialed.via(), arrived.via()), (Via::Direct, Via::Direct), "no longer direct");
        assert_eq!(arrived.carried_by().remote(), second.remote(), "the path from the second socket stopped carrying");
        assert!(placed.socket(1).is_some(), "the second socket closed");
    }
    assert_eq!(placed.taken_over(), 1, "a new address moved the place");

    // The second address goes, where the relay is reached from: a move,
    // direct from the place's newest socket now.
    placed.is_on(&[address(2), address(3)], &[address(3)]);
    until("the place is taken over again", || placed.taken_over() == 2).await;
    let newest = placed.sockets.lock().unwrap().len() - 1;
    let reached = placed.socket(newest).expect("no newest socket").reached_at();
    let from_newest = || arrived.via() == Via::Direct && reached.contains(&arrived.carried_by().remote());
    until("the connection goes direct from the newest socket", from_newest).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    placed.back.reads_past(placed.back.written() + 20).await;
    // Its address gone, what closed its connection never reaches it: it
    // closes once that connection's idle timeout is over.
    let closes = async {
        while placed.socket(1).is_some() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let within = yori_proto::timers::get().idle_timeout + WAIT;
    tokio::time::timeout(within, closes).await.expect("the second socket never closed once unused");
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
}

#[tokio::test]
async fn a_place_that_can_bind_no_socket_on_a_new_network_sends_nothing_there_and_tries_again() {
    let placed = Placed::new().await;
    let first = placed.socket(0).expect("no first socket").port();
    placed.no_sockets.store(true, Ordering::Relaxed);
    let asked_before = placed.asked.load(Ordering::Relaxed);
    placed.moves_to(&[address(1)], &[address(2)]);
    // It asks again, each time it would send, and meanwhile nothing goes
    // out on the new network from the socket it moved off.
    until("the place asks again for a socket", || placed.asked.load(Ordering::Relaxed) >= asked_before + 3).await;
    assert!(!placed.ports_from(address(2)).contains(&first), "the first socket sent from the new network");
    assert_eq!(placed.taken_over(), 0);
    // Said once, however many times it asked.
    let no_socket = |line: &String| line.contains("no socket to reach the relay");
    assert_eq!(placed.said.lock().unwrap().iter().filter(|line| no_socket(line)).count(), 1, "{:?}", placed.said);

    placed.no_sockets.store(false, Ordering::Relaxed);
    until("the place is taken over from a new socket", || placed.taken_over() == 1).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    assert!(!placed.ports_from(address(2)).contains(&first), "the first socket sent from the new network");
    let said = placed.said.lock().unwrap().clone();
    assert!(said.last().is_some_and(|line| line.contains("a socket to reach the relay")), "{said:?}");
}

#[tokio::test]
async fn before_a_move_is_seen_nothing_the_place_sends_as_it_goes_direct_leaves_from_the_new_network() {
    let placed = Placed::new().await;
    // The machine is on a second network too, the newest, from which the
    // system sends what names no address; the place hasn't seen it yet.
    placed.host.adds(address(2));
    let (dialed, arrived) = (&placed.dialed, &placed.arrived);
    arrived.go_direct();
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    let from_new: Vec<(SocketAddr, bool)> = placed
        .host
        .sent()
        .into_iter()
        .filter(|sent| sent.from == address(2))
        .map(|sent| (sent.to, sent.is_probe()))
        .collect();
    assert!(from_new.is_empty(), "sent from the network not yet seen (where to, whether a probe): {from_new:?}");
}

#[tokio::test]
async fn a_move_to_another_network_that_gives_the_same_address_is_seen_and_goes_on_from_a_new_socket() {
    let placed = Placed::new().await;
    let first = placed.socket(0).expect("no first socket").port();
    // Another network leases the machine the address it had.
    placed.here.are_on_network(&[SocketAddr::new(address(1), 1)], 1);
    until("the place is taken over from a new socket", || placed.taken_over() == 1).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    placed.back.reads_past(placed.back.written() + 20).await;
    let second = placed.socket(1).expect("no second socket").port();
    assert_ne!(first, second, "the same socket on the new network");
    assert!(placed.dialed.ended().is_none() && placed.arrived.ended().is_none());
}

/// The connection goes direct over the first address, each end having
/// proved the path by a ping of its own; then the machine gains a second,
/// which never reaches the listener: the path that carries now, and when
/// the second was gained. Neither moves the place.
async fn direct_then_a_second_address(placed: &Placed) -> (yori_net::quic::Carrier, std::time::Instant) {
    let (dialed, arrived) = (&placed.dialed, &placed.arrived);
    arrived.go_direct();
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;
    let answered =
        || placed.host.sent().iter().any(|sent| sent.from == address(1) && sent.to == placed.at && sent.is_pong());
    until("the listener's ping on the path is answered", answered).await;
    let path = arrived.carried_by();
    placed.host.deafens_to(address(2), placed.at, || true);
    let gained = std::time::Instant::now();
    placed.is_on(&[address(1)], &[address(1), address(2)]);
    (path, gained)
}

#[tokio::test]
async fn a_machine_that_gains_a_second_address_stays_direct_over_the_first_while_it_works() {
    let placed = Placed::new().await;
    let (path, _) = direct_then_a_second_address(&placed).await;
    let (dialed, arrived) = (&placed.dialed, &placed.arrived);
    // Three times the quiet time: a path unanswered would be left by now.
    let holding_until = tokio::time::Instant::now() + yori_proto::timers::get().direct_quiet * 3;
    while tokio::time::Instant::now() < holding_until {
        placed.typing.reads_past(placed.typing.written() + 20).await;
        placed.back.reads_past(placed.back.written() + 20).await;
        assert_eq!((dialed.via(), arrived.via()), (Via::Direct, Via::Direct), "no longer direct");
        assert!(arrived.carried_by().is(&path), "the path over the first address stopped carrying");
    }
    assert_eq!(placed.taken_over(), 0, "a new address moved the place");
}

#[tokio::test]
async fn a_direct_path_s_keepalives_leave_from_its_own_address_by_the_ids_it_was_found_by() {
    let placed = Placed::new().await;
    let (_, gained) = direct_then_a_second_address(&placed).await;
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let first_port = placed.socket(0).expect("the path's socket closed").port();
    let probes = |from: IpAddr, after: bool| -> HashSet<[u8; 8]> {
        let sent = placed.host.sent().into_iter().filter(|sent| sent.from == from && sent.to == placed.at);
        let sent = sent
            .filter(|sent| (sent.at > gained) == after && (!after || from != address(1) || sent.port == first_port));
        sent.filter_map(|sent| sent.probe_id()).collect()
    };
    let (before, on_path) = (probes(address(1), false), probes(address(1), true));
    assert!(!on_path.is_empty(), "no keepalive went on the path from its address");
    assert!(on_path.is_subset(&before), "an id new on the first network: {on_path:?} not in {before:?}");
    let from_second = probes(address(2), true);
    assert!(from_second.is_disjoint(&before), "an id of the first address's path from the second");
}

#[tokio::test]
async fn a_socket_moved_off_under_the_same_address_sends_nothing_from_it_while_its_connection_to_the_relay_lasts() {
    let placed = Placed::new().await;
    let first = placed.socket(0).expect("no first socket").port();
    let relay = placed.relay.udp_addr();
    // The relay can't be heard for a while, so the take-over from the new
    // network waits, and the connection to the relay from the first
    // socket goes on meanwhile, its holder still sending on it.
    let deaf = Arc::new(AtomicBool::new(true));
    let deafened = deaf.clone();
    placed.host.deafens_to(address(1), relay, move || deafened.load(Ordering::Relaxed));
    // Another network leases the machine the address it had: no
    // connection was dialed straight, so nothing holds the first socket
    // but its endpoint, for that connection.
    placed.here.are_on_network(&[SocketAddr::new(address(1), 1)], 1);
    until("the place moves to a new socket", || placed.socket(1).is_some()).await;
    let moved = std::time::Instant::now();
    let second = placed.socket(1).expect("no second socket").port();
    until("the take-over is tried from the new socket", || {
        placed.host.sent().iter().any(|sent| sent.port == second && sent.to == relay && sent.at > moved)
    })
    .await;
    let written = placed.typing.written();
    until("more is typed meanwhile", || placed.typing.written() > written + 20).await;
    deaf.store(false, Ordering::Relaxed);
    until("the place is taken over from the new socket", || placed.taken_over() == 1).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    let old = placed.host.sent().into_iter().filter(|sent| sent.port == first && sent.at > moved);
    let old: Vec<SocketAddr> = old.map(|sent| sent.to).collect();
    assert!(old.is_empty(), "the socket moved off sent from the address on the new network, to {old:?}");
    assert!(placed.dialed.ended().is_none() && placed.arrived.ended().is_none());
}

#[tokio::test]
async fn once_the_routes_to_the_relay_and_the_path_leave_by_another_interface_nothing_goes_there_from_the_look_that_sees_it()
 {
    let placed = Placed::new().await;
    let (dialed, arrived) = (&placed.dialed, &placed.arrived);
    arrived.go_direct();
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;
    // A tunnel takes the routes to everything on loopback, where the relay
    // and the listener are: every pair to there fails the send rule, and
    // nothing of this machine's reaches there by its own interface.
    let loopback = IpAddr::from([127, 0, 0, 1]);
    let first = [SocketAddr::new(address(1), 1)];
    placed.here.reach_elsewhere(&first, 0, &[loopback]);
    let no_route = || placed.said.lock().unwrap().iter().any(|line| line.contains("no route to the relay"));
    until("the take-over finds no way to the relay", no_route).await;
    let seen = std::time::Instant::now();
    tokio::time::sleep(yori_proto::timers::get().direct_quiet * 2).await;
    let after: Vec<SocketAddr> = placed
        .host
        .sent()
        .into_iter()
        .filter(|sent| sent.at > seen && sent.to.ip() == loopback)
        .map(|sent| sent.to)
        .collect();
    let some = &after[..after.len().min(4)];
    assert!(after.is_empty(), "{} sent where the routes no longer go from here, once seen: {some:?}…", after.len());
    // The routes come back: the relay is taken over, and the session goes
    // on, nothing typed lost.
    placed.here.are_on_network(&first, 0);
    until("the place is taken over", || placed.taken_over() == 1).await;
    placed.typing.reads_past(placed.typing.written() + 20).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
}
