//! Machines across the run's network: where the QUIC
//! transport plugs into the harness.
//!
//! A person at one machine who connects to another
//! (`w.person("alice").on(&laptop).connects_to(&studio)`) is given one
//! address for it: the run's link between the two
//! ([`crate::Net::between`]), at [`crate::Link::address_of`]`(&studio)`,
//! after the harness has asked studio's daemon where it listens
//! ([`crate::Machine::learns_its_endpoint`]), so the link passes what
//! reaches it there. [`dial`] then opens the client protocol's stream to
//! that address with laptop's device key, expecting studio's, and the
//! harness's protocol client speaks over it as over the local socket, in
//! the major the connection's protocol name agreed. Nothing else about a
//! person changes.
//!
//! The dial goes out on a loopback socket of its own (`crates/net`'s
//! dialer binds loopback for a loopback address) and uses exactly the
//! address it is given: the shim's, so the link is the only path between
//! the two machines.

use crate::Machine;
use crate::client::Opened;
use crate::run::Pending;
use anyhow::{Context as _, Result, bail};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use yori_net::quic::{ALPN, Connection, Dialer, Ended, Timers};
use yori_net::tls::Expect;

/// Whether [`dial`] can reach another machine: it can, so nothing waits
/// for it (`crate::MAY_PEND` names no scenario with the transport's task,
/// which `tests/net.rs` checks).
pub const TRANSPORT: bool = true;

/// What a scenario that needs the transport waited for.
const WAITING_FOR: &str = "the QUIC transport machines dial each other over";

/// The client protocol's stream to another machine's daemon, in the major
/// its connection agreed: what it reads, and what it writes.
pub(crate) type Stream = Opened<Box<dyn AsyncRead + Unpin + Send>, Box<dyn AsyncWrite + Unpin + Send>>;

/// `Ok` once the transport exists; until then, the run is pending.
pub(crate) fn transport_exists() -> Result<()> {
    if TRANSPORT { Ok(()) } else { Err(Pending::new("T4.2", WAITING_FOR).into()) }
}

/// Open a client connection from `from` to `to`'s daemon, at `at` (a
/// loopback address of the run's network, never `to`'s own endpoint),
/// with `from`'s device key ([`Machine::device_key`]), refusing any peer
/// whose key isn't `to`'s. The stream is the connection's one
/// bidirectional stream, on the client protocol's names, newest first. The
/// connection lives as long as the stream's reader does; a refusal's
/// reason, sent with the connection's close, is what reading says.
pub(crate) async fn dial(from: &Machine, to: &Machine, at: SocketAddr) -> Result<Stream> {
    Ok(dial_from(from, to, at).await?.0)
}

/// As [`dial`], with the loopback address the connection goes out from:
/// its own, so its path through the run's link can die alone
/// ([`crate::Link::cuts_the_path_of`]).
pub(crate) async fn dial_from(from: &Machine, to: &Machine, at: SocketAddr) -> Result<(Stream, SocketAddr)> {
    if !at.ip().is_loopback() {
        bail!("{} would dial {} at {at}: a scenario dials loopback only", from.name(), to.name());
    }
    let expect = Expect::Key(to.device_key()?.public());
    // Its own idle timeout well under the checks' 10 s, so a connection
    // whose close is lost in a partition ends here soon after (the shorter
    // of the two ends' timeouts holds), with keepalives under a third of it.
    let timers = Timers { idle_timeout: Duration::from_secs(5), keepalive: Duration::from_secs(1) };
    let bound: Arc<std::sync::Mutex<Option<SocketAddr>>> = Arc::default();
    let binding = bound.clone();
    let binder: yori_net::quic::Binder = Arc::new(move |to| {
        let socket = yori_net::quic::bind_for(to)?;
        *binding.lock().unwrap() = Some(socket.local_addr()?);
        Ok(socket)
    });
    let dialer = Dialer::new(from.device_key()?, timers).binding(binder);
    let conn = dialer.dial(to.name(), &[at.to_string()], expect, ALPN).await?;
    let major = conn.major().with_context(|| format!("{} agreed on no protocol major", to.name()))?;
    let (send, recv) = conn.open_stream().await?;
    let Some(local) = *bound.lock().unwrap() else { bail!("the dial to {} bound no socket", to.name()) };
    let conn = Arc::new(conn);
    let halves: (Box<dyn AsyncRead + Unpin + Send>, Box<dyn AsyncWrite + Unpin + Send>) =
        (Box::new(Held { inner: recv, conn: conn.clone() }), Box::new(Held { inner: send, conn }));
    Ok((Opened::agreed(halves, major), local))
}

/// One side of the stream, holding its connection open, and saying why
/// the other machine closed it when it refused.
struct Held<S> {
    inner: S,
    conn: Arc<Connection>,
}

impl<S> Held<S> {
    /// An error reading or writing, as the person is told it: the other
    /// machine's reason, if it refused.
    fn why(&self, e: std::io::Error) -> std::io::Error {
        match self.conn.ended() {
            Some(Ended::Refused(why) | Ended::Busy(why)) => std::io::Error::other(why),
            _ => e,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Held<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(Err(e)) => Poll::Ready(Err(self.why(e))),
            other => other,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Held<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Ready(Err(e)) => Poll::Ready(Err(self.why(e))),
            other => other,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
