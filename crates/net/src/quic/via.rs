//! Which way a connection reaches the other machine: one
//! that came through a relay on the client protocol goes direct, on a new
//! connection, while it has found a direct path, and through the relay again when that path goes
//! quiet.

use super::moving::session::Session;
use super::{Connection, Path, Remote, Told};
use std::sync::Arc;

/// How a connection's packets reach the other machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Straight to an address of the machine's.
    Direct,
    /// Through a relay, which passes them and can't read them.
    Relayed,
}

impl Connection {
    /// Which way it reaches the other machine.
    pub fn via(&self) -> Via {
        self.path().via()
    }

    /// The underlying connection that carries it now.
    pub(super) fn current(&self) -> quinn::Connection {
        self.told.current(&self.inner)
    }
}

impl Path {
    /// Which way the connection reaches the other machine now. Where it
    /// came from ([`Path::remote`]) stays as it was.
    pub fn via(&self) -> Via {
        match (&self.1.session, &self.1.relayed) {
            (Some(session), _) => session.via(),
            (None, Some(_)) => Via::Relayed,
            (None, None) => Via::Direct,
        }
    }

    /// Whether it is moving from the relay to a direct path now: at the end
    /// that dialed it, from when a move there begins until it is over. Never
    /// while it goes direct already.
    pub fn moving_to_direct(&self) -> bool {
        self.via() == Via::Relayed && self.1.session().is_some_and(|session| session.is_moving_to_direct())
    }

    /// Where its packets go straight to now, while it goes direct.
    pub fn direct_at(&self) -> Option<std::net::SocketAddr> {
        (self.via() == Via::Direct).then(|| crate::relay::stable::canonical(self.conn().remote_address()))
    }

    /// For one that moves: told each time a move to a direct path begins
    /// or is over ([`Path::moving_to_direct`]), however briefly.
    pub fn moving_changes(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.1.session().map(|session| session.moving_to_direct_changes())
    }

    /// The underlying connection that carries it now.
    pub(super) fn conn(&self) -> quinn::Connection {
        self.1.current(&self.0)
    }

    /// For one that moves: told each time another underlying connection
    /// carries it.
    pub(super) fn moves(&self) -> Option<tokio::sync::watch::Receiver<quinn::Connection>> {
        self.1.session().map(|session| session.subscribe())
    }
}

/// A connection that came through a relay.
pub(super) struct Relayed {
    /// Where its other end is, as far as anyone here knows
    /// ([`Remote::Relayed`]).
    pub remote: Remote,
    /// At a listener: what closes it before the listener leaves its relay
    /// for another, held here so the
    /// listener's socket keeps only a weak hold on it.
    pub _closing: Option<Arc<crate::relay::listening::RelayedConnection>>,
}

impl std::fmt::Debug for Relayed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Relayed({:?})", self.remote)
    }
}

impl Told {
    /// The session of a connection that can move.
    pub(super) fn session(&self) -> Option<&Arc<Session>> {
        self.session.as_ref()
    }

    /// Close the connection whose first underlying one is `first`, with
    /// `code` and `reason`: every underlying one it has.
    pub(super) fn close(&self, first: &quinn::Connection, code: u32, reason: &[u8]) {
        let code = quinn::VarInt::from_u32(code);
        match self.session() {
            Some(session) => session.close(code, reason),
            None => first.close(code, reason),
        }
    }

    /// For one that moves: the endpoints of the underlying connections this
    /// end dialed, which their closes go out through.
    pub(super) fn endpoints(&self) -> Vec<quinn::Endpoint> {
        self.session().map(|session| session.endpoints()).unwrap_or_default()
    }

    /// What carries the connection whose first underlying one is `first`.
    pub(super) fn current(&self, first: &quinn::Connection) -> quinn::Connection {
        self.session().map_or_else(|| first.clone(), |session| session.conn())
    }
}
