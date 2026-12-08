use super::sending::in_family_of;
use super::*;
use crate::key::PublicKey;
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::pair_filter::looking::evaluate_asked;
use crate::relay::direct::pair_filter::{PairFilter, Scope};
use crate::relay::direct::probe::{Challenge, End, Exported, Kind, SIZE, Way};
use crate::relay::direct::prober::{Heard, Proof};
use crate::relay::direct::send_rule::Pair;
use crate::relay::direct::system_networks::reading::AddressState;
use crate::relay::direct::system_networks::routes::GivenRoutes;
use crate::relay::direct::system_networks::snapshot::Snapshot;
use crate::relay::direct::tag::Tag;
use crate::relay::gate::Gated;
use quinn::udp::Transmit;
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::IoSliceMut;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

const QUIET: Duration = Duration::from_secs(3);

/// A socket that keeps what is sent on it, and the local address each
/// was to go from.
#[derive(Debug, Default)]
struct Sent(Mutex<Vec<(SocketAddr, Vec<u8>)>>, Mutex<Vec<Option<IpAddr>>>);

impl AsyncUdpSocket for Sent {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        unimplemented!("nothing here waits to send")
    }

    fn try_send(&self, transmit: &Transmit) -> std::io::Result<()> {
        self.0.lock().unwrap().push((transmit.destination, transmit.contents.to_vec()));
        self.1.lock().unwrap().push(transmit.src_ip);
        Ok(())
    }

    fn poll_recv(&self, _: &mut Context, _: &mut [IoSliceMut<'_>], _: &mut [RecvMeta]) -> Poll<std::io::Result<usize>> {
        Poll::Pending
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok(LOCAL)
    }
}

const LOCAL: SocketAddr = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1)), 4710);

fn at(n: u8) -> SocketAddr {
    SocketAddr::from(([198, 51, 100, n], 4000))
}

/// What both ends of connection `n` export.
fn exported(n: u8) -> Exported {
    Exported::from_secrets(&[n; 32], &[n.wrapping_add(100); 32])
}

/// This end's prober for connection `n`, its socket [`FIRST`], the other
/// end's [`THEIRS`].
fn prober(n: u8) -> (Arc<Prober>, mpsc::Receiver<Heard>) {
    let (heard, hearing) = mpsc::channel(8);
    let prober = Prober::new(exported(n), End::Listener, heard, QUIET);
    prober.sockets(vec![FIRST.0], vec![ToldSocket { socket: THEIRS, addresses: vec![at(1)] }]);
    (Arc::new(prober), hearing)
}

/// The other end's socket.
const THEIRS: u32 = 77;

/// The socket what [`hear`] hands over landed on.
const FIRST: SocketId = SocketId(1);

/// A listener's socket that keeps what is sent on it, behind its gate and
/// a filter holding the send rule for every pair to the addresses of
/// [`at`] from [`LOCAL`] and [`HEARD_ON`], as a look would.
fn socket() -> (Arc<Sent>, Gated) {
    let sent = Arc::new(Sent::default());
    let networks = SystemNetworks::listed("/nonexistent/yori-paths".into(), no_log());
    let filter = PairFilter::new(Scope::Listener { bound: None }, move || networks.clone());
    let froms = [LOCAL.ip(), HEARD_ON];
    let pairs: Vec<(Pair, bool)> =
        froms.iter().flat_map(|from| (1..=9).map(|n| (Pair::new(*from, at(n).ip()), true))).collect();
    filter.as_looked(&pairs);
    (sent.clone(), Gated::new(sent, filter))
}

fn no_log() -> Log {
    Arc::new(|_| {})
}

/// The key of a machine.
fn machine() -> PublicKey {
    crate::key::DeviceKey::generate().unwrap().public()
}

/// Paths whose own addresses route nowhere: what they answer doesn't
/// hang on this machine's routes.
fn paths() -> Arc<Paths> {
    Arc::new(Paths::new(making(OwnAddresses::Listed("/nonexistent/yori-paths".into()))))
}

fn making(own: OwnAddresses) -> Making {
    Making { own, quiet: QUIET, local: LOCAL, log: None, networks: None }
}

/// Hand `paths` one buffer of datagrams from `from`, each `stride`
/// bytes but the last, heard on the first socket: what is kept, as quinn
/// would read it.
fn hear(paths: &Paths, udp: &Gated, from: SocketAddr, datagrams: &[&[u8]], stride: usize) -> (Kept, Vec<u8>) {
    hear_on(paths, udp, Landed { socket: FIRST, on: Some(HEARD_ON) }, from, datagrams, stride)
}

/// As [`hear`], landed as `landed`.
fn hear_on(
    paths: &Paths,
    udp: &Gated,
    landed: Landed,
    from: SocketAddr,
    datagrams: &[&[u8]],
    stride: usize,
) -> (Kept, Vec<u8>) {
    let mut buf: Vec<u8> = datagrams.concat();
    let mut meta = RecvMeta { addr: from, len: buf.len(), stride, ecn: None, dst_ip: landed.on };
    let kept = paths.sort(&mut buf, &mut meta, udp, landed.socket);
    (kept, buf[..meta.len].to_vec())
}

/// A ping the other end of connection `n` makes, from its socket
/// [`THEIRS`] to [`FIRST`].
fn ping(n: u8, _prober: &Prober) -> [u8; SIZE] {
    ping_by(n, THEIRS)
}

/// A ping the other end of connection `n` makes from its socket `theirs`
/// to [`FIRST`].
fn ping_by(n: u8, theirs: u32) -> [u8; SIZE] {
    let id = exported(n).ids.id(Way { from: End::Dialer, sending: theirs, receiving: FIRST.0 });
    exported(n).key.make(Kind::Ping, id, Challenge::new(), End::Dialer)
}

const QUIC: &[u8] = &[0x40, 1, 2, 3];

/// The local address what [`hear`] hands over came to.
const HEARD_ON: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 200));

#[test]
fn a_ping_is_answered_where_it_came_from_and_makes_nothing_come_from_there() {
    let (paths, (sent, udp)) = (paths(), socket());
    let (listener, mut hearing) = prober(1);
    paths.register(&listener);
    assert_eq!(hear(&paths, &udp, at(1), &[&ping(1, &listener)], SIZE), (Kept::Nothing, vec![]));
    assert_eq!(hearing.try_recv(), Ok(Heard::Pinged(at(1))));
    let pongs = sent.0.lock().unwrap().clone();
    assert_eq!(pongs.len(), 1);
    assert_eq!(pongs[0].0, at(1));
    assert!(probe::read(&pongs[0].1).is_some_and(|pong| pong.kind == Kind::Pong));
    assert_eq!(sent.1.lock().unwrap().clone(), [Some(HEARD_ON)], "from where the ping came to");
    // Where a ping came from proves nothing: its source can be made up.
    assert_eq!(hear(&paths, &udp, at(1), &[QUIC], 4), (Kept::Other, QUIC.to_vec()));
}

#[test]
fn a_pong_goes_only_where_the_send_rule_holds_for_its_pair_and_a_flow_on_a_deprecated_address_still_answers() {
    let paths = paths();
    let (listener, _hearing) = prober(1);
    paths.register(&listener);
    let (wifi, deprecated, tunnel) = (HEARD_ON, IpAddr::from([192, 0, 2, 201]), IpAddr::from([10, 8, 0, 2]));
    let mut snapshot = Snapshot::holding_each(&[(wifi, 1), (deprecated, 1), (tunnel, 2)]);
    snapshot.interfaces[0].addresses[1].state = AddressState::Deprecated;
    // New traffic to the first peer leaves by the tunnel; to the second,
    // by Wi-Fi, from its preferred address.
    let routes = GivenRoutes::default();
    routes.sends(at(1).ip(), tunnel);
    routes.sends(at(2).ip(), wifi);
    let sent = Arc::new(Sent::default());
    let networks = SystemNetworks::listed("/nonexistent/yori-paths".into(), no_log());
    let filter = PairFilter::new(Scope::Listener { bound: None }, move || networks.clone());
    let pairs = [(wifi, at(1)), (wifi, at(2)), (deprecated, at(2))];
    filter.as_looked(&pairs.map(|(from, to)| (Pair::new(from, to.ip()), true)));
    filter.found(evaluate_asked(filter.asked(), &snapshot, &routes), tokio::time::Instant::now());
    let udp = Gated::new(sent.clone(), filter.clone());
    let answered = |on: IpAddr, from: SocketAddr| {
        let before = sent.0.lock().unwrap().len();
        let landed = Landed { socket: FIRST, on: Some(on) };
        hear_on(&paths, &udp, landed, from, &[&ping(1, &listener)], SIZE);
        sent.0.lock().unwrap().len() > before
    };
    assert!(!answered(wifi, at(1)), "a pong whose route back leaves by the tunnel");
    assert!(answered(wifi, at(2)));
    assert!(answered(deprecated, at(2)), "a flow on a deprecated address");
}

#[test]
fn what_comes_from_where_a_connection_was_dialed_straight_to_is_that_connection_s_while_it_lasts() {
    let (paths, (_, udp)) = (paths(), socket());
    let (tag, inbox) = paths.straight(at(1), machine()).unwrap();
    assert_eq!(hear(&paths, &udp, at(1), &[QUIC], 4), (Kept::Straight(at(1)), QUIC.to_vec()));
    paths.heard_straight(at(1), &datagram(at(1), tag));
    assert_eq!(taken(&inbox), 1);
    drop(inbox);
    assert_eq!(hear(&paths, &udp, at(1), &[QUIC], 4).0, Kept::Other, "its connection is gone");
}

#[test]
fn no_connection_to_one_machine_goes_where_one_to_another_machine_does() {
    let (paths, b, m) = (paths(), machine(), machine());
    let to_b = paths.straight(at(1), b).unwrap();
    assert!(paths.straight(at(1), m).is_none(), "another machine's path");
    let again_b = paths.straight(at(1), b).expect("the same machine's second connection");
    drop((to_b, again_b));
    assert!(paths.straight(at(1), m).is_some(), "nothing goes there now");
}

#[test]
fn two_connections_dialed_straight_to_one_address_each_hear_their_own() {
    let (paths, b) = (paths(), machine());
    let ((_, first), (two, second)) = (paths.straight(at(1), b).unwrap(), paths.straight(at(1), b).unwrap());
    paths.heard_straight(at(1), &datagram(at(1), two));
    let long = crate::relay::inbox::Datagram { from: at(1), bytes: vec![0xc0; 40].into(), ecn: None };
    paths.heard_straight(at(1), &long);
    assert_eq!((taken(&first), taken(&second)), (0, 1), "only the one it was for, and never one of nobody's");
    // Once both are over, the address is nobody's.
    drop((first, second));
    assert!(paths.straight(at(1), machine()).is_some());
    assert_eq!(paths.table.lock().unwrap().straight.len(), 1, "the entry of connections that are over is gone");
}

#[test]
fn what_looks_like_a_stateless_reset_from_where_connections_go_straight_reaches_each_of_them() {
    let (paths, b) = (paths(), machine());
    let ((_, first), (_, second)) = (paths.straight(at(1), b).unwrap(), paths.straight(at(1), b).unwrap());
    // A short header whose bytes are random, as a reset's are: each
    // connection there checks whether it is its.
    let reset = crate::relay::inbox::Datagram { from: at(1), bytes: vec![0x47; 40].into(), ecn: None };
    paths.heard_straight(at(1), &reset);
    assert_eq!((taken(&first), taken(&second)), (1, 1));
    // A long header of nobody's is nobody's.
    let long = crate::relay::inbox::Datagram { from: at(1), bytes: vec![0xc0; 40].into(), ecn: None };
    paths.heard_straight(at(1), &long);
    assert_eq!((taken(&first), taken(&second)), (0, 0));
}

#[test]
fn a_connection_whose_other_end_spoofs_another_s_address_claims_nothing_of_it() {
    // A dialer's place: a connection dialed straight to B, and one to M,
    // whose other end holds its own key and makes pings that claim to
    // come from where B is.
    let (paths, (_, udp)) = (paths(), socket());
    let (b_tag, to_b) = paths.straight(at(1), machine()).unwrap();
    let (to_m, mut m_heard) = prober(2);
    paths.register(&to_m);
    for _ in 0..4 {
        hear(&paths, &udp, at(1), &[&ping(2, &to_m)], SIZE);
    }
    assert_eq!(m_heard.try_recv(), Ok(Heard::Pinged(at(1))), "answered, as any ping is");
    assert_eq!(hear(&paths, &udp, at(1), &[QUIC], 4).0, Kept::Straight(at(1)), "B's packets are still B's");
    paths.heard_straight(at(1), &datagram(at(1), b_tag));
    assert_eq!(taken(&to_b), 1);
    assert!(paths.straight(at(1), machine()).is_none(), "nor can a connection to M go there");
}

#[test]
fn probes_among_quic_datagrams_are_taken_out_and_the_rest_kept_in_order() {
    let (paths, (sent, udp)) = (paths(), socket());
    let (listener, _) = prober(1);
    paths.register(&listener);
    let (one, two, last) = ([0x41u8; SIZE], [0x42u8; SIZE], [0x43u8; 10]);
    let datagrams = [&one[..], &ping(1, &listener), &two, &ping(1, &listener), &last];
    let (kept, left) = hear(&paths, &udp, at(1), &datagrams, SIZE);
    assert_eq!(kept, Kept::Other);
    assert_eq!(left, [one.as_slice(), &two, &last].concat());
    assert_eq!(sent.0.lock().unwrap().len(), 2, "each ping answered");
}

#[test]
fn a_quic_packet_that_starts_as_a_probe_does_but_isn_t_one_s_size_is_kept() {
    let (paths, (_, udp)) = (paths(), socket());
    let greased: Vec<u8> = [0x00, b'y', b'd', b'p'].into_iter().chain([0x55; 18]).collect();
    assert_eq!(hear(&paths, &udp, at(1), &[&greased], greased.len()), (Kept::Other, greased.clone()));
}

#[test]
fn a_probe_nobody_here_made_proves_nothing_and_is_never_answered() {
    let (paths, (sent, udp)) = (paths(), socket());
    let (listener, mut hearing) = prober(1);
    paths.register(&listener);
    let id = listener.ids()[0];
    let stranger =
        Exported::from_secrets(&[200; 32], &[200; 32]).key.make(Kind::Ping, id, Challenge::new(), End::Dialer);
    let unknown = ping(2, &listener);
    let pong = exported(1).key.make(Kind::Pong, id, Challenge::new(), End::Dialer);
    for forged in [stranger, unknown, pong] {
        assert_eq!(hear(&paths, &udp, at(6), &[&forged], SIZE).0, Kept::Nothing);
    }
    assert!(sent.0.lock().unwrap().is_empty());
    assert!(hearing.try_recv().is_err());
}

#[test]
fn a_probe_is_found_by_the_ids_its_connection_goes_by_now() {
    let (paths, (_, udp)) = (paths(), socket());
    let (listener, mut hearing) = prober(1);
    paths.register(&listener);
    // The other end's latest generation names another socket: not found
    // by its ids until the socket is told they changed; then by them, and
    // no longer by the earlier socket's.
    let other = ToldSocket { socket: THEIRS + 1, addresses: vec![at(1)] };
    listener.sockets(vec![FIRST.0], vec![other]);
    hear(&paths, &udp, at(1), &[&ping_by(1, THEIRS + 1)], SIZE);
    assert!(hearing.try_recv().is_err());
    paths.reindex(&listener);
    hear(&paths, &udp, at(1), &[&ping_by(1, THEIRS + 1)], SIZE);
    assert!(hearing.try_recv().is_ok());
    hear(&paths, &udp, at(1), &[&ping_by(1, THEIRS)], SIZE);
    assert!(hearing.try_recv().is_err(), "found by an earlier generation's socket");
}

/// A QUIC packet from `from` to the connection with `tag`.
fn datagram(from: SocketAddr, tag: Tag) -> crate::relay::inbox::Datagram {
    crate::relay::inbox::Datagram { from, bytes: tag.packet().into(), ecn: None }
}

/// How many datagrams wait in `inbox`.
fn taken(inbox: &crate::relay::inbox::Inbox) -> usize {
    let waker = std::task::Waker::noop();
    let mut storage = vec![[0u8; 64]; 8];
    let mut bufs: Vec<IoSliceMut<'_>> = storage.iter_mut().map(|b| IoSliceMut::new(b)).collect();
    let mut meta = vec![RecvMeta::default(); 8];
    match inbox.poll_take(&mut Context::from_waker(waker), &mut bufs, &mut meta) {
        Poll::Ready(n) => n,
        Poll::Pending => 0,
    }
}

#[test]
fn an_ipv4_path_is_sent_to_as_an_ipv6_socket_writes_it() {
    let v6: SocketAddr = "[::]:4710".parse().unwrap();
    let mapped: SocketAddr = "[::ffff:198.51.100.1]:4000".parse().unwrap();
    assert_eq!(in_family_of(v6, at(1)), mapped);
    assert_eq!(in_family_of(LOCAL, at(1)), at(1));
}

#[test]
fn a_probe_by_its_direct_path_s_ids_is_found_while_on_the_path_and_not_once_the_path_is_left() {
    let (paths, (_, udp)) = (paths(), socket());
    let (listener, mut hearing) = prober(1);
    paths.register(&listener);
    let proof = Proof { from: at(1), landed: Landed { socket: FIRST, on: Some(HEARD_ON) }, theirs: THEIRS };
    listener.goes_direct(&proof);
    // The other end's latest generation no longer names the path's socket.
    listener.sockets(vec![FIRST.0], vec![ToldSocket { socket: THEIRS + 1, addresses: vec![at(2)] }]);
    paths.reindex(&listener);
    let by_path = || ping_by(1, THEIRS);
    hear(&paths, &udp, at(1), &[&by_path()], SIZE);
    assert!(hearing.try_recv().is_ok(), "the path's own ids");
    assert!(listener.leaves_path());
    paths.reindex(&listener);
    hear(&paths, &udp, at(1), &[&by_path()], SIZE);
    assert!(hearing.try_recv().is_err(), "found by the ids of a path left");
}
