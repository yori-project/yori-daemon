//! What a connection to a relay brings its holder, in the order it came.

use bytes::Bytes;
use std::net::SocketAddr;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

use yori_relay_protocol::frame::DialId;

/// What a connection to a relay brings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A packet from the other end of `dial`.
    Packet { dial: DialId, packet: Bytes },
    /// To a listener: a new dial, from `address` as the relay saw it. The relay
    /// may say anything here: it is for counting limits by, never for deciding
    /// who someone is.
    Arrived { dial: DialId, address: SocketAddr },
    /// The other end of `dial` is done with it, or gone.
    Ended { dial: DialId },
    /// The relay holds this key's packets back: it is past its limits
    /// there.
    Limiting,
    /// The relay isn't answering: a
    /// `Ping` has had nothing heard after it for the answer wait, no
    /// take-over being under way or just proved. Said once until the relay
    /// is heard again. Its holder may take the connection over.
    Unanswered,
}

/// A connection's events, in the order they came. Dropping it ends the
/// connection.
pub struct Events {
    pub(super) queued: mpsc::Receiver<Event>,
    pub(super) task: tokio::task::JoinHandle<()>,
}

impl Events {
    /// The next event; `None` once the connection is over. Cancel-safe.
    pub async fn next(&mut self) -> Option<Event> {
        self.queued.recv().await
    }

    /// [`Events::next`], for a caller that polls.
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.queued.poll_recv(cx)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.task.abort();
    }
}
