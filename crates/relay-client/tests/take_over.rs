//! A machine's connection taken over from a new network, through a machine's
//! end of the protocol: its holders keep listening and every dial, the relay
//! sees a new connection from the new address, and a connection whose place the
//! relay gave up ends at once when its take-over is refused. (That a key with
//! every connection it may have still takes one over is the relay's to test.)

use crate::support::{Stranding, at, machine};
use std::time::Duration;
use yori_net::DeviceKey;
use yori_relay_client::{Event, NotTakenOver, RelayAt};
use yori_relay_protocol::frame::Refused;
use yori_test_relay::waiting::{SHORT_GRACE, WAIT, eventually};
use yori_test_relay::{Options, TestRelay, Timer};

#[tokio::test]
async fn a_connection_taken_over_keeps_its_listening_and_dials_from_its_new_address() {
    let relay = TestRelay::start().await;
    let mut listener = machine(&relay).await;
    listener.connection.listen().await.unwrap();
    let mut dialer = machine(&relay).await;
    let dial = dialer.connection.dial(listener.key.public()).await.unwrap();
    let (arrived, _) = listener.arrived().await;
    let was_at = listener.connection.public_address();

    // Each connection it makes goes out on a socket of its own: the
    // relay sees it from a new address, as from a new network.
    listener.connection.take_over().await.unwrap();
    let now_at = listener.connection.public_address();
    assert_ne!(now_at, was_at, "the same address");
    let counts = relay.counts().await;
    assert_eq!((counts.connections, counts.listening, counts.dials, counts.taken_over), (2, 1, 1, 1), "{counts:?}");

    // The same dial, both ways, and the key is still listened for.
    assert!(dialer.connection.send(dial, b"to where it is now"));
    assert_eq!(listener.packet().await, (arrived, b"to where it is now".to_vec()));
    assert!(listener.connection.send(arrived, b"and back"));
    assert_eq!(dialer.packet().await, (dial, b"and back".to_vec()));
    let other = machine(&relay).await;
    other.connection.dial(listener.key.public()).await.unwrap();
    listener.arrived().await;
}

#[tokio::test]
async fn a_connection_whose_place_the_relay_gave_up_ends_when_its_take_over_is_refused() {
    let timers = vec![(Timer::SilentFor, Duration::from_millis(500)), (Timer::PlaceGrace, SHORT_GRACE)];
    let relay = TestRelay::with(Options { timers, ..Options::default() }).await;
    let stranding = Stranding::to(relay.udp_addr()).await;
    let at = RelayAt { port: stranding.front.port(), ..at(&relay) };
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events) = yori_relay_client::connect(&at, &key).await.unwrap();
    connection.listen().await.unwrap();

    // Its network goes and says nothing more: the relay gives its place up.
    stranding.strands();
    eventually(async || if relay.counts().await.connections == 0 { Ok(()) } else { Err(()) }).await.unwrap();
    let refused = connection.take_over().await;
    assert_eq!(refused, Err(NotTakenOver::Refused(Refused::NotTakenOver)));
    let ended = tokio::time::timeout(WAIT, async {
        while let Some(event) = events.next().await {
            assert!(!matches!(event, Event::Packet { .. }), "{event:?}");
        }
    });
    ended.await.expect("the connection went on");
}
