//! A connection between two machines, what it and its paths share, and
//! what closes it from elsewhere.

use super::receive_window::ReceiveWindow;
use super::{Alpn, BUSY, MAX_REASON, Path, REFUSED, Remote, Slot};
use super::{moving, via};
use crate::key::PublicKey;
use crate::tls;
use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use yori_proto::major::Major;

/// A connection between two machines, its peer's key proved by TLS.
pub struct Connection {
    pub(super) inner: quinn::Connection,
    pub(super) peer: PublicKey,
    pub(super) alpn: Alpn,
    /// Counted by the listener that accepted it.
    pub(super) _slot: Option<Slot>,
    /// The dialer's own endpoint, which lives as long as the connection.
    pub(super) _endpoint: Option<quinn::Endpoint>,
    /// What its paths share: how this end closed it, and its machine
    /// saying nothing listens there.
    pub(super) told: Arc<Told>,
    /// The dialer's task that hears its machine say so, for as long as
    /// the connection is kept.
    pub(super) _listening: Option<Watching>,
    /// The accepting end's task that sends a packet past the window when
    /// its controller asks for one ([`probes_when_asked`](super::probes_when_asked)), for as long as
    /// the connection is kept.
    pub(super) _probing: Option<Watching>,
    /// What it holds on a socket with direct paths ([`Connection::go_direct`]).
    pub(super) placed: Option<Box<crate::relay::direct::upkeep::Placed>>,
}

/// What a connection and its paths share.
#[derive(Debug)]
pub(super) struct Told {
    pub(super) ending: Ending,
    /// What it lets the other end send that it hasn't read.
    pub(super) receive_window: ReceiveWindow,
    /// Its machine said nothing listens there, and nobody has been told
    /// yet ([`Path::said_not_listening`]). Never, for a connection a
    /// listener accepted.
    pub(super) not_listening: tokio::sync::Notify,
    /// For one that came through a relay, where its other end is, for
    /// good; a direct one is where quinn says it is now.
    pub(super) relayed: Option<via::Relayed>,
    /// For one that can move from path to path, whichever it came by:
    /// its session, which says which way its packets go now.
    pub(super) session: Option<Arc<moving::session::Session>>,
}

impl Told {
    /// What a connection whose transport gave it `receive_window` is told
    /// at first: nothing.
    pub(super) fn new(receive_window: u32) -> Told {
        Told {
            ending: Ending::default(),
            receive_window: ReceiveWindow::new(receive_window),
            not_listening: tokio::sync::Notify::new(),
            relayed: None,
            session: None,
        }
    }
}

/// Which came first, for a connection this end closed: its owner closing
/// it for its own reasons, or ending it because nothing listens at its
/// machine any more ([`Path::end_not_running`]). Each asks before it
/// closes, and the first to ask is what the connection says it ended as,
/// however close together the two came.
#[derive(Debug, Default)]
pub(super) struct Ending(AtomicU8);

impl Ending {
    const OPEN: u8 = 0;
    const HERE: u8 = 1;
    const NOT_RUNNING: u8 = 2;

    /// This end is about to close it, for its own reasons.
    pub(super) fn closes_here(&self) {
        let _ = self.0.compare_exchange(Self::OPEN, Self::HERE, Ordering::AcqRel, Ordering::Acquire);
    }

    /// Nothing listens at its machine any more: whether that is what
    /// ends it (nothing here closed it first), so it is to be closed for
    /// it.
    pub(super) fn not_running(&self) -> bool {
        self.0.compare_exchange(Self::OPEN, Self::NOT_RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    pub(super) fn is_not_running(&self) -> bool {
        self.0.load(Ordering::Acquire) == Self::NOT_RUNNING
    }
}

/// A task that ends with whoever holds this.
pub(super) struct Watching(pub(super) tokio::task::JoinHandle<()>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Connection({} at {})", self.peer.fingerprint().short(), self.remote())
    }
}

impl Connection {
    /// The key the other end proved it holds.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    pub fn alpn(&self) -> Alpn {
        self.alpn
    }

    /// The protocol major its name settled: none on `yori-majors`, which
    /// shares none.
    pub fn major(&self) -> Option<Major> {
        self.alpn.major()
    }

    /// Where its other end is: the address it came from or went to, or
    /// through a relay, where an address is only what the relay said of
    /// a dialer, which counts limits and nothing else.
    pub fn remote(&self) -> Remote {
        self.path().remote()
    }

    pub fn rtt(&self) -> Duration {
        self.current().rtt()
    }

    /// Tests: whether this end's congestion control yields, as a forward
    /// connection's does at both ends ([`super::forward::congestion`]).
    #[cfg(feature = "test-hooks")]
    pub fn yields(&self) -> bool {
        let controller = self.inner.congestion_state().into_any();
        controller.downcast::<super::Reopening>().is_ok_and(|reopening| reopening.yields())
    }

    /// [`crate::pair::EXPORTED`] bytes exported from its TLS session under
    /// `label` (RFC 8446, 7.5): the same at both ends of this session, and
    /// different for any other.
    pub fn export(&self, label: &[u8]) -> Result<crate::Secret<[u8; crate::pair::EXPORTED]>> {
        let mut out = [0u8; crate::pair::EXPORTED];
        self.inner
            .export_keying_material(&mut out, label, b"")
            .map_err(|_| anyhow::anyhow!("nothing could be exported from the connection's TLS session"))?;
        Ok(crate::Secret::new(out))
    }

    /// Where it is and its round trip, for whoever lists connections.
    pub fn path(&self) -> Path {
        Path(self.inner.clone(), self.told.clone())
    }

    /// Close it, refusing what it came for for good (its key isn't
    /// trusted, or what it asked for isn't open), and tell the other end
    /// why: [`Ended::Refused`](super::Ended::Refused) there.
    pub fn refuse(&self, why: &str) {
        self.close_with(REFUSED, why);
    }

    /// Close it, turning it away for now (a limit is reached), and tell
    /// the other end why: [`Ended::Busy`](super::Ended::Busy) there, which tries again later.
    pub fn turn_away(&self, why: &str) {
        self.close_with(BUSY, why);
    }

    pub(super) fn close_with(&self, code: u32, why: &str) {
        let mut cut = why.len().min(MAX_REASON);
        while !why.is_char_boundary(cut) {
            cut -= 1;
        }
        self.told.ending.closes_here();
        self.told.close(&self.inner, code, &why.as_bytes()[..cut]);
    }

    /// Close it, with nothing to say.
    pub fn close(&self) {
        self.told.ending.closes_here();
        self.told.close(&self.inner, 0, b"");
    }

    /// What closes it from elsewhere, so a process about to exit can tell
    /// the other end at once rather than leave it to its idle timeout.
    pub fn closer(&self) -> Closer {
        Closer { conn: self.inner.clone(), endpoint: self._endpoint.clone(), told: self.told.clone() }
    }
}

/// Closes a dialed connection and waits, briefly, for the other end to be
/// told ([`Connection::closer`]).
#[derive(Clone)]
pub struct Closer {
    conn: quinn::Connection,
    endpoint: Option<quinn::Endpoint>,
    told: Arc<Told>,
}

impl Closer {
    /// Close it, and wait at most `within` for the close to go out of
    /// every endpoint it went out of: the connection's own, or for one
    /// that moves, each of its underlying connections'.
    pub async fn close(&self, within: Duration) {
        self.told.ending.closes_here();
        self.told.close(&self.conn, 0, b"");
        let endpoints = self.told.endpoints();
        let endpoints = endpoints.iter().chain(&self.endpoint);
        let idle = futures_util::future::join_all(endpoints.map(quinn::Endpoint::wait_idle));
        let _ = tokio::time::timeout(within, idle).await;
    }
}

/// The key a quinn connection's peer proved, by its raw public key.
pub(super) fn peer_key(conn: &quinn::Connection) -> Option<PublicKey> {
    let identity = conn.peer_identity()?;
    let certs = identity.downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>().ok()?;
    match certs.as_slice() {
        [one] => tls::key_of(one),
        _ => None,
    }
}
