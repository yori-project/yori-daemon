//! Two connections from one device to a machine across one shaped link: a
//! terminal's, with the daemon's usual congestion control, and a
//! forward's, the forward connection itself or a plain connection with the
//! controller a test chooses, sending either way. Direct, the link stands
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
use tokio::io::AsyncWriteExt as _;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, ALPN_FORWARD_1, Connection, Dialer, Listener, Through, Timers, Yields};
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

/// The connection a forward goes on, and the congestion control it sends
/// under.
#[derive(Clone, Copy, Debug)]
pub enum Control {
    /// A plain connection, with the daemon's usual congestion control,
    /// every connection's but a forward's.
    Usual,
    /// A plain connection whose dialing end yields, holding the queue at a
    /// target: what each target costs, sending from the device.
    Yielding(Duration),
    /// The forward connection itself (`yori-forward/1`), dialed and
    /// accepted as daemons do: it yields at both ends.
    Forward,
}

/// Which end of the forward sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The device sends to the machine.
    Upload,
    /// The machine sends to the device.
    Download,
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
        let (forwarding, alpn) = match control {
            Control::Usual => (dialer(), ALPN),
            Control::Yielding(target) => (dialer().yielding(Yields::aiming_at(target)), ALPN),
            Control::Forward => (dialer(), ALPN_FORWARD_1),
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
        let terminal = way.dial(&dialer(), &mut listener, &machine, ALPN).await;
        let forward = way.dial(&forwarding, &mut listener, &machine, alpn).await;
        if alpn == ALPN_FORWARD_1 {
            forward.1.let_forwards_in();
        }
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

    /// Start the forward sending `bytes` the way `direction` says.
    pub async fn forwarding(&self, bytes: u64, direction: Direction) -> Bulk {
        let (device, machine) = &self.forward;
        let (mut send, recv) = device.open_stream().await.unwrap();
        if direction == Direction::Upload {
            let mut bulk = Bulk::start(send, bytes);
            let (_, recv) = machine.accept_stream(WAIT).await.unwrap();
            bulk.counting(recv);
            return bulk;
        }
        // The machine is told of the stream by what comes on it.
        send.write_all(b"?").await.unwrap();
        send.shutdown().await.unwrap();
        let (back, _) = machine.accept_stream(WAIT).await.unwrap();
        let mut bulk = Bulk::start(back, bytes);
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
    /// `dialer`'s connection to `machine` for `alpn` by this way, accepted
    /// by `listener`: the device's end, then the machine's.
    async fn dial(
        &self,
        dialer: &Dialer,
        listener: &mut Listener,
        machine: &DeviceKey,
        alpn: &'static [u8],
    ) -> (Connection, Connection) {
        match self {
            Way::Direct(addresses) => {
                let to = Dialed { name: "machine", addresses, expect: Expect::Key(machine.public()), alpn };
                dialed_and_accepted(dialer, listener, to).await
            }
            Way::Relayed(through) => {
                let dialed = dialer.dial_through("machine", &[], through, alpn).await.unwrap();
                let arrived = tokio::time::timeout(WAIT, listener.accept()).await.unwrap().unwrap();
                (dialed, arrived)
            }
        }
    }
}
