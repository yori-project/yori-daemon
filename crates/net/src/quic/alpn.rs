//! The protocols a connection may agree on in its handshake (ALPN), and
//! which one a connection agreed on. The client protocol's name carries
//! its protocol major (`yori/1`; legacy's has none), so the major is
//! settled with the handshake.

use yori_proto::major::{Major, Majors};

/// The client protocol (protocol.md), for keys the trust store knows:
/// legacy's name.
pub const ALPN: &[u8] = b"yori";

/// The client protocol in major 1.
pub const ALPN_1: &[u8] = b"yori/1";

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
/// speaks it. Its holder sees [`Alpn::Yori`]. Legacy's name.
pub const ALPN_MOVABLE: &[u8] = b"yori-movable";

/// [`ALPN_MOVABLE`] in major 1.
pub const ALPN_MOVABLE_1: &[u8] = b"yori-movable/1";

/// Offered last by a dialer and listed last by a listener: a connection
/// settled on it shares no major, and its listener says which it speaks
/// in one frame ([`yori_proto::settle::majors`]) and closes.
pub const ALPN_MAJORS: &[u8] = b"yori-majors";

/// What a listener lists, in its order, which decides: the first of its
/// names the dialer offered is chosen, so the newest major both speak
/// wins with no retry. Within a major the movable name comes first.
pub(super) const LISTED: &[&[u8]] = &[ALPN_MOVABLE_1, ALPN_1, ALPN_MOVABLE, ALPN, ALPN_PAIR, ALPN_MOVE, ALPN_MAJORS];

/// What a dialer offers for the client protocol, newest major first, then
/// [`ALPN_MAJORS`]: legacy's name alone until major 1 carries every
/// message (each area's messages move into it one by one).
pub(super) const OFFERED: &[&[u8]] = &[ALPN, ALPN_MAJORS];

/// [`OFFERED`] on a connection that can move.
pub(super) const OFFERED_MOVABLE: &[&[u8]] = &[ALPN_MOVABLE, ALPN, ALPN_MAJORS];

/// Which protocol a connection arrived for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpn {
    /// `yori` or `yori/1`: the client protocol in that major (or
    /// `yori-movable`, `yori-movable/1`, the same on a connection that can
    /// move).
    Yori(Major),
    /// `yori-pair`: pairing or joining.
    Pair,
    /// `yori-move`: taking another connection's place.
    Move,
    /// `yori-majors`: the two ends share no major.
    Majors,
}

impl Alpn {
    fn of(bytes: &[u8]) -> Option<Alpn> {
        match bytes {
            ALPN | ALPN_MOVABLE => Some(Alpn::Yori(Major::Legacy)),
            ALPN_1 | ALPN_MOVABLE_1 => Some(Alpn::Yori(Major::One)),
            ALPN_PAIR => Some(Alpn::Pair),
            ALPN_MOVE => Some(Alpn::Move),
            ALPN_MAJORS => Some(Alpn::Majors),
            _ => None,
        }
    }
}

/// The client protocol's majors among `offered`, a dialer's names: what
/// it said it speaks. `None` if it offered none of the client protocol's.
pub(super) fn majors_offered(offered: &[&[u8]]) -> Option<Majors> {
    let numbers = offered.iter().filter_map(|name| match Alpn::of(name)? {
        Alpn::Yori(major) => Some(major.number()),
        _ => None,
    });
    let (lowest, highest) = numbers.fold(None, |range, n| match range {
        None => Some((n, n)),
        Some((lowest, highest)) => Some((n.min(lowest), n.max(highest))),
    })?;
    Some(Majors { lowest, highest })
}

/// The ALPN a quinn connection agreed on.
pub(super) fn alpn_of(conn: &quinn::Connection) -> Option<Alpn> {
    Alpn::of(&agreed(conn)?)
}

/// Whether the two ends of `conn` agreed it can move ([`ALPN_MOVABLE`]
/// or [`ALPN_MOVABLE_1`]).
pub(super) fn agreed_to_move(conn: &quinn::Connection) -> bool {
    matches!(agreed(conn).as_deref(), Some(ALPN_MOVABLE | ALPN_MOVABLE_1))
}

/// The protocol a quinn connection agreed on, as it was named.
fn agreed(conn: &quinn::Connection) -> Option<Vec<u8>> {
    let data = conn.handshake_data()?;
    data.downcast::<quinn::crypto::rustls::HandshakeData>().ok()?.protocol
}
