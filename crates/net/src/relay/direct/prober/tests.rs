use super::*;
use crate::relay::direct::probe::read;
use std::net::IpAddr;

const QUIET: Duration = Duration::from_secs(3);

/// The dialer's socket, and its second (on a second network); the
/// listener's one.
const DIALING: SocketId = SocketId(11);
const SECOND: SocketId = SocketId(12);
const LISTENING: SocketId = SocketId(0);

fn exported() -> Exported {
    Exported::from_secrets(&[5; 32], &[6; 32])
}

fn told(socket: SocketId, addresses: &[SocketAddr]) -> ToldSocket {
    ToldSocket { socket: socket.0, addresses: addresses.to_vec() }
}

/// Both ends of a connection, each having told the other: the dialer's
/// socket at [`at`] 1, the listener's at 2.
fn pair() -> (Prober, Prober, mpsc::Receiver<Heard>, mpsc::Receiver<Heard>) {
    let (dialer_heard, dialer_rx) = mpsc::channel(64);
    let (listener_heard, listener_rx) = mpsc::channel(64);
    let dialer = Prober::new(exported(), End::Dialer, dialer_heard, QUIET);
    let listener = Prober::new(exported(), End::Listener, listener_heard, QUIET);
    dialer.sockets(vec![DIALING.0], vec![told(LISTENING, &[at(2)])]);
    listener.sockets(vec![LISTENING.0], vec![told(DIALING, &[at(1)])]);
    (dialer, listener, dialer_rx, listener_rx)
}

/// `prober` hears `probe` from `from` on its socket `socket` at `now`, and
/// tells what it proved, as its socket does: the pong it answers with.
fn hears_on(prober: &Prober, probe: &Probe, from: SocketAddr, socket: SocketId, now: Instant) -> Option<[u8; SIZE]> {
    let answer = prober.hear(probe, from, Landed { socket, on: None }, now)?;
    prober.tell(answer.heard);
    answer.pong
}

/// [`hears_on`], on the socket the probes of [`pair`] go to at that end.
fn hears(prober: &Prober, probe: &Probe, from: SocketAddr, now: Instant) -> Option<[u8; SIZE]> {
    let socket = if prober.end == End::Dialer { DIALING } else { LISTENING };
    hears_on(prober, probe, from, socket, now)
}

fn at(n: u8) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, n], 4710))
}

fn ping(prober: &Prober, to: SocketAddr, from: SocketId, now: Instant) -> Probe {
    read(&prober.ping(to, Landed { socket: from, on: None }, now).expect("a socket of the other end's there")).unwrap()
}

#[test]
fn a_ping_is_answered_once_and_its_pong_from_where_it_went_proves_the_path() {
    let (dialer, listener, mut dialer_rx, mut listener_rx) = pair();
    let now = Instant::now();
    let ping = ping(&dialer, at(2), DIALING, now);
    let pong = hears(&listener, &ping, at(1), now).expect("answered");
    assert_eq!(listener_rx.try_recv(), Ok(Heard::Pinged(at(1))));
    // Seen again: never answered again.
    assert!(hears(&listener, &ping, at(9), now).is_none());
    assert!(listener_rx.try_recv().is_err());

    let pong = read(&pong).unwrap();
    assert!(hears(&dialer, &pong, at(2), now).is_none(), "a pong is answered with nothing");
    let landed = Landed { socket: DIALING, on: None };
    assert_eq!(dialer_rx.try_recv(), Ok(Heard::Ponged(Proof { from: at(2), landed, theirs: LISTENING.0 })));
    // The same pong again proves nothing more.
    hears(&dialer, &pong, at(2), now);
    assert!(dialer_rx.try_recv().is_err());
}

#[test]
fn a_pong_from_anywhere_but_where_its_ping_went_or_too_late_proves_nothing() {
    let (dialer, listener, mut dialer_rx, _) = pair();
    let now = Instant::now();
    let ping = ping(&dialer, at(2), DIALING, now);
    let pong = read(&hears(&listener, &ping, at(1), now).unwrap()).unwrap();
    hears(&dialer, &pong, at(7), now);
    hears(&dialer, &pong, at(2), now + QUIET);
    assert!(dialer_rx.try_recv().is_err(), "from elsewhere, or after the quiet time");
}

#[test]
fn a_pong_landing_on_another_socket_than_its_ping_left_from_proves_nothing() {
    let (dialer, listener, mut dialer_rx, _) = pair();
    dialer.sockets(vec![DIALING.0, SECOND.0], vec![told(LISTENING, &[at(2)])]);
    let now = Instant::now();
    let ping = ping(&dialer, at(2), DIALING, now);
    let pong = read(&hears(&listener, &ping, at(1), now).unwrap()).unwrap();
    hears_on(&dialer, &pong, at(2), SECOND, now);
    assert!(dialer_rx.try_recv().is_err(), "counted on another socket");
    hears_on(&dialer, &pong, at(2), DIALING, now);
    assert!(matches!(dialer_rx.try_recv(), Ok(Heard::Ponged(_))));
}

#[test]
fn a_ping_counts_only_on_the_socket_its_id_names() {
    let (dialer, listener, _, mut listener_rx) = pair();
    listener.sockets(vec![LISTENING.0, 5], vec![told(DIALING, &[at(1)])]);
    let ping = ping(&dialer, at(2), DIALING, Instant::now());
    assert!(hears_on(&listener, &ping, at(1), SocketId(5), Instant::now()).is_none());
    assert!(listener_rx.try_recv().is_err());
}

#[test]
fn the_other_end_itself_cant_make_a_pong_for_a_ping_it_never_got() {
    // The key is the other end's to hold; the challenge is drawn at
    // random, so a pong for a ping that went somewhere else can't be made.
    let (dialer, _, mut dialer_rx, _) = pair();
    let now = Instant::now();
    let id = ping(&dialer, at(2), DIALING, now).id;
    let other_end = exported();
    for guess in [Challenge([0; 16]), Challenge([1; 16]), Challenge::new()] {
        let forged = read(&other_end.key.make(Kind::Pong, id, guess, End::Listener)).unwrap();
        hears(&dialer, &forged, at(2), now);
    }
    assert!(dialer_rx.try_recv().is_err());
}

#[test]
fn a_probe_of_this_end_s_own_sent_back_or_of_another_key_proves_nothing() {
    let (dialer, _, mut dialer_rx, _) = pair();
    let now = Instant::now();
    let own = ping(&dialer, at(2), DIALING, now);
    assert!(hears(&dialer, &own, at(2), now).is_none());
    let stranger = Exported::from_secrets(&[9; 32], &[6; 32]);
    let forged = read(&stranger.key.make(Kind::Ping, own.id, Challenge::new(), End::Listener)).unwrap();
    assert!(hears(&dialer, &forged, at(2), now).is_none());
    assert!(dialer_rx.try_recv().is_err());
}

#[test]
fn only_so_many_pings_are_answered_a_second() {
    let (dialer, listener, _, _) = pair();
    let now = Instant::now();
    let answered = (0..PONGS_PER_SECOND * 2)
        .filter(|_| hears(&listener, &ping(&dialer, at(2), DIALING, now), at(1), now).is_some())
        .count();
    assert_eq!(answered, PONGS_PER_SECOND as usize);
    let later = now + Duration::from_secs(1);
    let ping = ping(&dialer, at(2), DIALING, later);
    assert!(hears(&listener, &ping, at(1), later).is_some(), "the next second has room again");
}

#[test]
fn each_pair_of_sockets_has_its_own_id_and_both_ends_take_the_same() {
    let (dialer, listener, _, _) = pair();
    let ids = |prober: &Prober| {
        let mut ids = prober.ids();
        ids.sort_by_key(|id| id.0);
        ids
    };
    assert_eq!(ids(&dialer), ids(&listener), "both ways, at both ends");
    assert_eq!(ids(&dialer).len(), 2);
    // A dialer on two networks: each of its sockets pings by an id of its
    // own, and is pinged by another.
    dialer.sockets(vec![DIALING.0, SECOND.0], vec![told(LISTENING, &[at(2)])]);
    let (first, second) = (ping(&dialer, at(2), DIALING, Instant::now()), ping(&dialer, at(2), SECOND, Instant::now()));
    assert_ne!(first.id, second.id);
    assert_eq!(ids(&dialer).len(), 4);
}

#[test]
fn a_ping_goes_only_to_a_socket_of_the_other_end_s_latest_generation() {
    let (dialer, listener, _, _) = pair();
    // The dialer moves: its latest generation names another socket, at
    // another address; the listener pings that one and never the first.
    listener.sockets(vec![LISTENING.0], vec![told(SECOND, &[at(3)])]);
    let from = Landed { socket: LISTENING, on: None };
    assert!(listener.ping(at(1), from, Instant::now()).is_none(), "a socket of an earlier generation");
    let to_second = ping(&listener, at(3), LISTENING, Instant::now());
    dialer.sockets(vec![SECOND.0], vec![told(LISTENING, &[at(2)])]);
    assert!(hears_on(&dialer, &to_second, at(2), SECOND, Instant::now()).is_some());
    // Pinged from an address it didn't tell, by a socket of its latest
    // generation: pinged back there, to that socket.
    let from_nat = ping(&dialer, at(2), SECOND, Instant::now());
    assert!(hears(&listener, &from_nat, at(9), Instant::now()).is_some());
    let back = ping(&listener, at(9), LISTENING, Instant::now());
    assert!(hears_on(&dialer, &back, at(2), SECOND, Instant::now()).is_some());
}

#[test]
fn a_direct_path_keeps_its_pair_s_ids_whatever_either_end_tells_until_it_is_left() {
    let (dialer, listener, mut dialer_rx, _) = pair();
    let now = Instant::now();
    let first = ping(&dialer, at(2), DIALING, now);
    let pong = read(&hears(&listener, &first, at(1), now).unwrap()).unwrap();
    hears(&dialer, &pong, at(2), now);
    let Ok(Heard::Ponged(proof)) = dialer_rx.try_recv() else { panic!("no proof") };
    assert!(!dialer.goes_direct(&proof), "the ids it goes by now already");
    let keepalive = read(&dialer.keepalive(&proof, now)).unwrap();
    assert_eq!(keepalive.id, first.id, "the path's keepalives go by its pair's ids");
    // The dialer's latest generation no longer names the path's socket (a
    // fresh one took its place): the path's ids are still taken, at the
    // listener too while it is on the path.
    dialer.sockets(vec![SECOND.0], vec![told(LISTENING, &[at(2)])]);
    assert!(dialer.ids().contains(&first.id));
    let on_path = Proof { from: at(1), landed: Landed { socket: LISTENING, on: None }, theirs: DIALING.0 };
    listener.goes_direct(&on_path);
    listener.sockets(vec![LISTENING.0], vec![told(SECOND, &[at(3)])]);
    assert!(hears(&listener, &keepalive, at(1), now + Duration::from_millis(1)).is_some(), "a keepalive refused");
    assert!(listener.leaves_path(), "left: they go");
    assert!(!listener.ids().contains(&first.id));
}

#[test]
fn a_pong_at_the_listener_counts_only_where_it_lands_on_the_address_its_ping_left_from() {
    // #240: the listener's one socket is bound to every address, so
    // its number alone says nothing of where a pong landed.
    let (dialer, listener, _, mut listener_rx) = pair();
    let now = Instant::now();
    let (sent_from, elsewhere) = (IpAddr::from([198, 51, 100, 7]), IpAddr::from([203, 0, 113, 7]));
    let from = Landed { socket: LISTENING, on: Some(sent_from) };
    let ping = read(&listener.ping(at(1), from, now).unwrap()).unwrap();
    let pong = read(&hears(&dialer, &ping, at(2), now).unwrap()).unwrap();
    let landed = |on| Landed { socket: LISTENING, on: Some(on) };
    assert!(listener.hear(&pong, at(1), landed(elsewhere), now).is_none(), "landed on another address");
    let answer = listener.hear(&pong, at(1), landed(sent_from), now).expect("landed where its ping left from");
    listener.tell(answer.heard);
    let proof = Proof { from: at(1), landed: landed(sent_from), theirs: DIALING.0 };
    assert_eq!(listener_rx.try_recv(), Ok(Heard::Ponged(proof)));
}
