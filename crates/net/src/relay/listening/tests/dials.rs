//! The dials a listener keeps (how many, from where, for how long), what
//! it logs of its relay, and its two sources taking turns.

use super::*;
use crate::relay::arrivals::{MAX_ARRIVED, MAX_FROM_ONE};

fn from(n: u32) -> SocketAddr {
    let [_, a, b, c] = n.to_be_bytes();
    SocketAddr::from(([198, a, b, c], 4000))
}

fn arrived(dial: u32, address: SocketAddr) -> Event {
    Event::Arrived { dial: DialId(dial), address }
}

fn packet(dial: u32, bytes: &'static [u8]) -> Event {
    Event::Packet { dial: DialId(dial), packet: Bytes::from_static(bytes) }
}

/// Let `socket`'s endpoint read all its relay has brought: the packets,
/// over more looks than any script here needs.
fn read_all(socket: &ListenSocket) -> Vec<Vec<u8>> {
    (0..64).flat_map(|_| heard(socket)).map(|(_, packet)| packet).collect()
}

#[test]
fn one_dial_more_than_an_address_may_have_is_hung_up_and_a_dial_named_twice_is_kept() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    let one_address = from(1);
    let mut events: Vec<Event> = (0..MAX_FROM_ONE as u32).map(|dial| arrived(dial, one_address)).collect();
    // One more from there, the first named again, and one from elsewhere.
    events.extend([arrived(100, one_address), arrived(0, one_address), arrived(101, from(2))]);
    events.extend([packet(0, b"first"), packet(100, b"too many"), packet(101, b"elsewhere")]);
    let link = listening_at(&socket, events);

    assert_eq!(read_all(&socket), [b"first".to_vec(), b"elsewhere".to_vec()]);
    assert_eq!(*link.hung_up.lock().unwrap(), [DialId(100)]);
}

#[test]
fn one_dial_more_than_a_listener_keeps_is_hung_up() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    let mut events: Vec<Event> = (0..MAX_ARRIVED as u32).map(|dial| arrived(dial, from(dial))).collect();
    events.extend([arrived(1000, from(1000)), packet(1000, b"too many"), packet(7, b"kept")]);
    let link = listening_at(&socket, events);

    assert_eq!(read_all(&socket), [b"kept".to_vec()]);
    assert_eq!(*link.hung_up.lock().unwrap(), [DialId(1000)]);
}

#[test]
fn a_dial_that_brought_nothing_makes_way_for_the_next_and_one_in_use_stays() {
    let udp = Arc::new(Scripted::default());
    // A dial that never brought a packet is unused at once; one that
    // has is kept.
    let quiet = Quiet { unheard: Duration::ZERO, ..NEVER_QUIET };
    let Listening { socket, .. } = listener_with(&udp, quiet);
    let events = [arrived(1, from(1)), arrived(2, from(2)), packet(2, b"in use"), arrived(3, from(3))];
    let link = listening_at(&socket, events);

    assert_eq!(read_all(&socket), [b"in use".to_vec()]);
    // The second arrival ended the first; the third, nothing in use.
    assert_eq!(*link.hung_up.lock().unwrap(), [DialId(1)]);
}

#[test]
fn a_relay_that_holds_packets_back_is_said_in_the_log_once() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, lines, .. } = listener_on(&udp);
    listening_at(&socket, [Event::Limiting, Event::Limiting, Event::Limiting]);
    assert!(read_all(&socket).is_empty());
    assert_eq!(*lines.lock().unwrap(), [LIMITING]);
}

#[test]
fn the_relay_and_the_udp_socket_take_turns_however_much_either_brings() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    let machine: SocketAddr = "203.0.113.1:5000".parse().unwrap();
    let events = std::iter::once(arrived(1, from(1))).chain((0..6).map(|_| packet(1, b"relayed")));
    listening_at(&socket, events);
    // The dial is known before either has anything for the endpoint.
    assert!(heard_in(&*socket, 1).is_empty());
    udp.hears.lock().unwrap().extend([(machine, &b"direct"[..]); 6]);

    // An endpoint with room for two at a time: each source fills a look
    // when it is its turn, so neither waits for the other to run dry.
    let looks: Vec<Vec<Vec<u8>>> =
        (0..4).map(|_| heard_in(&*socket, 2).into_iter().map(|(_, packet)| packet).collect()).collect();
    let all_of = |packet: &[u8]| vec![packet.to_vec(); 2];
    assert_eq!(looks, [all_of(b"direct"), all_of(b"relayed"), all_of(b"direct"), all_of(b"relayed")]);
}
