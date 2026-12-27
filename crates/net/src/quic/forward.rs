//! The forward connection (`yori-forward/1`): a connection of its own
//! between an owner's device and one of its machines, beside every
//! connection on the client protocol and never inside one, carrying TCP
//! connections to ports on the machine's loopback, one QUIC stream each.
//!
//! - **Its own transport.** Its own loss recovery and congestion window,
//!   and its own controller ([`congestion`]), so nothing it sends holds up a
//!   terminal's packets. Windows sized for a long fat path
//!   ([`STREAM_WINDOW`], [`CONNECTION_WINDOW`]), and at most [`STREAMS`]
//!   TCP connections open on it at once: bounds against memory, never
//!   against speed.
//! - **Its streams.** The dialer opens one for each TCP connection, naming
//!   a port ([`Connection::open_forward`]); the machine takes it to that
//!   port on its loopback, `127.0.0.1` and then `::1`, and nothing else can
//!   be named ([`Opening::connect`]). Each end then copies bytes both ways
//!   ([`carry`]), a TCP half-close carried as the stream's finish and a TCP
//!   reset as the stream's reset, each way.
//! - **Deciding nothing.** Who may open one is the daemon's to decide, by the
//!   key the handshake proved; a machine lets the streams in only once it
//!   has ([`Connection::let_forwards_in`]).

mod carry;
mod stream;

pub use carry::{Carried, carry};
pub use stream::{ForwardStream, NotOpened, Opening, Refusal};

use super::{Connection, Ended, Reopens, Yields};
use std::sync::Arc;

/// The receive window of each stream of a forward connection, at each end:
/// a 200 ms round trip still carries over 600 Mbit/s a stream.
pub const STREAM_WINDOW: u32 = 16 << 20;

/// The receive window of a forward connection, at each end, and how much
/// either end holds unacknowledged.
pub const CONNECTION_WINDOW: u32 = 64 << 20;

/// The most TCP connections open on one forward connection at once.
pub const STREAMS: u32 = 1024;

/// The congestion controller of every forward connection, at both ends:
/// the one place it is chosen. It yields ([`Yields`]): whichever end
/// sends, a download from the machine or an upload to it, the queue it
/// adds at the path's bottleneck stays near [`super::YIELDING_TARGET`].
pub fn congestion() -> Arc<dyn quinn::congestion::ControllerFactory + Send + Sync> {
    Arc::new(Yields::default())
}

/// What a dialed connection carries, which shapes its transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Carries {
    /// The client protocol, pairing or a move: one stream.
    Protocol,
    /// TCP connections, a stream each.
    Forwards,
    /// Microphone audio: one auth stream + unreliable QUIC datagrams.
    Mic,
}

impl Carries {
    /// What a dial for `alpn` carries.
    pub(super) fn of(alpn: &[u8]) -> Carries {
        match alpn {
            super::ALPN_FORWARD_1 => Carries::Forwards,
            super::ALPN_MIC_1 => Carries::Mic,
            _ => Carries::Protocol,
        }
    }

    /// What builds a dialed connection's controllers.
    pub(super) fn reopens(self) -> Reopens {
        match self {
            Carries::Protocol | Carries::Mic => Reopens::default(),
            Carries::Forwards => Reopens::forward(),
        }
    }

    /// A dialed connection's receive window, for all it carries.
    pub(super) fn receive_window(self) -> u32 {
        match self {
            Carries::Protocol | Carries::Mic => super::CONNECTION_WINDOW,
            Carries::Forwards => CONNECTION_WINDOW,
        }
    }

    /// `transport`, a dialer's, as a connection carrying this needs it: a
    /// forward connection's windows, and no stream the machine may open.
    pub(super) fn shape(self, mut transport: quinn::TransportConfig) -> quinn::TransportConfig {
        if self == Carries::Forwards {
            transport
                .stream_receive_window(quinn::VarInt::from_u32(STREAM_WINDOW))
                .receive_window(quinn::VarInt::from_u32(self.receive_window()))
                .send_window(u64::from(CONNECTION_WINDOW))
                .max_concurrent_bidi_streams(quinn::VarInt::from_u32(0))
                .max_concurrent_uni_streams(quinn::VarInt::from_u32(0));
        } else if self == Carries::Mic {
            transport
                .datagram_receive_buffer_size(Some(super::DATAGRAM_BUFFER))
                .datagram_send_buffer_size(super::DATAGRAM_BUFFER);
        }
        transport
    }
}

impl Connection {
    /// The machine's end of a forward connection, its key let in: its
    /// dialer may open [`STREAMS`] at once from now on, within the forward
    /// connection's windows. Until then only one could be opened, so a key
    /// the daemon refuses never had more.
    pub fn let_forwards_in(&self) {
        self.told.receive_window.set(&self.inner, CONNECTION_WINDOW);
        self.inner.set_send_window(u64::from(CONNECTION_WINDOW));
        self.inner.set_max_concurrent_bi_streams(quinn::VarInt::from_u32(STREAMS));
    }

    /// The machine's end: the next stream its dialer opens, for one TCP
    /// connection, or how the connection ended.
    pub async fn accept_forward(&self) -> Result<Opening, Ended> {
        let (send, recv) = self.inner.accept_bi().await.map_err(|e| self.ended_as(&e))?;
        Ok(Opening::new(send, recv, self.inner.clone()))
    }

    /// The dialer's end: a stream for one TCP connection to `port` on the
    /// machine's loopback, asked for at once. Waits while [`STREAMS`] are
    /// open. Whether the machine took it is its first answer
    /// ([`ForwardStream::answered`]), which [`carry`] reads before the
    /// machine's bytes, so the TCP connection's own go meanwhile.
    pub async fn open_forward(&self, port: u16) -> Result<ForwardStream, NotOpened> {
        let opened = self.inner.open_bi().await.map_err(|e| NotOpened::Ended(self.ended_as(&e)))?;
        ForwardStream::asking(opened, &self.inner, port).await
    }
}
