//! The connections that came through the relay, kept to be closed before
//! the listener leaves it: never asked anything of quinn while the
//! socket's own lock on them is held, as quinn's driver holds a
//! connection's lock while it sends through the relay, which takes that
//! lock of the socket's.

use super::*;
use crate::key::DeviceKey;
use crate::tls::{self, Expect};
use std::sync::mpsc;

/// How long a test waits for what it started before it fails.
const DEADLINE: Duration = Duration::from_secs(10);

/// How long a stopped send waits, once let go, before it goes on to the
/// listener's socket: long enough for the other side to have taken
/// whatever lock it takes first.
const LET_THE_OTHER_GO_FIRST: Duration = Duration::from_millis(200);

#[test]
fn a_connection_sending_through_the_relay_as_it_is_kept_to_be_closed_stops_neither() {
    stops_neither(|_, listener, conn| {
        listener.arrived_through_the_relay(conn);
    });
}

#[test]
fn a_connection_sending_through_the_relay_as_it_is_closed_for_a_leave_stops_neither() {
    stops_neither(|runtime, listener, _| {
        runtime.block_on(listener.close_relayed(0, Duration::from_millis(100)));
    });
}

/// A connection that came through the relay, kept to be closed before
/// the listener leaves it: its driver stops in the middle of a send
/// through the listener's socket, holding the connection's lock as it
/// does; `then` runs on another thread meanwhile, given the connection;
/// and all of it must be over within [`DEADLINE`]. Each step that can wait
/// on a lock runs off the test's thread, so one that never returns fails
/// the test rather than hanging it.
fn stops_neither(then: impl FnOnce(&tokio::runtime::Handle, &ListenSocket, &quinn::Connection) + Send + 'static) {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let (listener, sending, conn) = runtime.block_on(connected());
    let (done, over) = mpsc::channel();
    let handle = runtime.handle().clone();
    std::thread::spawn(move || {
        let _kept = listener.arrived_through_the_relay(&conn);
        let (held, go) = sending.stop_the_next_send();
        let writing = handle.spawn(write_once(conn.clone()));
        held.recv_timeout(DEADLINE).expect("the connection sent nothing");
        let then_on = std::thread::spawn({
            let (handle, listener, conn) = (handle.clone(), listener.clone(), conn.clone());
            move || then(&handle, &listener, &conn)
        });
        go.send(()).unwrap();
        then_on.join().unwrap();
        handle.block_on(writing).unwrap();
        done.send(()).unwrap();
    });
    let both = over.recv_timeout(DEADLINE).is_ok();
    // Threads stuck on each other's locks are left behind, not waited for.
    runtime.shutdown_timeout(Duration::from_millis(100));
    assert!(both, "the connection's send and the listener's socket waited on each other");
}

/// A listener's socket with a dial through its relay, and a connection
/// whose packets go through that socket to the dial's stable address as
/// well as to the other end: the socket that does that, and the
/// connection.
async fn connected() -> (Arc<ListenSocket>, Arc<Sending>, quinn::Connection) {
    let Listening { socket, .. } = listener_on(&Arc::new(Scripted::default()));
    let reported: SocketAddr = "198.51.100.7:4000".parse().unwrap();
    let dial = DialId(3);
    let events =
        [Event::Arrived { dial, address: reported }, Event::Packet { dial, packet: Bytes::from_static(b"in") }];
    listening_at(&socket, events);
    let [(stable, _)] = heard(&*socket).try_into().unwrap();
    let (server_key, client_key) = (DeviceKey::generate().unwrap(), DeviceKey::generate().unwrap());
    let server = server_endpoint(&server_key);
    let runtime = quinn::default_runtime().unwrap();
    let udp = runtime.wrap_udp_socket(std::net::UdpSocket::bind("127.0.0.1:0").unwrap()).unwrap();
    let sending = Arc::new(Sending { udp, listener: socket.clone(), stable, stop: Mutex::default() });
    let client =
        quinn::Endpoint::new_with_abstract_socket(quinn::EndpointConfig::default(), None, sending.clone(), runtime)
            .unwrap();
    let (tls, _) = tls::client(&client_key, Expect::Any, &[b"test"]).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let to = server.local_addr().unwrap();
    let connecting = client.connect_with(quinn::ClientConfig::new(Arc::new(crypto)), to, tls::SERVER_NAME).unwrap();
    let (conn, accepted) = tokio::join!(connecting, async { server.accept().await.unwrap().await });
    let (conn, accepted) = (conn.unwrap(), accepted.unwrap());
    // Both ends kept for as long as the process runs.
    std::mem::forget((client, server, accepted));
    (socket, sending, conn)
}

fn server_endpoint(key: &DeviceKey) -> quinn::Endpoint {
    let tls = tls::server(key, &[b"test"]).unwrap();
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    quinn::Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap()
}

/// Something the connection must send, if it is still open.
async fn write_once(conn: quinn::Connection) {
    if let Ok(mut send) = conn.open_uni().await {
        let _ = send.write_all(b"typed").await;
    }
}

/// A connection's UDP socket that also gives each packet to a listener's
/// socket, for the stable address of a dial through its relay, as quinn
/// gives what a connection through the relay sends: with the
/// connection's lock held.
#[derive(Debug)]
struct Sending {
    udp: Arc<dyn AsyncUdpSocket>,
    listener: Arc<ListenSocket>,
    stable: SocketAddr,
    stop: Mutex<Option<Stop>>,
}

/// The next send stops: it says so on `held`, and goes on once told on
/// `go`.
#[derive(Debug)]
struct Stop {
    held: mpsc::Sender<()>,
    go: mpsc::Receiver<()>,
}

impl Sending {
    /// The next send stops in the middle: what says it has, and what lets
    /// it go on.
    fn stop_the_next_send(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let ((held, is_held), (let_go, go)) = (mpsc::channel(), mpsc::channel());
        *self.stop.lock().unwrap() = Some(Stop { held, go });
        (is_held, let_go)
    }
}

impl AsyncUdpSocket for Sending {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        let stop = self.stop.lock().unwrap().take();
        if let Some(Stop { held, go }) = stop {
            held.send(()).unwrap();
            go.recv().unwrap();
            std::thread::sleep(LET_THE_OTHER_GO_FIRST);
        }
        self.listener.try_send(&Transmit { destination: self.stable, ..*transmit })?;
        self.udp.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.udp.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.udp.local_addr()
    }
}
