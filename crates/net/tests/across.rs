//! Two connections from one device to a machine across one shaped link: a
//! terminal's, with the daemon's usual congestion control, and a
//! forward's, with the controller a test chooses. Direct, the link stands
//! in front of the machine; through a relay, in front of the relay, as
//! the device's own uplink to it, and the two connections share the
//! device's one connection to the relay, as a daemon's do.

use crate::bulk::Bulk;
use crate::dialing::{Dialed, dialed_and_accepted};
use crate::keystrokes::{Keystrokes, echo};
use crate::relay_support::{TestRelayExt as _, WAIT, on_loopback};
use crate::relayed::go_to;
use crate::shaped_link::{Shape, ShapedLink};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Listener, Through, Timers, Yields};
use yori_net::relay::RelayPlaces;
use yori_net::tls::Expect;
use yori_relay_client::RelayAt;
use yori_test_relay::TestRelay;

/// How the machine is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    Relayed,
}

/// The congestion control a forward's connection sends under.
#[derive(Clone, Copy, Debug)]
pub enum Control {
    /// The daemon's usual, every connection's but a forward's.
    Usual,
    /// The forward connection's, holding the queue at a target.
    Yielding(Duration),
}

/// A device's two connections to a machine across a shaped link, each end
/// of each.
pub struct Across {
    pub link: ShapedLink,
    terminal: (Connection, Connection),
    forward: (Connection, Connection),
    places: RelayPlaces,
    _listener: Listener,
    _relay: Option<TestRelay>,
}

impl Across {
    /// A machine reached by `route` across a link shaped as `shape`, a
    /// forward's connection to it sending under `control`.
    pub async fn connect(route: Route, shape: Shape, control: Control) -> Across {
        let machine = DeviceKey::generate().unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut listener = Listener::on(socket, &machine, Timers::default(), Arc::new(|_| {}), None).unwrap();
        listener.relay().tells(on_loopback());
        let device = DeviceKey::generate().unwrap();
        let places = RelayPlaces::default();
        let dialer = || Dialer::new(device.clone(), Timers::default()).telling(on_loopback()).placed(places.clone());
        let forwarding = match control {
            Control::Usual => dialer(),
            Control::Yielding(target) => dialer().yielding(Yields::aiming_at(target)),
        };
        let (link, relay, way) = match route {
            Route::Direct => {
                let link = ShapedLink::to(listener.local_addr(), shape);
                let way = Way::Direct(vec![link.front.to_string()]);
                (link, None, way)
            }
            Route::Relayed => {
                let relay = TestRelay::start().await;
                go_to(&listener, relay.at()).await;
                let link = ShapedLink::to(relay.udp_addr(), shape);
                let at = RelayAt { host: link.front.ip().to_string(), port: link.front.port(), ..relay.at() };
                (link, Some(relay), Way::Relayed(Through { relay: Arc::new(at), key: machine.public() }))
            }
        };
        let terminal = way.dial(&dialer(), &mut listener, &machine).await;
        let forward = way.dial(&forwarding, &mut listener, &machine).await;
        Across { link, terminal, forward, places, _listener: listener, _relay: relay }
    }

    /// Through a relay, the room left for packets waiting on the device
    /// to go out on its connection to the relay, which both connections
    /// share: less than with nothing waiting is a queue the link never
    /// sees. `None` direct.
    pub async fn room_toward_relay(&self) -> Option<usize> {
        self.places.datagram_room().await
    }

    /// Start typing in the terminal: its keystrokes, echoed by the machine.
    pub async fn typing(&self) -> (Keystrokes, tokio::task::JoinHandle<()>) {
        let (send, recv) = self.terminal.0.open_stream().await.unwrap();
        let keystrokes = Keystrokes::start(send, recv);
        let (back, read) = self.terminal.1.accept_stream(WAIT).await.unwrap();
        (keystrokes, echo(back, read))
    }

    /// Start the forward sending `bytes` from the device to the machine.
    pub async fn forwarding(&self, bytes: u64) -> Bulk {
        let (send, _) = self.forward.0.open_stream().await.unwrap();
        let mut bulk = Bulk::start(send, bytes);
        let (_, recv) = self.forward.1.accept_stream(WAIT).await.unwrap();
        bulk.counting(recv);
        bulk
    }
}

/// How a dial reaches the machine.
enum Way {
    Direct(Vec<String>),
    Relayed(Through),
}

impl Way {
    /// `dialer`'s connection to `machine` by this way, accepted by
    /// `listener`: the device's end, then the machine's.
    async fn dial(&self, dialer: &Dialer, listener: &mut Listener, machine: &DeviceKey) -> (Connection, Connection) {
        match self {
            Way::Direct(addresses) => {
                let to = Dialed { name: "machine", addresses, expect: Expect::Key(machine.public()), alpn: ALPN };
                dialed_and_accepted(dialer, listener, to).await
            }
            Way::Relayed(through) => {
                let dialed = dialer.dial_through("machine", &[], through, ALPN).await.unwrap();
                let arrived = tokio::time::timeout(WAIT, listener.accept()).await.unwrap().unwrap();
                (dialed, arrived)
            }
        }
    }
}
