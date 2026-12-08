//! The protocols a connection may agree on in its handshake (ALPN), and
//! which one a connection agreed on.

/// The client protocol (protocol.md), for keys the trust store knows.
pub const ALPN: &[u8] = b"yori";

/// Pairing and joining with a key code: only while a pairing
/// window or a key code is open.
pub const ALPN_PAIR: &[u8] = b"yori-pair";

/// A connection that takes another's place on another path, carrying on
/// its stream.
pub const ALPN_MOVE: &[u8] = b"yori-move";

/// The client protocol on a connection dialed straight to a machine that
/// has a relay, which can move from path to path as one through the relay
/// can: offered before [`ALPN`] by a
/// dialer that dials through a relay too, and chosen by a listener that
/// speaks it. Its holder sees [`Alpn::Yori`].
pub const ALPN_MOVABLE: &[u8] = b"yori-movable";

/// Which protocol a connection arrived for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpn {
    /// `yori`: the client protocol (or `yori-movable`, the same on a
    /// connection that can move).
    Yori,
    /// `yori-pair`: pairing or joining.
    Pair,
    /// `yori-move`: taking another connection's place.
    Move,
}

impl Alpn {
    fn of(bytes: &[u8]) -> Option<Alpn> {
        match bytes {
            ALPN | ALPN_MOVABLE => Some(Alpn::Yori),
            ALPN_PAIR => Some(Alpn::Pair),
            ALPN_MOVE => Some(Alpn::Move),
            _ => None,
        }
    }
}

/// The ALPN a quinn connection agreed on.
pub(super) fn alpn_of(conn: &quinn::Connection) -> Option<Alpn> {
    Alpn::of(&agreed(conn)?)
}

/// Whether the two ends of `conn` agreed it can move ([`ALPN_MOVABLE`]).
pub(super) fn agreed_to_move(conn: &quinn::Connection) -> bool {
    agreed(conn).as_deref() == Some(ALPN_MOVABLE)
}

/// The protocol a quinn connection agreed on, as it was named.
fn agreed(conn: &quinn::Connection) -> Option<Vec<u8>> {
    let data = conn.handshake_data()?;
    data.downcast::<quinn::crypto::rustls::HandshakeData>().ok()?.protocol
}
