//! A link's front for one end: the loopback address the other end sends to,
//! with the socket that keeps it and the silent sockets a cut path uses.

use super::{LOOPBACK_V4, bind, bind_std, loopback};
use anyhow::Result;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tokio::sync::Notify;

/// Where the other end reaches one end of a link.
pub(super) struct Front {
    /// Its address, the same for as long as the link lasts.
    pub(super) at: SocketAddr,
    /// Its socket; none while it is closed (its end said "port
    /// unreachable").
    pub(super) socket: Mutex<Option<Arc<UdpSocket>>>,
    /// Keeps `at` this link's while the front is closed, and takes no
    /// datagram itself; what is still on its way to this address's
    /// senders goes out of it then (Linux; none elsewhere, where a front
    /// never closes).
    pub(super) held: Mutex<Option<Arc<UdpSocket>>>,
    /// Wakes the front's task: a refusal from its end has fallen due.
    pub(super) refused: Notify,
    /// Wakes the front's task while it is closed: it was opened again.
    pub(super) opened: Notify,
    /// While it is closed: sockets that take, unread, what the senders
    /// whose paths died send to `at`, so the OS doesn't refuse them.
    pub(super) silent: Mutex<HashMap<SocketAddr, std::net::UdpSocket>>,
}

impl Front {
    /// A front at a loopback port the OS picks, never below
    /// [`LOWEST_PORT`]. Needs a tokio runtime.
    pub(super) fn make() -> Result<Front> {
        // Elsewhere a front never refuses, so nothing has to keep its
        // address: one plain socket.
        if !cfg!(target_os = "linux") {
            let socket = bind(LOOPBACK_V4)?;
            let at = socket.local_addr()?;
            return Ok(Front {
                at,
                socket: Mutex::new(Some(Arc::new(socket))),
                held: Mutex::new(None),
                refused: Notify::new(),
                opened: Notify::new(),
                silent: Mutex::new(HashMap::new()),
            });
        }
        // The socket that keeps the address first, bound like any other
        // so the OS gives it a port nothing else has. Connected to itself,
        // it takes datagrams from nobody else: with only it there, the OS
        // answers each one "port unreachable". It lets the front's own
        // socket share the address from now on.
        let held = bind_std(LOOPBACK_V4)?;
        let at = held.local_addr()?;
        socket2::SockRef::from(&held).set_reuse_address(true)?;
        held.connect(at)?;
        let socket = Front::open(at)?;
        Ok(Front {
            at,
            socket: Mutex::new(Some(Arc::new(socket))),
            held: Mutex::new(Some(Arc::new(UdpSocket::from_std(held)?))),
            refused: Notify::new(),
            opened: Notify::new(),
            silent: Mutex::new(HashMap::new()),
        })
    }

    /// The front's own socket at `at`, beside the one that keeps it.
    pub(super) fn open(at: SocketAddr) -> Result<UdpSocket> {
        loopback(at)?;
        let socket = socket2::Socket::new(socket2::Domain::for_address(at), socket2::Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.bind(&at.into())?;
        socket.set_nonblocking(true)?;
        Ok(UdpSocket::from_std(socket.into())?)
    }

    /// Its socket now, unless it is closed.
    pub(super) fn socket(&self) -> Option<Arc<UdpSocket>> {
        self.socket.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// A socket at its address to send from: its own, or while it is
    /// closed the one that keeps the address.
    pub(super) fn sender(&self) -> Option<Arc<UdpSocket>> {
        self.socket().or_else(|| self.held.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// A socket at `at` that takes what `sender` sends there, unread, so
    /// the OS doesn't answer it "port unreachable" while the front is
    /// closed.
    pub(super) fn silent_for(&self, sender: SocketAddr) -> Result<std::net::UdpSocket> {
        loopback(sender)?;
        let socket = socket2::Socket::new(socket2::Domain::for_address(self.at), socket2::Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.bind(&self.at.into())?;
        socket.connect(&sender.into())?;
        Ok(socket.into())
    }
}
