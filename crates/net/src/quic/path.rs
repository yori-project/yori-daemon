//! What can be asked of a connection from elsewhere while it is served.

use super::{
    CONNECTION_WINDOW, MAX_REASON, REFUSED, REOPEN_BYTES, REOPEN_FOR, Remote, Reopen, Reopening, Told, frames_in,
    looking,
};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// What can be asked of a connection from elsewhere while it is served:
/// where it is and its round trip.
#[derive(Clone)]
pub struct Path(pub(super) quinn::Connection, pub(super) Arc<Told>);

impl Path {
    /// Close the connection it is the path of, refusing the other end
    /// and telling it why ([`Ended::Refused`](super::Ended::Refused) there): its key is no longer
    /// trusted, though it was let in.
    pub fn refuse(&self, why: &str) {
        let mut cut = why.len().min(MAX_REASON);
        while !why.is_char_boundary(cut) {
            cut -= 1;
        }
        self.1.ending.closes_here();
        self.conn().close(quinn::VarInt::from_u32(REFUSED), &why.as_bytes()[..cut]);
    }

    /// Resolves once its machine has said nothing listens on the port
    /// dialed (ICMP "port unreachable"), since this was last told; never,
    /// for a connection a listener accepted or where the OS doesn't pass
    /// that on. **A hint, not a fact**: the answer isn't authenticated,
    /// and anyone who can send this machine a packet can forge it, so the
    /// connection stays open. What bears the hint out is a fresh dial
    /// that is told the same at every address
    /// ([`DialError::NotListening`](super::DialError::NotListening)), and then its holder ends it
    /// ([`Path::end_not_running`]); a fresh dial that gets in shows the
    /// machine is there, and nothing else is known either way. One asker at a time.
    /// Cancel-safe.
    pub async fn said_not_listening(&self) {
        self.1.not_listening.notified().await
    }

    /// Tests only: as if its machine had just said nothing listens there.
    #[doc(hidden)]
    pub fn told_not_listening(&self) {
        self.1.not_listening.notify_one();
    }

    /// End it because nothing listens at its machine any more, as a fresh
    /// dial found: [`Ended::NotRunning`](super::Ended::NotRunning), unless it was closed first.
    pub fn end_not_running(&self) {
        if self.conn().close_reason().is_none() && self.1.ending.not_running() {
            self.conn().close(quinn::VarInt::from_u32(0), b"");
        }
    }

    /// Where the other end is: [`Connection::remote`](super::Connection::remote).
    pub fn remote(&self) -> Remote {
        // One that moves is where it was first reached, as one through a
        // relay is.
        let relayed = self.1.relayed.as_ref().map(|relayed| relayed.remote);
        relayed.unwrap_or_else(|| Remote::Direct(canonical(self.0.remote_address())))
    }

    pub fn rtt(&self) -> Duration {
        self.conn().rtt()
    }

    /// The transport's own counts (diagnostics, tests).
    #[doc(hidden)]
    pub fn stats(&self) -> quinn::ConnectionStats {
        looking(&self.conn())
    }

    /// The other end is heard again after an outage: send at once what
    /// waits, and something it must acknowledge, so what was sent into
    /// the outage is found lost and sent again now rather than when the
    /// backed-off loss probe next fires ([`Reopening`]). Asked by [`Hearing`](super::Hearing).
    pub fn send_again(&self) {
        if let Some(reopen) = self.reopen() {
            reopen.grant(REOPEN_BYTES, Instant::now() + REOPEN_FOR);
        }
        self.ask_for_an_ack();
    }

    /// The other end isn't answering: send one small packet it must
    /// acknowledge, past the window if that is full, so that once the
    /// network is back it is heard within a packet's round trip, not when
    /// the backed-off loss probe next fires. Asked by [`Hearing`](super::Hearing) at each of
    /// its looks while it hears nothing, and of the accepting end by its
    /// controller when it has only acknowledgements to send
    /// ([`probes_when_asked`](super::probes_when_asked)): no timer of its own.
    pub fn probe(&self) {
        if let Some(reopen) = self.reopen() {
            reopen.probe.store(true, Ordering::Relaxed);
        }
        self.ask_for_an_ack();
    }

    /// quinn has no ping to ask for; a byte more of the connection's
    /// receive window is a MAX_DATA frame, which the other end must
    /// acknowledge (the byte is held back from the next credit, so the
    /// window stays as it was). Each call also wakes the connection.
    fn ask_for_an_ack(&self) {
        let conn = self.conn();
        conn.set_receive_window(quinn::VarInt::from_u32(CONNECTION_WINDOW - 1));
        conn.set_receive_window(quinn::VarInt::from_u32(CONNECTION_WINDOW));
    }

    /// What its congestion controller shares ([`Reopening`]).
    pub(super) fn reopen(&self) -> Option<Arc<Reopen>> {
        self.conn().congestion_state().into_any().downcast::<Reopening>().ok().map(|c| c.reopen.clone())
    }
}

impl Path {
    /// How much has come from the other end so far: the frames in packets
    /// that decrypted and weren't a packet already had. Only what the peer
    /// itself sent counts: never a packet replayed on the way, nor one a
    /// relay or anyone else made up and sent to its address, so neither
    /// can keep a connection whose peer has gone looking alive.
    pub fn heard(&self) -> u64 {
        frames_in(&looking(&self.conn()))
    }

    /// [`Path::heard`], with which underlying connection it is of, by the
    /// number of the move that made it
    /// ([`moving::session::Session::carrying`](super::moving::session::Session::carrying)): a
    /// connection that moved hears on another. Never by quinn's
    /// `stable_id`, where the connection is in memory, which a later one
    /// may take once it is gone.
    pub(super) fn heard_on(&self) -> (u64, u64) {
        let (conn, carrying) = match self.1.session() {
            Some(session) => session.carried(),
            None => (self.0.clone(), 0),
        };
        (carrying, frames_in(&looking(&conn)))
    }
}

impl std::fmt::Debug for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Path({})", self.remote())
    }
}

/// An IPv4 address mapped into IPv6 (`::ffff:127.0.0.1`), as IPv4.
pub(super) fn canonical(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => addr,
        },
        v4 => v4,
    }
}
