//! What the tests of going direct share: a connection dialed through a
//! real relay between two machines on loopback, with its one stream, and
//! a network a test can join them by, cut, or make pass probes alone.

use crate::network::Network;
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, on_loopback};
use crate::relayed::{accept, go_to, listener, through};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;
use yori_net::DeviceKey;
use yori_net::PublicKey;
use yori_net::quic::{ALPN, Alpn, Connection, Dialer, Listener, ListenerCloser, RecvStream, SendStream, Timers, Via};
use yori_net::relay::{AtRelay, OwnAddresses};
use yori_net::tls::Expect;
use yori_proto::major::Major;
use yori_test_relay::TestRelay;

/// A file of the addresses a listener tells, as the test writes them.
pub struct Told(PathBuf);

impl Told {
    pub fn new() -> Told {
        let mut suffix = [0u8; 8];
        getrandom::fill(&mut suffix).unwrap();
        let name = format!("yori-direct-{}-{:x}", std::process::id(), u64::from_ne_bytes(suffix));
        Told(std::env::temp_dir().join(name))
    }

    pub fn are(&self, addresses: &[SocketAddr]) {
        let lines: Vec<String> = addresses.iter().map(SocketAddr::to_string).collect();
        let _ = std::fs::remove_dir(&self.0);
        std::fs::write(&self.0, lines.join("\n")).unwrap();
    }

    /// The machine's networks can't be read: a folder stands where the
    /// file was, until [`Told::are`] writes it again.
    pub fn unreadable(&self) {
        let _ = std::fs::remove_file(&self.0);
        std::fs::create_dir(&self.0).unwrap();
    }

    /// The machine has `addresses` on the network numbered `network`: one
    /// numbered otherwise than before is another, whatever its addresses.
    pub fn are_on_network(&self, addresses: &[SocketAddr], network: u64) {
        let lines: Vec<String> = addresses.iter().map(SocketAddr::to_string).collect();
        std::fs::write(&self.0, format!("{}\nnetwork {network}", lines.join("\n"))).unwrap();
    }

    /// As [`Told::are_on_network`], each of `elsewhere` reached through an
    /// interface the file doesn't list (a tunnel's): nothing listed sends
    /// there.
    pub fn reach_elsewhere(&self, addresses: &[SocketAddr], network: u64, elsewhere: &[std::net::IpAddr]) {
        let mut lines: Vec<String> = addresses.iter().map(SocketAddr::to_string).collect();
        lines.push(format!("network {network}"));
        lines.extend(elsewhere.iter().map(|ip| format!("elsewhere {ip}")));
        std::fs::write(&self.0, lines.join("\n")).unwrap();
    }

    /// The addresses as a machine reads them from this file.
    pub fn own(&self) -> OwnAddresses {
        OwnAddresses::Listed(self.0.clone())
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// A connection dialed through a relay, at both ends, with its one
/// stream; and the network that may join the two machines directly.
pub struct Pair {
    /// Its relay, which a test may stop and start again where it was.
    pub relay: TestRelay,
    /// The listener's place at its relay.
    pub at_relay: AtRelay,
    /// What closes the listener, as its daemon's stop or restart does.
    pub closer: ListenerCloser,
    /// The listener, as its daemon would: taking in the connections that
    /// move, each by its key (a test's machine lets every key in).
    _taking: Taking,
    pub network: Network,
    pub told: Told,
    /// What the dialer tells as its addresses, for a pair whose dialer
    /// reads them from a file ([`Pair::dialer_telling`]).
    pub dialer_told: Option<Told>,
    pub dialed: Connection,
    pub arrived: Connection,
    /// What dialed it, which dials with the same key again.
    pub dialer: Dialer,
    /// The connections that move as the listener sees them.
    pub moves: Arc<Moves>,
    /// Where the listener listens, and its key.
    pub listening: SocketAddr,
    pub studio: PublicKey,
    /// The stream, the dialer's half and the listener's, until a test
    /// takes them ([`Pair::stream`]).
    send: Option<SendStream>,
    recv: Option<RecvStream>,
}

impl Pair {
    /// A connection on `alpn` whose listener tells `told(network.front)`
    /// of its addresses, and whose dialer, on loopback alone, tells none of
    /// its own. Nothing has let it go direct.
    pub async fn new(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>, alpn: &[u8]) -> Pair {
        Pair::taking(told, alpn, Takes::AtOnce).await
    }

    /// As [`Pair::new`], its listener taking the connections that move
    /// as `takes` says.
    pub async fn taking(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>, alpn: &[u8], takes: Takes) -> Pair {
        Pair::build(told, alpn, takes, None, None, Shape::default()).await
    }

    /// As [`Pair::new`] on the client protocol, its dialer telling as its
    /// own addresses what [`Pair::dialer_told`] says, none at first, its
    /// listener taking the connections that move as `takes` says.
    pub async fn dialer_telling(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>, takes: Takes) -> Pair {
        let dialer_told = Told::new();
        dialer_told.are(&[]);
        Pair::build(told, ALPN, takes, None, Some(dialer_told), Shape::default()).await
    }

    /// As [`Pair::new`] on the client protocol, its dialer's networks
    /// unreadable from the start ([`Told::unreadable`]; its file is
    /// [`Pair::dialer_told`]).
    pub async fn dialer_unreadable(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>) -> Pair {
        let dialer_told = Told::new();
        dialer_told.unreadable();
        Pair::build(told, ALPN, Takes::AtOnce, None, Some(dialer_told), Shape::default()).await
    }

    /// As [`Pair::new`], the dialer's side running on `dialing`: a
    /// process of its own, which a test can make exit.
    pub async fn dialing_on(
        told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>,
        alpn: &[u8],
        dialing: tokio::runtime::Handle,
    ) -> Pair {
        Pair::build(told, alpn, Takes::AtOnce, Some(dialing), None, Shape::default()).await
    }

    /// As [`Pair::new`], its listener listing `listed` alone in its
    /// handshakes, as one of another release does.
    pub async fn listing(
        told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>,
        alpn: &[u8],
        listed: &'static [&'static [u8]],
    ) -> Pair {
        Pair::build(told, alpn, Takes::AtOnce, None, None, Shape { idle: None, listed: Some(listed) }).await
    }

    async fn build(
        told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>,
        alpn: &[u8],
        takes: Takes,
        dialing: Option<tokio::runtime::Handle>,
        dialer_told: Option<Told>,
        shape: Shape,
    ) -> Pair {
        yori_proto::timers::use_short();
        let relay = TestRelay::start().await;
        let listening = Timers::default();
        let idle_timeout = shape.idle.unwrap_or(listening.idle_timeout);
        let (mut l, studio) = shaped_listener(Timers { idle_timeout, ..listening }, shape.listed);
        let network = Network::to(l.local_addr()).await;
        let addresses = Told::new();
        addresses.are(&told(network.front));
        l.relay().tells(OwnAddresses::Listed(addresses.0.clone()));
        go_to(&l, relay.at()).await;
        let (through, alpn) = (through(relay.at(), &studio), alpn.to_vec());
        let own = dialer_told.as_ref().map_or_else(on_loopback, |told| OwnAddresses::Listed(told.0.clone()));
        let dialing_side = async move {
            let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(own);
            let dialed = dialer.dial_through("studio", &[], &through, &alpn).await.unwrap();
            let (mut send, _) = dialed.open_stream().await.unwrap();
            send.write_all(b"hello").await.unwrap();
            (dialer, dialed, send)
        };
        let (dialer, dialed, send) = match dialing {
            Some(dialing) => dialing.spawn(dialing_side).await.unwrap(),
            None => dialing_side.await,
        };
        let arrived = accept(&mut l).await;
        let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
        let mut hello = [0u8; 5];
        recv.read_exact(&mut hello).await.unwrap();
        let (at_relay, listening, closer) = (l.relay(), l.local_addr(), l.closer());
        let moves = Arc::new(Moves::default());
        let taking = Taking(tokio::spawn(take(l, takes, moves.clone())));
        let (send, recv) = (Some(send), Some(recv));
        let studio = studio.public();
        let told = addresses;
        let (_taking, send, recv) = (taking, send, recv);
        Pair {
            relay,
            at_relay,
            closer,
            _taking,
            network,
            told,
            dialer_told,
            dialed,
            arrived,
            dialer,
            moves,
            listening,
            studio,
            send,
            recv,
        }
    }

    /// As [`Pair::admitted`], its listener taking the connections that
    /// move as `takes` says.
    pub async fn admitted_taking(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>, takes: Takes) -> Pair {
        let pair = Pair::taking(told, ALPN, takes).await;
        pair.arrived.go_direct();
        pair
    }

    /// `more` connections of the dialer's key, dialed straight to the
    /// listener, which keeps them: what the dialer holds of them.
    pub async fn more_connections(&self, more: usize) -> Vec<Connection> {
        let mut dialed = Vec::new();
        for _ in 0..more {
            let at = [self.listening.to_string()];
            dialed.push(self.dialer.dial("studio", &at, Expect::Key(self.studio), ALPN).await.unwrap());
        }
        dialed
    }

    /// As [`Pair::admitted`], its listener idling a connection out only
    /// once it heard nothing on it for `idle`.
    pub async fn admitted_listener_idling(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>, idle: Duration) -> Pair {
        let pair = Pair::build(told, ALPN, Takes::AtOnce, None, None, Shape { idle: Some(idle), listed: None }).await;
        pair.arrived.go_direct();
        pair
    }

    /// As [`Pair::new`] on the client protocol, which the listener's
    /// daemon has let in: it may go direct.
    pub async fn admitted(told: impl FnOnce(SocketAddr) -> Vec<SocketAddr>) -> Pair {
        let pair = Pair::new(told, yori_net::quic::ALPN).await;
        pair.arrived.go_direct();
        pair
    }

    pub fn both(&self, via: Via) -> bool {
        self.dialed.via() == via && self.arrived.via() == via
    }

    /// `bytes` written at the dialer arrive whole at the listener.
    pub async fn carries(&mut self, bytes: &[u8]) {
        let (send, recv) = (self.send.as_mut().unwrap(), self.recv.as_mut().unwrap());
        send.write_all(bytes).await.unwrap();
        let mut got = vec![0u8; bytes.len()];
        tokio::time::timeout(WAIT, recv.read_exact(&mut got)).await.expect("the bytes never came").unwrap();
        assert!(got == bytes, "what arrived isn't what was sent");
    }

    /// How many packets the relay has passed: counted just after each is
    /// handed on, so a read after a packet arrived waits for it.
    pub async fn relayed_packets(&self) -> u64 {
        self.relay.counts().await.packets
    }

    /// The stream: what the dialer writes, and what the listener reads.
    pub fn stream(&mut self) -> (SendStream, RecvStream) {
        (self.send.take().unwrap(), self.recv.take().unwrap())
    }

    /// The relay stops, telling its machines, until the test starts it
    /// again (`relay.start_again()`).
    pub async fn relay_stops(&mut self) {
        self.relay.stop().await;
    }

    /// The relay stops and starts again where it was: once the listener
    /// is back at it.
    pub async fn relay_restarts(&mut self) {
        self.relay.stop().await;
        let mut listening = self.at_relay.listening();
        tokio::time::timeout(WAIT, listening.wait_for(|at| !*at)).await.expect("still at the relay").unwrap();
        self.relay.start_again().await;
        tokio::time::timeout(WAIT, listening.wait_for(|at| *at)).await.expect("never back at the relay").unwrap();
    }

    /// How many datagrams of the connection's own each end has heard:
    /// what tells addresses.
    pub fn datagrams_heard(&self) -> u64 {
        self.dialed.path().stats().frame_rx.datagram + self.arrived.path().stats().frame_rx.datagram
    }
}

/// The task taking in the connections that move.
pub struct Taking(tokio::task::JoinHandle<()>);

impl Taking {
    /// Take what arrives at `listener` from now on, as its daemon would:
    /// each connection that moves at once, each other one kept open.
    pub fn moves_at(listener: Listener) -> Taking {
        let moves = Arc::new(Moves::default());
        Taking(tokio::spawn(take(listener, Takes::AtOnce, moves)))
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How a pair's listener differs from this build's, if it does.
#[derive(Default)]
struct Shape {
    /// It idles a connection out only once it heard nothing for this long.
    idle: Option<Duration>,
    /// It lists these names alone, as a listener of another release does.
    listed: Option<&'static [&'static [u8]]>,
}

/// A listener on loopback with `timers`, listing `listed` alone if given,
/// telling the relays it goes to of loopback alone; and its key.
fn shaped_listener(timers: Timers, listed: Option<&'static [&'static [u8]]>) -> (Listener, DeviceKey) {
    let Some(listed) = listed else {
        let (l, key, _) = listener(timers);
        return (l, key);
    };
    let key = DeviceKey::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let l = Listener::listing(socket, &key, timers, listed).unwrap();
    l.relay().tells(on_loopback());
    (l, key)
}

/// The connections that move, as the listener sees them: how many have
/// arrived and the protocol major each settled, and of those over, whether
/// each took its place.
#[derive(Default)]
pub struct Moves {
    pub tried: watch::Sender<usize>,
    pub majors: watch::Sender<Vec<Major>>,
    pub settled: watch::Sender<Vec<bool>>,
}

/// How the listener takes the connections that move, as its daemon
/// would (a test's machine lets every key in).
#[derive(Clone, Copy)]
pub enum Takes {
    AtOnce,
    /// After this long: a daemon that is slow to let them in.
    After(Duration),
    /// Never: a daemon that refuses each one's key, as its admission
    /// does (code 1).
    Refusing,
}

/// Take what arrives at `listener`: each connection that moves as
/// `takes` says, each other one kept open.
async fn take(mut listener: Listener, takes: Takes, moves: Arc<Moves>) {
    let mut kept = Vec::new();
    let mut moving = tokio::task::JoinSet::new();
    while let Some(conn) = listener.accept().await {
        let Alpn::Move(major) = conn.alpn() else {
            kept.push(conn);
            continue;
        };
        moves.majors.send_modify(|majors| majors.push(major));
        moves.tried.send_modify(|tried| *tried += 1);
        let moves = moves.clone();
        moving.spawn(async move {
            let moved = match takes {
                Takes::AtOnce => conn.moves_in().await.is_ok(),
                Takes::After(wait) => {
                    tokio::time::sleep(wait).await;
                    conn.moves_in().await.is_ok()
                }
                Takes::Refusing => {
                    conn.refuse("this machine doesn't trust it");
                    false
                }
            };
            moves.settled.send_modify(|settled| settled.push(moved));
        });
    }
}
