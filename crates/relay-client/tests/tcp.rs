//! Where UDP is blocked: a machine
//! whose packets to the relay's UDP port get no answer for a second
//! reaches it by TLS over TCP on the same port number, and one that gives
//! UDP no time sends it nothing; one whose first packet is lost, as on
//! any network now and then, still reaches it over UDP. (That one port
//! serves both under the same rules is the relay's to test.)

use crate::support::{at, at_behind_blocked_udp, losing_the_first_packet, machine};
use std::time::{Duration, Instant};
use yori_net::DeviceKey;
use yori_relay_client::{Event, RelayAt, Transport, UDP_PATIENCE, connect};
use yori_relay_protocol::frame::MAX_PACKET;
use yori_test_relay::TestRelay;

#[tokio::test]
async fn a_machine_whose_udp_gets_no_answer_reaches_the_relay_over_tcp() {
    let (relay, _silent) = TestRelay::where_udp_is_blocked().await;
    let key = DeviceKey::generate().unwrap();
    let started = Instant::now();
    let (listener, mut events) = connect(&at_behind_blocked_udp(&relay), &key).await.unwrap();
    assert!(started.elapsed() >= UDP_PATIENCE, "UDP was given its second first");
    assert_eq!(listener.transport(), Transport::Tcp);
    assert!(listener.public_address().ip().is_loopback());
    listener.listen().await.unwrap();

    // A dialer over UDP and the listener over TCP: whole packets both ways.
    let mut dialer = machine(&relay).await;
    assert_eq!(dialer.connection.transport(), Transport::Udp);
    let dial = dialer.connection.dial(key.public()).await.unwrap();
    let Some(Event::Arrived { dial: arrived, address }) = events.next().await else { panic!("no dial arrived") };
    assert_eq!(address, dialer.connection.public_address());
    let whole = vec![0x5a; MAX_PACKET];
    assert!(dialer.connection.send(dial, &whole));
    assert_eq!(events.next().await, Some(Event::Packet { dial: arrived, packet: whole.clone().into() }));
    assert!(listener.send(arrived, &whole));
    assert_eq!(dialer.packet().await, (dial, whole));
}

/// A machine that gives UDP no time at all sends it nothing: a handshake
/// given up at once could still reach the relay and take the place its
/// connection over TCP then finds taken.
#[tokio::test]
async fn a_machine_that_gives_udp_no_time_sends_it_nothing() {
    let (relay, silent) = TestRelay::where_udp_is_blocked().await;
    let at = RelayAt { udp_patience: Duration::ZERO, ..at_behind_blocked_udp(&relay) };
    let (connection, _events) = connect(&at, &DeviceKey::generate().unwrap()).await.unwrap();
    assert_eq!(connection.transport(), Transport::Tcp);
    silent.set_nonblocking(true).unwrap();
    let sent = silent.recv_from(&mut [0; 2048]);
    assert!(sent.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock), "UDP was sent {sent:?}");
}

#[tokio::test]
async fn a_machine_whose_first_packet_to_the_relay_is_lost_still_reaches_it_over_udp() {
    let relay = TestRelay::start().await;
    let (lossy, passing) = losing_the_first_packet(relay.udp_addr()).await;
    // Nothing takes TCP at that port: a machine that gave UDP up would
    // fail to reach the relay at all.
    let at = RelayAt { port: lossy.port(), udp_patience: UDP_PATIENCE, ..at(&relay) };
    let started = Instant::now();
    let (connection, _events) = connect(&at, &DeviceKey::generate().unwrap()).await.unwrap();
    assert_eq!(connection.transport(), Transport::Udp);
    assert!(started.elapsed() < UDP_PATIENCE, "it took {:?}", started.elapsed());
    passing.abort();
}
