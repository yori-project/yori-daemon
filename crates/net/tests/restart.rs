//! A listener that starts again is felt at once: its daemon crashed, or was
//! killed, and came back on the same port with the same key and nothing of the
//! connections it had. The machine at the other end of one, straight or gone
//! direct through a relay, hears a stateless reset from it the moment it next
//! sends, and its connection ends then, never at its quiet time.

use crate::direct_pair::Told;
use crate::network::Network;
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{Meddled, WAIT, on_loopback, until};
use crate::relayed::{go_to, through};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Alpn, Connection, Dialer, Ended, Listener, Timers, Via, not_answering};
use yori_net::relay::OwnAddresses;
use yori_net::tls::Expect;
use yori_relay_client::RelayAt;
use yori_test_relay::TestRelay;

/// How soon the connection must end: before its machine would even count
/// as not answering, where without a reset it ends only at its idle
/// timeout. (The machine's next packet after the network heals may wait
/// out quinn's probe timeout, grown while the network was cut: that, and
/// a busy test machine, is what the margin is for.)
fn at_once() -> Duration {
    not_answering()
}

/// A UDP socket at `address`, as soon as the listener that had it has let
/// go of it.
pub async fn bound_when_free(address: SocketAddr) -> UdpSocket {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match UdpSocket::bind(address) {
            Ok(socket) => return socket,
            Err(e) if tokio::time::Instant::now() >= deadline => panic!("{address} never came free: {e}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

/// `connection` ends at once, told so by the listener there now.
async fn ends_at_once(connection: &Connection) {
    let ended = tokio::time::timeout(at_once(), connection.closed()).await;
    let ended = ended.unwrap_or_else(|_| panic!("still going after {:?}", at_once()));
    assert!(matches!(&ended, Ended::Lost(why) if why.contains("reset")), "{ended:?}");
}

#[tokio::test]
async fn a_connection_dialed_straight_ends_at_once_when_its_listener_starts_again() {
    let key = DeviceKey::generate().unwrap();
    let mut listener =
        Listener::on(UdpSocket::bind("127.0.0.1:0").unwrap(), &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let listening = listener.local_addr();
    let network = Network::to(listening).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback());
    let at = [network.front.to_string()];
    let dialed = dialer.dial("studio", &at, Expect::Key(key.public()), ALPN).await.unwrap();
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let arrived = tokio::time::timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();

    // It goes without a word (the network between them is cut while it
    // does), and everything of it with it, and starts again on its port.
    network.cut();
    drop((recv, arrived, listener));
    let _restarted =
        Listener::on(bound_when_free(listening).await, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    network.heal();
    send.write_all(b"are you there").await.unwrap();
    ends_at_once(&dialed).await;
}

#[tokio::test]
async fn a_connection_gone_direct_ends_at_once_when_its_listener_starts_again() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let listening = socket.local_addr().unwrap();
    let network = Network::to(listening).await;
    let told = Told::new();
    told.are(&[network.front]);
    let process = Process::listening(key.clone(), socket, relay.at(), told.own()).await;

    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    until("the connection goes direct", || dialed.via() == Via::Direct).await;

    network.cut();
    process.gets_killed().await;
    let _restarted =
        Listener::on(bound_when_free(listening).await, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    network.heal();
    send.write_all(b"are you there").await.unwrap();
    ends_at_once(&dialed).await;
}

#[tokio::test]
async fn a_connection_gone_direct_ends_at_once_when_its_listener_starts_again_before_its_old_path_is_closed() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let key = DeviceKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let listening = socket.local_addr().unwrap();
    let network = Network::to(listening).await;
    let told = Told::new();
    told.are(&[network.front]);
    let process = Process::listening(key.clone(), socket, relay.at(), told.own()).await;
    let meddled = Meddled::new(relay.at());
    let meddling = meddled.meddling.clone();

    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(on_loopback());
    let dialed = dialer.dial_through("studio", &[], &through(meddled, &key), ALPN).await.unwrap();
    let (mut send, _) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    // Once the dialer has the listener's addresses, nothing more comes
    // through the relay: the listener's close of the path it moves away
    // from never reaches the dialer, which keeps that one open.
    let mut told = dialed.told_addresses().expect("a connection that tells");
    tokio::time::timeout(WAIT, told.wait_for(|told| !told.is_empty())).await.expect("never told").unwrap();
    meddling.hears.store(false, Ordering::Relaxed);
    until("the connection goes direct", || dialed.via() == Via::Direct).await;

    network.cut();
    process.gets_killed().await;
    let _restarted =
        Listener::on(bound_when_free(listening).await, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    network.heal();
    send.write_all(b"are you there").await.unwrap();
    ends_at_once(&dialed).await;
}

/// A listener in a process of its own: a thread with a runtime of its
/// own, which holds the listener and everything it takes, lets every
/// connection go direct and every move in, and ends, as a process that is
/// killed does, without a word.
struct Process {
    kill: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

impl Process {
    /// A listener with `key` on `socket`, at `relay` and telling `own` as
    /// its addresses, once it listens there.
    async fn listening(key: DeviceKey, socket: UdpSocket, relay: RelayAt, own: OwnAddresses) -> Process {
        let (kill, killed) = tokio::sync::oneshot::channel();
        let (ready, at_relay) = tokio::sync::oneshot::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let mut listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None).unwrap();
                listener.relay().tells(own);
                go_to(&listener, relay).await;
                ready.send(()).unwrap();
                let _taking = tokio::spawn(async move {
                    let mut kept = Vec::new();
                    while let Some(conn) = listener.accept().await {
                        match conn.alpn() {
                            Alpn::Move(_) => drop(tokio::spawn(async move { conn.moves_in().await })),
                            _ => {
                                conn.go_direct();
                                kept.push(tokio::spawn(read_all(conn)));
                            }
                        }
                    }
                });
                let _ = killed.await;
            });
            // Its tasks, the listener's endpoint among them, go with the
            // runtime, never driven again: nothing more is sent.
            drop(runtime);
        });
        tokio::time::timeout(WAIT, at_relay).await.expect("never at the relay").unwrap();
        Process { kill, thread }
    }

    /// It is killed: once this returns, nothing of it is left.
    async fn gets_killed(self) {
        let _ = self.kill.send(());
        tokio::task::spawn_blocking(move || self.thread.join().unwrap()).await.unwrap();
    }
}

/// Read what `conn`'s stream brings, for as long as it lasts.
async fn read_all(conn: Connection) {
    let Ok((_send, mut recv)) = conn.accept_stream(WAIT).await else { return };
    let mut buf = [0u8; 4096];
    while recv.read(&mut buf).await.is_ok_and(|read| read > 0) {}
}
