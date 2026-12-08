//! A machine on the test network whose addresses come and go: what a machine's
//! socket is when its network changes under it, without root.
//!
//! Each of the host's addresses is a name of its own (one of
//! 192.0.2.0/24, which no network routes) for a real socket on loopback
//! at a port the OS picks: the other machines reach the host there, and
//! see it there. A [`HostSocket`] is one socket of the host's, bound to
//! every address it has, as a socket bound to every address is
//! ([`Host::socket`]), or to one of them ([`Host::socket_on`], as a
//! dialer's place binds each of its sockets). What it hears says which of
//! its addresses it came to (`dst_ip`), and what it sends goes from the
//! address it names (`src_ip`), or from its own address, or from the
//! host's newest one, where the kernel would pick. Once an address is gone
//! nothing arrives for it, and a send from it fails as the kernel's does
//! (`ENETUNREACH`). An address may go deaf ([`Host::deafens`]): from a
//! moment a test names, nothing more arrives for it, as on a network
//! whose way back has broken. Every datagram that leaves is recorded: from which
//! address, to where, and its first bytes, so a test sees on the wire
//! what a connection and its probes give away.

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

/// One datagram that left the host.
#[derive(Clone, Debug)]
pub struct Sent {
    pub at: Instant,
    /// Which of the host's addresses it left from.
    pub from: IpAddr,
    /// The port of the socket it left from ([`HostSocket::port`]).
    pub port: u16,
    pub to: SocketAddr,
    pub bytes: Vec<u8>,
}

impl Sent {
    pub fn is_probe(&self) -> bool {
        self.probe_id().is_some()
    }

    pub fn is_pong(&self) -> bool {
        crate::wire::is_pong(&self.bytes)
    }

    pub fn probe_id(&self) -> Option<[u8; 8]> {
        crate::wire::probe_id(&self.bytes)
    }

    pub fn short_header_id(&self, len: usize) -> Option<Vec<u8>> {
        crate::wire::short_header_id(&self.bytes, len)
    }
}

/// A machine whose addresses come and go.
#[derive(Clone, Default)]
pub struct Host {
    shared: Arc<Shared>,
}

/// Whether an address doesn't hear a datagram, from where it came, asked
/// as each datagram for it arrives.
type Deaf = Arc<dyn Fn(SocketAddr, &[u8]) -> bool + Send + Sync>;

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// The addresses that go deaf, and when.
    deaf: Mutex<Vec<(IpAddr, Deaf)>>,
    sent: Mutex<Vec<Sent>>,
    /// Sends refused for an address the host no longer has.
    refused: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct State {
    /// The addresses it has, oldest first.
    addresses: Vec<IpAddr>,
    sockets: Vec<Weak<HostSocket>>,
}

/// The `n`th address a host may have: 192.0.2.`n`.
pub fn address(n: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(192, 0, 2, n))
}

impl Host {
    /// A host with the address `first`.
    pub fn with(first: IpAddr) -> Host {
        let host = Host::default();
        host.adds(first);
        host
    }

    /// A socket of the host's, at every address it has.
    pub fn socket(&self) -> Arc<HostSocket> {
        let mut state = self.shared.state.lock().unwrap();
        let ways = state.addresses.iter().map(|ip| Way::bind(*ip)).collect();
        let socket = self.socket_with(ways, None);
        state.sockets.push(Arc::downgrade(&socket));
        socket
    }

    /// A socket of the host's bound to `ip` alone: refused, as the kernel
    /// refuses it, while the host doesn't have it.
    pub fn socket_on(&self, ip: IpAddr) -> io::Result<Arc<HostSocket>> {
        let mut state = self.shared.state.lock().unwrap();
        if !state.addresses.contains(&ip) {
            return Err(io::Error::from_raw_os_error(libc::EADDRNOTAVAIL));
        }
        let socket = self.socket_with(vec![Way::bind(ip)], Some(ip));
        state.sockets.push(Arc::downgrade(&socket));
        Ok(socket)
    }

    fn socket_with(&self, ways: Vec<Way>, bound: Option<IpAddr>) -> Arc<HostSocket> {
        let port = PORTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ways = Mutex::new(ways);
        Arc::new(HostSocket { host: self.shared.clone(), port, bound, ways, reader: Mutex::new(None) })
    }

    /// The host has `ip` too, from now on, and sends from it where it
    /// names no address.
    pub fn adds(&self, ip: IpAddr) {
        let mut state = self.shared.state.lock().unwrap();
        state.addresses.push(ip);
        state.sockets.retain(|socket| socket.strong_count() > 0);
        for socket in state.sockets.iter().filter_map(Weak::upgrade).filter(|socket| socket.bound.is_none()) {
            socket.ways.lock().unwrap().push(Way::bind(ip));
            socket.wake();
        }
    }

    /// The host no longer has `ip`: nothing arrives for it, and nothing
    /// is sent from it.
    pub fn removes(&self, ip: IpAddr) {
        let mut state = self.shared.state.lock().unwrap();
        state.addresses.retain(|had| *had != ip);
        for socket in state.sockets.iter().filter_map(Weak::upgrade) {
            socket.ways.lock().unwrap().retain(|way| way.ip != ip);
        }
    }

    /// From the moment `deaf` holds, nothing more arrives at `ip`: what
    /// comes for it is lost. `deaf` is asked as each datagram arrives, so
    /// nothing sent after it held is ever heard.
    pub fn deafens(&self, ip: IpAddr, deaf: impl Fn() -> bool + Send + Sync + 'static) {
        self.shared.deaf.lock().unwrap().push((ip, Arc::new(move |_, _| deaf())));
    }

    /// Nothing from `sender` arrives at `ip` while `deaf` holds: as on a
    /// network that never reaches it.
    pub fn deafens_to(&self, ip: IpAddr, sender: SocketAddr, deaf: impl Fn() -> bool + Send + Sync + 'static) {
        self.shared
            .deaf
            .lock()
            .unwrap()
            .push((ip, Arc::new(move |from: SocketAddr, _: &[u8]| from == sender && deaf())));
    }

    /// Every datagram that has left it so far.
    pub fn sent(&self) -> Vec<Sent> {
        self.shared.sent.lock().unwrap().clone()
    }

    /// How many sends were refused so far, from an address it no longer
    /// had.
    pub fn refused(&self) -> u64 {
        self.shared.refused.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Shared {
    /// Whether `ip` doesn't hear `bytes` from `from` now.
    fn is_deaf(&self, ip: IpAddr, from: SocketAddr, bytes: &[u8]) -> bool {
        let deaf = self
            .deaf
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| *at == ip)
            .map(|(_, deaf)| deaf.clone())
            .collect::<Vec<_>>();
        deaf.iter().any(|deaf| deaf(from, bytes))
    }
}

/// One of a socket's addresses: its name on the test network, and the
/// real socket behind it.
struct Way {
    ip: IpAddr,
    socket: tokio::net::UdpSocket,
}

impl Way {
    fn bind(ip: IpAddr) -> Way {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        Way { ip, socket: tokio::net::UdpSocket::from_std(socket).unwrap() }
    }
}

/// The next socket's port.
static PORTS: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(40000);

pub struct HostSocket {
    host: Arc<Shared>,
    /// Its port on the test network: one for all its addresses, as a real
    /// socket bound to every address has one, which a network sees.
    port: u16,
    /// The one address it is bound to, if it is bound to one.
    bound: Option<IpAddr>,
    ways: Mutex<Vec<Way>>,
    /// The endpoint's task as it last waited: woken when an address comes.
    reader: Mutex<Option<Waker>>,
}

impl std::fmt::Debug for HostSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HostSocket({:?})", self.reached_at())
    }
}

impl HostSocket {
    /// Its port on the test network ([`Sent::port`]).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Where the other machines reach this socket now, at each of its
    /// addresses, newest last.
    pub fn reached_at(&self) -> Vec<SocketAddr> {
        self.ways.lock().unwrap().iter().map(|way| way.socket.local_addr().unwrap()).collect()
    }

    fn wake(&self) {
        if let Some(reader) = self.reader.lock().unwrap().take() {
            reader.wake();
        }
    }

    /// Send `transmit` from the address it names, or from the newest
    /// where it names none, as the kernel would.
    fn send_from(&self, transmit: &Transmit) -> io::Result<()> {
        let ways = self.ways.lock().unwrap();
        let way = match transmit.src_ip {
            Some(from) => ways.iter().find(|way| way.ip == from),
            None => ways.last(),
        };
        let Some(way) = way else {
            self.host.refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Err(io::Error::from_raw_os_error(libc::ENETUNREACH));
        };
        let size = transmit.segment_size.unwrap_or(transmit.contents.len()).max(1);
        for datagram in transmit.contents.chunks(size) {
            if way.socket.try_send_to(datagram, transmit.destination).is_ok() {
                let (from, port, to) = (way.ip, self.port, transmit.destination);
                let sent = Sent { at: Instant::now(), from, port, to, bytes: datagram.to_vec() };
                self.host.sent.lock().unwrap().push(sent);
            }
        }
        Ok(())
    }
}

/// Always ready: a send that would block is dropped instead, as a full
/// network drops it.
#[derive(Debug)]
struct Ready;

impl UdpPoller for Ready {
    fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for HostSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Ready)
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        // quinn-udp's own sockets log every failed send but one that would
        // block, and say it went: so does this.
        let _ = self.send_from(transmit);
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        *self.reader.lock().unwrap() = Some(cx.waker().clone());
        let ways = self.ways.lock().unwrap();
        for way in ways.iter() {
            loop {
                let mut buf = tokio::io::ReadBuf::new(&mut bufs[0][..]);
                let Poll::Ready(Ok(from)) = way.socket.poll_recv_from(cx, &mut buf) else { break };
                if self.host.is_deaf(way.ip, from, buf.filled()) {
                    continue;
                }
                let len = buf.filled().len();
                meta[0] = RecvMeta { addr: from, len, stride: len, ecn: None, dst_ip: Some(way.ip) };
                return Poll::Ready(Ok(1));
            }
        }
        Poll::Pending
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::new(self.bound.unwrap_or(IpAddr::from([0, 0, 0, 0])), self.port))
    }
}
