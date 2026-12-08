//! The listener's socket with a UDP socket and a relay that hear what a
//! test says they hear.

mod closing;
mod dials;

use super::*;
use crate::relay::direct::OwnAddresses;
use crate::relay::direct::paths::Making;
use crate::relay::{Events, NotDialed, Over};
use futures_util::future::BoxFuture;
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::task::Wake;
use std::time::Duration;

/// A UDP socket that hears what a test says it hears, and keeps what
/// is sent on it.
#[derive(Debug, Default)]
struct Scripted {
    hears: Mutex<VecDeque<(SocketAddr, &'static [u8])>>,
    sent: Mutex<Vec<(SocketAddr, Vec<u8>)>>,
}

impl AsyncUdpSocket for Scripted {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        unimplemented!("nothing here waits to send")
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.sent.lock().unwrap().push((transmit.destination, transmit.contents.to_vec()));
        Ok(())
    }

    fn poll_recv(
        &self,
        _: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut hears = self.hears.lock().unwrap();
        let mut given = 0;
        while given < bufs.len() {
            let Some((from, bytes)) = hears.pop_front() else { break };
            let datagram = Datagram { from, bytes: Bytes::from_static(bytes), ecn: None };
            given += usize::from(inbox::give(&datagram, &mut bufs[given], &mut meta[given]));
        }
        if given == 0 { Poll::Pending } else { Poll::Ready(Ok(given)) }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok("192.0.2.1:4710".parse().unwrap())
    }
}

/// How long a dial may be quiet in these tests: longer than any lasts.
const NEVER_QUIET: Quiet = Quiet { unheard: Duration::from_secs(3600), heard: Duration::from_secs(3600) };

/// A listener's socket, the socket beside it, and what it logged.
struct Listening {
    socket: Arc<ListenSocket>,
    beside: Arc<Beside>,
    lines: Arc<Mutex<Vec<String>>>,
}

/// A listener's socket over `udp`.
fn listener_on(udp: &Arc<Scripted>) -> Listening {
    listener_with(udp, NEVER_QUIET)
}

fn listener_with(udp: &Arc<Scripted>, quiet: Quiet) -> Listening {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let log = lines.clone();
    let said = Arc::new(Said::new(Arc::new(move |line| log.lock().unwrap().push(line))));
    let local = udp.local_addr().unwrap();
    let paths = Arc::new(Paths::new(Making {
        own: OwnAddresses::Found,
        quiet: Duration::from_secs(3),
        local,
        log: None,
        networks: None,
    }));
    let (socket, beside) = ListenSocket::new(udp.clone(), said, quiet, paths);
    Listening { socket, beside, lines }
}

/// What `socket` gives its endpoint now: each datagram and where
/// from.
fn heard(socket: &dyn AsyncUdpSocket) -> Vec<(SocketAddr, Vec<u8>)> {
    heard_in(socket, 8)
}

/// [`heard`], by an endpoint with room for `room` datagrams at a time.
fn heard_in(socket: &dyn AsyncUdpSocket, room: usize) -> Vec<(SocketAddr, Vec<u8>)> {
    let mut storage = vec![[0u8; 16]; room];
    let mut bufs: Vec<IoSliceMut<'_>> = storage.iter_mut().map(|b| IoSliceMut::new(b)).collect();
    let mut meta = vec![RecvMeta::default(); room];
    match socket.poll_recv(&mut Context::from_waker(Waker::noop()), &mut bufs, &mut meta) {
        Poll::Ready(Ok(n)) => (0..n).map(|i| (meta[i].addr, bufs[i][..meta[i].len].to_vec())).collect(),
        Poll::Ready(Err(e)) => panic!("{e}"),
        Poll::Pending => Vec::new(),
    }
}

fn transmit(to: SocketAddr, contents: &[u8]) -> Transmit<'_> {
    Transmit { destination: to, ecn: None, contents, segment_size: None, src_ip: None }
}

#[tokio::test]
async fn what_the_udp_socket_hears_goes_to_the_endpoint_it_is_for() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, beside, .. } = listener_on(&udp);
    let address = |a: &str| a.parse::<SocketAddr>().unwrap();
    let (machine, other, relay) =
        (address("198.51.100.1:5000"), address("198.51.100.2:5000"), address("203.0.113.1:443"));
    // The endpoint beside the listener's has sent to the relay.
    beside.try_send(&transmit(relay, b"to the relay")).unwrap();
    udp.hears.lock().unwrap().extend([
        (relay, &b"relay one"[..]),
        (machine, b"direct one"),
        (address("240.0.0.5:1"), b"claims a stable address"),
        (relay, b"relay two"),
        (other, b"direct two"),
    ]);

    // The listener's endpoint gets the direct ones, in order.
    assert_eq!(heard(&*socket), [(machine, b"direct one".to_vec()), (other, b"direct two".to_vec())]);
    // The one beside it gets the relay's. Nobody gets the third.
    assert_eq!(heard(&*beside), [(relay, b"relay one".to_vec()), (relay, b"relay two".to_vec())]);
    assert!(heard(&*socket).is_empty() && heard(&*beside).is_empty());
}

#[test]
fn a_packet_for_a_stable_address_never_goes_out_on_the_udp_socket() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    let machine: SocketAddr = "198.51.100.1:5000".parse().unwrap();
    socket.try_send(&transmit("240.0.0.5:1".parse().unwrap(), b"relayed")).unwrap();
    socket.try_send(&transmit("[::ffff:240.0.0.5]:1".parse().unwrap(), b"relayed")).unwrap();
    socket.try_send(&transmit(machine, b"direct")).unwrap();
    assert_eq!(*udp.sent.lock().unwrap(), [(machine, b"direct".to_vec())]);
}

/// A connection to a relay that brings what a test says, and keeps what
/// is sent on it.
#[derive(Default)]
struct ScriptedLink {
    sent: Mutex<Vec<(DialId, Vec<u8>)>>,
    sent_in_order: Mutex<Vec<(DialId, Vec<u8>)>>,
    hung_up: Mutex<Vec<DialId>>,
}

/// `socket` listening at a relay that brings `events`: the connection
/// to it.
fn listening_at(socket: &ListenSocket, events: impl IntoIterator<Item = Event>) -> Arc<ScriptedLink> {
    let link = Arc::new(ScriptedLink::default());
    let events = Box::new(ScriptedEvents(events.into_iter().collect()));
    assert!(socket.listens_at(Reached { link: link.clone(), events }, socket.stays_away()).is_ok());
    link
}

impl Link for ScriptedLink {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn dial(&self, _: crate::PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        Box::pin(async { Err(NotDialed::Failed("a listener dials nothing".into())) })
    }

    fn send(&self, dial: DialId, packet: &[u8]) -> bool {
        self.sent.lock().unwrap().push((dial, packet.to_vec()));
        true
    }

    fn send_in_order(&self, dial: DialId, packet: &[u8]) -> bool {
        self.sent_in_order.lock().unwrap().push((dial, packet.to_vec()));
        true
    }

    fn hang_up(&self, dial: DialId) {
        self.hung_up.lock().unwrap().push(dial);
    }

    fn cut_from(&self, _: SocketAddr) -> bool {
        false
    }

    fn public_address(&self) -> Option<SocketAddr> {
        Some("203.0.113.9:4710".parse().unwrap())
    }

    fn over(&self) -> Over {
        Over::Udp
    }

    fn local_address(&self) -> Option<SocketAddr> {
        None
    }

    fn kept_until(&self) -> tokio::time::Instant {
        tokio::time::Instant::now() + std::time::Duration::from_secs(90)
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        None
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), crate::relay::TakeOver>> {
        Box::pin(async { Err(crate::relay::TakeOver::Unreached("a script reaches nothing again".into())) })
    }

    fn take_over_from<'a>(
        &'a self,
        _: &'a crate::relay::Outgoing,
    ) -> BoxFuture<'a, Result<(), crate::relay::TakeOver>> {
        self.take_over()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct ScriptedEvents(VecDeque<Event>);

impl Events for ScriptedEvents {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<Event>> {
        match self.0.pop_front() {
            Some(event) => Poll::Ready(Some(event)),
            None => Poll::Pending,
        }
    }
}

struct Woken(AtomicUsize);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn an_endpoint_waiting_on_the_udp_socket_is_woken_for_a_relay_it_now_listens_at() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    let woken = Arc::new(Woken(AtomicUsize::new(0)));
    let waker = Waker::from(woken.clone());
    let mut storage = [[0u8; 16]; 2];
    let mut bufs: Vec<IoSliceMut<'_>> = storage.iter_mut().map(|b| IoSliceMut::new(b)).collect();
    let mut meta = [RecvMeta::default(); 2];
    // Nothing on the UDP socket, and no relay: the endpoint waits.
    assert!(socket.poll_recv(&mut Context::from_waker(&waker), &mut bufs, &mut meta).is_pending());
    assert_eq!(woken.0.load(Ordering::Relaxed), 0);

    // A relay, with a dial and a packet on it already: the UDP socket
    // still hears nothing, and the endpoint must look again.
    let reported: SocketAddr = "198.51.100.7:4000".parse().unwrap();
    let events = [
        Event::Arrived { dial: DialId(3), address: reported },
        Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"relayed") },
    ];
    let link = Arc::new(ScriptedLink::default());
    let since = socket.stays_away();
    let reached = || Reached { link: link.clone(), events: Box::new(ScriptedEvents(events.clone().into())) };
    assert!(socket.listens_at(reached(), since).is_ok());
    assert_eq!(woken.0.load(Ordering::Relaxed), 1);

    // It hears the packet from a stable address, which is the dial's:
    // counted by where the relay said the dialer is, answered on it.
    let [(stable, packet)] = heard(&*socket).try_into().unwrap();
    assert_eq!(packet, b"relayed");
    assert!(is_stable(stable));
    assert_eq!(socket.arrival(stable), Some(Arrival { dial: DialId(3), reported }));
    socket.try_send(&transmit(stable, b"back")).unwrap();
    assert_eq!(*link.sent.lock().unwrap(), [(DialId(3), b"back".to_vec())]);
    assert!(udp.sent.lock().unwrap().is_empty());

    // Told to leave, it takes no connection made before it was told.
    drop(socket.leaves());
    assert!(!*socket.listening().borrow() && socket.arrival(stable).is_none());
    assert!(socket.listens_at(reached(), since).is_err());
    assert!(!*socket.listening().borrow());
}

#[test]
fn what_a_listener_sends_through_the_relay_it_is_leaving_goes_in_order() {
    let Listening { socket, .. } = listener_on(&Arc::new(Scripted::default()));
    let reported: SocketAddr = "198.51.100.7:4000".parse().unwrap();
    let events = [
        Event::Arrived { dial: DialId(3), address: reported },
        Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"in") },
    ];
    let link = listening_at(&socket, events);
    let [(stable, _)] = heard(&*socket).try_into().unwrap();
    socket.try_send(&transmit(stable, b"while it listens")).unwrap();
    socket.is_leaving();
    socket.try_send(&transmit(stable, b"its close")).unwrap();
    assert_eq!(*link.sent.lock().unwrap(), [(DialId(3), b"while it listens".to_vec())]);
    assert_eq!(*link.sent_in_order.lock().unwrap(), [(DialId(3), b"its close".to_vec())]);
}

#[tokio::test]
async fn a_listener_leaving_its_relay_while_a_session_through_it_sends_reads_what_comes_until_it_has_left() {
    let udp = Arc::new(Scripted::default());
    let Listening { socket, .. } = listener_on(&udp);
    // A relay whose connection hears its machine leave only once what the
    // session sent meanwhile has been read, as a real one's reader, held
    // up by a full queue, does.
    let busy = Arc::new(Busy::default());
    let reached = Reached { link: Arc::new(BusyLink(busy.clone())), events: Box::new(BusyEvents(busy.clone())) };
    assert!(socket.listens_at(reached, socket.stays_away()).is_ok());

    let leaving = socket.leaves().expect("it was at its relay").leave();
    tokio::time::timeout(Duration::from_secs(10), leaving).await.expect("it never left");
    assert!(busy.left.load(Ordering::Relaxed), "it stopped before the relay heard it leave");
}

/// A session through the relay that sends without end, and the relay's
/// connection that leaves only once a queue's worth of it is read.
#[derive(Default)]
struct Busy {
    read: AtomicUsize,
    left: AtomicBool,
}

/// What a connection's reader holds before it can read anything more.
const QUEUED: usize = 1024;

struct BusyLink(Arc<Busy>);
struct BusyEvents(Arc<Busy>);

impl Events for BusyEvents {
    /// A packet each time, and now and then a turn for others, as a
    /// channel gives under tokio's budget.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        if self.0.left.load(Ordering::Relaxed) {
            return Poll::Ready(None);
        }
        if self.0.read.fetch_add(1, Ordering::Relaxed) % 64 == 63 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(Some(Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"more") }))
    }
}

impl Link for BusyLink {
    fn listen(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn dial(&self, _: crate::PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>> {
        Box::pin(async { Err(NotDialed::Failed("a listener dials nothing".into())) })
    }

    fn send(&self, _: DialId, _: &[u8]) -> bool {
        true
    }

    fn send_in_order(&self, _: DialId, _: &[u8]) -> bool {
        true
    }

    fn hang_up(&self, _: DialId) {}

    fn cut_from(&self, _: SocketAddr) -> bool {
        false
    }

    fn public_address(&self) -> Option<SocketAddr> {
        Some("203.0.113.9:4710".parse().unwrap())
    }

    fn over(&self) -> Over {
        Over::Udp
    }

    fn local_address(&self) -> Option<SocketAddr> {
        None
    }

    fn kept_until(&self) -> tokio::time::Instant {
        tokio::time::Instant::now() + std::time::Duration::from_secs(90)
    }

    fn relay_address(&self) -> Option<SocketAddr> {
        None
    }

    fn take_over(&self) -> BoxFuture<'_, Result<(), crate::relay::TakeOver>> {
        Box::pin(async { Err(crate::relay::TakeOver::Unreached("a script reaches nothing again".into())) })
    }

    fn take_over_from<'a>(
        &'a self,
        _: &'a crate::relay::Outgoing,
    ) -> BoxFuture<'a, Result<(), crate::relay::TakeOver>> {
        self.take_over()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            while self.0.read.load(Ordering::Relaxed) < QUEUED {
                tokio::task::yield_now().await;
            }
            self.0.left.store(true, Ordering::Relaxed);
        })
    }
}
