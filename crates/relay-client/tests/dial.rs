//! Dialing a key through a relay, as a machine's end does
//! it: a dial asked of a relay that is gone fails at once, and one given
//! up after the relay opened it is hung up. (What the relay passes and to
//! whom is the relay's to test.)

use crate::support::machine;
use yori_net::DeviceKey;
use yori_relay_client::{Event, Failed};
use yori_relay_protocol::frame::DialRefused;
use yori_test_relay::TestRelay;
use yori_test_relay::waiting::eventually;

#[tokio::test]
async fn a_dial_asked_of_a_relay_that_is_gone_fails_and_never_waits() {
    let mut relay = TestRelay::start().await;
    let mut machine = machine(&relay).await;
    let somebody = DeviceKey::generate().unwrap().public();
    relay.stop().await;
    assert_eq!(machine.connection.dial(somebody).await, Err(Failed::Gone));
    assert_eq!(machine.connection.listen().await, Err(Failed::Gone));
    assert_eq!(machine.events.next().await, None);
}

#[tokio::test]
async fn a_dial_given_up_after_the_relay_opened_it_is_hung_up() {
    let relay = TestRelay::start().await;
    let mut listener = machine(&relay).await;
    listener.connection.listen().await.unwrap();
    let dialer = machine(&relay).await;

    // Asked for, and left unread: the relay opens it meanwhile.
    let mut asked = Box::pin(dialer.connection.dial(listener.key.public()));
    assert!(futures_util::poll!(&mut asked).is_pending());
    let (arrived, _) = listener.arrived().await;
    eventually(async || Some(relay.counts().await.dials).filter(|dials| *dials == 1).ok_or(())).await.unwrap();
    // An ask after it has its answer: the first one's came before it,
    // on the same stream, and nobody has read it.
    let nobody = dialer.connection.dial(DeviceKey::generate().unwrap().public()).await;
    assert_eq!(nobody, Err(Failed::Refused(DialRefused::NobodyListening)));

    // Given up: the dial is over for the listener, and the key can be
    // dialed again on this connection.
    drop(asked);
    assert_eq!(listener.next().await, Event::Ended { dial: arrived });
    dialer.connection.dial(listener.key.public()).await.unwrap();
    assert_eq!(relay.counts().await.dials, 1);
}
