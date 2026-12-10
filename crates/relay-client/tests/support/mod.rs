//! What the tests of a machine's end share, against the relay program
//! started for a test (`yori_test_relay`): where a machine finds it,
//! machines connected to it, and stand-ins for the networks between them.

pub mod answering;
pub mod relay_end;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yori_net::DeviceKey;
use yori_relay_client::{Connection, Event, Events, RelayAt, UDP_PATIENCE};
use yori_relay_protocol::handshake::check::Check;
use yori_test_relay::TestRelay;
use yori_test_relay::waiting::WAIT;

/// Where `relay` is, known by its pin, for a machine that goes over UDP
/// however busy the test machine is.
pub fn at(relay: &TestRelay) -> RelayAt {
    RelayAt {
        host: "127.0.0.1".to_string(),
        port: relay.udp_addr().port(),
        check: Check::Pinned(relay.pin()),
        udp_patience: WAIT,
    }
}

/// Where `relay` is for a machine that gives UDP no time at all, and so
/// goes over TCP, on the same port.
pub fn at_over_tcp(relay: &TestRelay) -> RelayAt {
    RelayAt { udp_patience: Duration::ZERO, ..at(relay) }
}

/// Where `relay` is for a machine behind the blocked UDP of
/// [`TestRelay::where_udp_is_blocked`]: UDP there gets its second.
pub fn at_behind_blocked_udp(relay: &TestRelay) -> RelayAt {
    RelayAt { port: relay.tcp_addr().port(), udp_patience: UDP_PATIENCE, ..at(relay) }
}

/// A machine with a new key, connected to `relay` and proved.
pub async fn machine(relay: &TestRelay) -> Machine {
    machine_of(relay, DeviceKey::generate().unwrap()).await
}

/// A connection of `key`'s to `relay`, proved.
pub async fn machine_of(relay: &TestRelay, key: DeviceKey) -> Machine {
    let (connection, events) = yori_relay_client::connect(&at(relay), &key).await.unwrap();
    Machine { key, connection, events }
}

/// One connection to a relay, and the key it proved.
pub struct Machine {
    pub key: DeviceKey,
    pub connection: Connection,
    pub events: Events,
}

impl Machine {
    /// Its next event.
    pub async fn next(&mut self) -> Event {
        let next = tokio::time::timeout(WAIT, self.events.next()).await;
        next.expect("no event came").expect("the connection to the relay ended")
    }

    /// Its next event, which is a packet: the dial it came on, and it.
    pub async fn packet(&mut self) -> (yori_relay_protocol::frame::DialId, Vec<u8>) {
        match self.next().await {
            Event::Packet { dial, packet } => (dial, packet.to_vec()),
            other => panic!("expected a packet, got {other:?}"),
        }
    }

    /// Its next event, which is a dial arriving: the dial, and where the
    /// relay said it came from.
    pub async fn arrived(&mut self) -> (yori_relay_protocol::frame::DialId, SocketAddr) {
        match self.next().await {
            Event::Arrived { dial, address } => (dial, address),
            other => panic!("expected a dial to arrive, got {other:?}"),
        }
    }
}

/// A UDP stand-in, on loopback, for a network in front of `relay` that
/// loses the first packet a machine sends and passes everything after,
/// both ways: what a machine's end of the relay protocol meets on any
/// real network now and then. Where it listens; it passes packets until its task is
/// aborted.
pub async fn losing_the_first_packet(relay: SocketAddr) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let front = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = front.local_addr().unwrap();
    let passing = tokio::spawn(async move {
        let (mut from_machine, mut from_relay) = (vec![0u8; 65536], vec![0u8; 65536]);
        let (mut machine, mut lost) = (None, false);
        loop {
            tokio::select! {
                Ok((n, from)) = front.recv_from(&mut from_machine) => {
                    machine = Some(from);
                    if std::mem::replace(&mut lost, true) {
                        let _ = back.send_to(&from_machine[..n], relay).await;
                    }
                }
                Ok((n, _)) = back.recv_from(&mut from_relay) => {
                    if let Some(machine) = machine {
                        let _ = front.send_to(&from_relay[..n], machine).await;
                    }
                }
            }
        }
    });
    (at, passing)
}

/// A UDP stand-in, on loopback, for the network a machine reaches
/// `relay` through: each machine's packets pass on a socket of its own,
/// until the network it came from is gone ([`Stranding::strands`]), when
/// nothing more passes for it either way, as when a machine leaves a
/// network. Machines that come after pass as before.
pub struct Stranding {
    /// Where machines reach it.
    pub front: SocketAddr,
    stranded: Arc<Mutex<Vec<SocketAddr>>>,
    seen: Arc<Mutex<Vec<SocketAddr>>>,
    passing: tokio::task::JoinHandle<()>,
}

impl Drop for Stranding {
    fn drop(&mut self) {
        self.passing.abort();
    }
}

impl Stranding {
    pub async fn to(relay: SocketAddr) -> Stranding {
        let front = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let at = front.local_addr().unwrap();
        let (stranded, seen) = (Arc::<Mutex<Vec<SocketAddr>>>::default(), Arc::<Mutex<Vec<SocketAddr>>>::default());
        let passing = tokio::spawn(strand_pass(front, relay, stranded.clone(), seen.clone()));
        Stranding { front: at, stranded, seen, passing }
    }

    /// Every machine that has sent through it so far is stranded.
    pub fn strands(&self) {
        let seen = self.seen.lock().unwrap().clone();
        self.stranded.lock().unwrap().extend(seen);
    }
}

/// Pass what reaches `front` to `relay`, each machine from a socket of
/// its own, and what comes back, but nothing of a stranded machine's.
async fn strand_pass(
    front: Arc<tokio::net::UdpSocket>,
    relay: SocketAddr,
    stranded: Arc<Mutex<Vec<SocketAddr>>>,
    seen: Arc<Mutex<Vec<SocketAddr>>>,
) {
    let mut ways: std::collections::HashMap<SocketAddr, Arc<tokio::net::UdpSocket>> = Default::default();
    let mut buf = vec![0u8; 65536];
    let mut backs = tokio::task::JoinSet::new();
    loop {
        let Ok((n, machine)) = front.recv_from(&mut buf).await else { return };
        if stranded.lock().unwrap().contains(&machine) {
            continue;
        }
        let way = match ways.get(&machine) {
            Some(way) => way.clone(),
            None => {
                let way = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
                seen.lock().unwrap().push(machine);
                backs.spawn(strand_back(way.clone(), front.clone(), machine, stranded.clone()));
                ways.insert(machine, way.clone());
                way
            }
        };
        let _ = way.send_to(&buf[..n], relay).await;
    }
}

/// Pass what the relay sends back on `way` out of `front` to `machine`,
/// unless it is stranded.
async fn strand_back(
    way: Arc<tokio::net::UdpSocket>,
    front: Arc<tokio::net::UdpSocket>,
    machine: SocketAddr,
    stranded: Arc<Mutex<Vec<SocketAddr>>>,
) {
    let mut buf = vec![0u8; 65536];
    while let Ok((n, _)) = way.recv_from(&mut buf).await {
        if !stranded.lock().unwrap().contains(&machine) {
            let _ = front.send_to(&buf[..n], machine).await;
        }
    }
}
