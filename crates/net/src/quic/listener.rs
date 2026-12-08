//! A daemon's endpoint, and what closes it from elsewhere.

use super::{Connection, RESTARTING};
use std::net::SocketAddr;
use tokio::sync::mpsc;

/// A daemon's endpoint: what arrives on one UDP socket.
pub struct Listener {
    pub(super) endpoint: quinn::Endpoint,
    pub(super) local: SocketAddr,
    pub(super) arriving: mpsc::Receiver<Connection>,
    pub(super) accepting: tokio::task::JoinHandle<()>,
    pub(super) relay: crate::relay::AtRelay,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.accepting.abort();
        self.endpoint.close(quinn::VarInt::from_u32(0), b"");
        self.relay.leave_once_closed(&self.endpoint);
    }
}

impl Listener {
    /// The address it listens on (the port the OS picked, for port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// The next connection that completed its handshake within the limits:
    /// `None` once the listener is closed.
    pub async fn accept(&mut self) -> Option<Connection> {
        self.arriving.recv().await
    }

    /// Stop listening: every connection it accepted is closed.
    pub fn close(&self) {
        self.endpoint.close(quinn::VarInt::from_u32(0), b"");
        self.relay.leave_once_closed(&self.endpoint);
    }

    /// What closes it from elsewhere and waits for the closes to go out
    /// ([`ListenerCloser::close`]). It holds the endpoint (and its UDP
    /// port) for as long as it is kept.
    pub fn closer(&self) -> ListenerCloser {
        ListenerCloser { endpoint: self.endpoint.clone(), relay: self.relay.clone() }
    }
}

/// Closes a listener and every connection it accepted, waits, briefly,
/// for their other ends to be told, then gives its place at its relay up
/// ([`Listener::closer`]).
#[derive(Clone, Debug)]
pub struct ListenerCloser {
    endpoint: quinn::Endpoint,
    relay: crate::relay::AtRelay,
}

impl ListenerCloser {
    /// Close it and every connection it accepted (dropping a [`Listener`]
    /// does that too), then wait for them to be done with (each close
    /// sent, the first thing a closed connection does), until `deadline`
    /// at most; then give its place at its relay up, within that leave's
    /// bound ([`crate::relay::AtRelay::leave`]). A process that exits or
    /// execs at once after a close alone may send none: every other end
    /// hears nothing until its idle timeout, and the relay keeps its place,
    /// refusing the next daemon's listening while the old one seems alive.
    pub async fn close_by(&self, deadline: tokio::time::Instant) {
        self.close_as(0, deadline).await
    }

    /// [`ListenerCloser::close_by`], telling every connection that this
    /// daemon is restarting ([`Ended::Restarting`](super::Ended::Restarting) there): the next one
    /// listens in a moment.
    pub async fn close_to_restart_by(&self, deadline: tokio::time::Instant) {
        self.close_as(RESTARTING, deadline).await
    }

    async fn close_as(&self, code: u32, deadline: tokio::time::Instant) {
        self.endpoint.close(quinn::VarInt::from_u32(code), b"");
        let _ = tokio::time::timeout_at(deadline, self.endpoint.wait_idle()).await;
        self.relay.leave().await;
    }
}
