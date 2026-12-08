//! A test's dial of a listener, and the connection it accepts, bounded.
//! Waiting on both together never returns if the dial gives up (a loaded
//! machine can stall past a short handshake timer): the listener then
//! never has a connection to accept. Here the dial is the test's setup,
//! given a start-up's allowance as any process a test starts is: one that
//! found nothing answering is made again, within [`SETUP`] (the product's
//! own timers are never raised for a busy machine); any other failure ends
//! the test at once with its error, and a connection that never comes
//! ends it within [`SETUP`]. A dial that gave up never left the listener a
//! connection: its handshake ends only with the dialer's last message,
//! after which the dialer has its connection.

use std::time::Duration;
use yori_net::quic::{Connection, DialError, Dialer, Listener};
use yori_net::tls::Expect;

/// How long a dial and its acceptance may take together before the test
/// fails: far past any handshake's own timers, so only a stall reaches it.
const SETUP: Duration = Duration::from_secs(30);

/// Where a test dials: the name it dials, its addresses, the key it
/// expects there and the protocol.
pub struct Dialed<'a> {
    pub name: &'a str,
    pub addresses: &'a [String],
    pub expect: Expect,
    pub alpn: &'a [u8],
}

/// `dialer` dials `to`, and `listener` accepts the connection: the
/// dialer's end, then the listener's.
pub async fn dialed_and_accepted(dialer: &Dialer, listener: &mut Listener, to: Dialed<'_>) -> (Connection, Connection) {
    let dialing = dialed_once_answered(dialer, &to);
    let accepting = listener.accept();
    let deadline = tokio::time::sleep(SETUP);
    tokio::pin!(dialing, accepting, deadline);
    let (mut dialed, mut arrived) = (None, None);
    while dialed.is_none() || arrived.is_none() {
        tokio::select! {
            result = &mut dialing, if dialed.is_none() => {
                dialed = Some(result);
            }
            connection = &mut accepting, if arrived.is_none() => {
                arrived = Some(connection.expect("the listener stopped before a connection arrived"));
            }
            () = &mut deadline => panic!(
                "no connection within {SETUP:?}: the dial {}, the listener {}",
                if dialed.is_some() { "had one" } else { "hadn't finished" },
                if arrived.is_some() { "had one" } else { "had none" },
            ),
        }
    }
    (dialed.expect("dialed"), arrived.expect("accepted"))
}

/// `dialer` dials `to` until something answers there, within [`SETUP`]:
/// its connection. Any other failure, or no answer by then, ends the test.
async fn dialed_once_answered(dialer: &Dialer, to: &Dialed<'_>) -> Connection {
    let until = tokio::time::Instant::now() + SETUP;
    loop {
        match dialer.dial(to.name, to.addresses, to.expect, to.alpn).await {
            Ok(connection) => return connection,
            Err(DialError::NoAnswer(_)) if tokio::time::Instant::now() < until => continue,
            Err(why) => panic!("dialing {} failed: {why}", to.name),
        }
    }
}

#[tokio::test]
#[should_panic(expected = "dialing studio failed")]
async fn a_dial_that_fails_ends_the_test_with_its_error_rather_than_waiting_for_the_listener() {
    let key = yori_net::DeviceKey::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener =
        Listener::on(socket, &key, yori_net::quic::Timers::default(), std::sync::Arc::new(|_| {}), None).unwrap();
    let addresses = vec![listener.local_addr().to_string()];
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), yori_net::quic::Timers::default());
    // Another key than the listener's: the dial fails, and nothing arrives.
    let someone_else = yori_net::DeviceKey::generate().unwrap().public();
    let to =
        Dialed { name: "studio", addresses: &addresses, expect: Expect::Key(someone_else), alpn: yori_net::quic::ALPN };
    dialed_and_accepted(&dialer, &mut listener, to).await;
}
