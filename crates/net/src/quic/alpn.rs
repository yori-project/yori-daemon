//! The protocols a connection may agree on in its handshake (ALPN), and
//! which one a connection agreed on. Each protocol's name carries its
//! protocol major (`yori/1`, `yori-pair/1`, `yori-move/1`,
//! `yori-forward/1`; legacy's have none), so the major is settled with the
//! handshake.

use yori_proto::major::{Major, Majors};

/// The client protocol (protocol.md), for keys the trust store knows:
/// legacy's name.
pub const ALPN: &[u8] = b"yori";

/// The client protocol in major 1.
pub const ALPN_1: &[u8] = b"yori/1";

/// Pairing and joining with a key code: only while a pairing
/// window or a key code is open. Legacy's name.
pub const ALPN_PAIR: &[u8] = b"yori-pair";

/// [`ALPN_PAIR`] in major 1.
pub const ALPN_PAIR_1: &[u8] = b"yori-pair/1";

/// A connection that takes another's place on another path, carrying on
/// its stream. Legacy's name.
pub const ALPN_MOVE: &[u8] = b"yori-move";

/// [`ALPN_MOVE`] in major 1.
pub const ALPN_MOVE_1: &[u8] = b"yori-move/1";

/// The client protocol on a connection dialed straight to a machine that
/// has a relay, which can move from path to path as one through the relay
/// can: offered before [`ALPN`] by a
/// dialer that dials through a relay too, and chosen by a listener that
/// speaks it. Its holder sees [`Alpn::Yori`]. Legacy's name.
pub const ALPN_MOVABLE: &[u8] = b"yori-movable";

/// [`ALPN_MOVABLE`] in major 1.
pub const ALPN_MOVABLE_1: &[u8] = b"yori-movable/1";

/// A forward connection ([`super::forward`]): a machine's loopback ports
/// opened to an owner's device, beside its connections on the client
/// protocol. Major 1's alone: it has no legacy name.
pub const ALPN_FORWARD_1: &[u8] = b"yori-forward/1";

/// A microphone audio connection ([`super::mic`]): a dedicated QUIC
/// connection carrying Opus CBR voice datagrams and stream attach tokens,
/// beside the client protocol so audio never blocks terminal typing.
pub const ALPN_MIC_1: &[u8] = b"yori-mic/1";

/// Offered last by a dialer and listed last by a listener: a connection
/// settled on it shares no major, and its listener says which it speaks
/// in one frame ([`yori_proto::settle::majors`]) and closes.
pub const ALPN_MAJORS: &[u8] = b"yori-majors";

/// What a listener lists, in its order, which decides: the first of its
/// names the dialer offered is chosen, so the newest major both speak
/// wins with no retry. Within a major the movable name comes first.
pub(super) const LISTED: &[&[u8]] = &[
    ALPN_MOVABLE_1,
    ALPN_1,
    ALPN_MOVABLE,
    ALPN,
    ALPN_PAIR_1,
    ALPN_PAIR,
    ALPN_MOVE_1,
    ALPN_MOVE,
    ALPN_FORWARD_1,
    ALPN_MIC_1,
    ALPN_MAJORS,
];

/// What a dialer offers for the client protocol, newest major first, then
/// [`ALPN_MAJORS`]: a listener of this flow chooses major 1, and one of
/// 0.1.1, which lists legacy's name alone, chooses that.
pub(super) const OFFERED: &[&[u8]] = &[ALPN_1, ALPN, ALPN_MAJORS];

/// [`OFFERED`] on a connection that can move: within each major the
/// movable name first, as a listener lists them.
pub(super) const OFFERED_MOVABLE: &[&[u8]] = &[ALPN_MOVABLE_1, ALPN_1, ALPN_MOVABLE, ALPN, ALPN_MAJORS];

/// What a dialer offers for pairing and joining, newest major first, then
/// [`ALPN_MAJORS`].
pub(super) const OFFERED_PAIR: &[&[u8]] = &[ALPN_PAIR_1, ALPN_PAIR, ALPN_MAJORS];

/// What a move's dial offers, newest major first, then [`ALPN_MAJORS`].
pub(super) const OFFERED_MOVE: &[&[u8]] = &[ALPN_MOVE_1, ALPN_MOVE, ALPN_MAJORS];

/// Which protocol a connection arrived for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpn {
    /// `yori` or `yori/1`: the client protocol in that major (or
    /// `yori-movable`, `yori-movable/1`, the same on a connection that can
    /// move).
    Yori(Major),
    /// `yori-pair` or `yori-pair/1`: pairing or joining, in that major.
    Pair(Major),
    /// `yori-move` or `yori-move/1`: taking another connection's place,
    /// its frames in that major.
    Move(Major),
    /// `yori-forward/1`: a forward connection, in that major.
    Forward(Major),
    /// `yori-mic/1`: a microphone audio connection, in that major.
    Mic(Major),
    /// `yori-majors`: the two ends share no major.
    Majors,
}

impl Alpn {
    fn of(bytes: &[u8]) -> Option<Alpn> {
        match bytes {
            ALPN | ALPN_MOVABLE => Some(Alpn::Yori(Major::Legacy)),
            ALPN_1 | ALPN_MOVABLE_1 => Some(Alpn::Yori(Major::One)),
            ALPN_PAIR => Some(Alpn::Pair(Major::Legacy)),
            ALPN_PAIR_1 => Some(Alpn::Pair(Major::One)),
            ALPN_MOVE => Some(Alpn::Move(Major::Legacy)),
            ALPN_MOVE_1 => Some(Alpn::Move(Major::One)),
            ALPN_FORWARD_1 => Some(Alpn::Forward(Major::One)),
            ALPN_MIC_1 => Some(Alpn::Mic(Major::One)),
            ALPN_MAJORS => Some(Alpn::Majors),
            _ => None,
        }
    }

    /// The protocol major it settled; none for `yori-majors`, which
    /// settled none.
    pub fn major(self) -> Option<Major> {
        match self {
            Alpn::Yori(major) | Alpn::Pair(major) | Alpn::Move(major) | Alpn::Forward(major) | Alpn::Mic(major) => {
                Some(major)
            }
            Alpn::Majors => None,
        }
    }
}

/// The majors among `offered`, a dialer's names for one protocol: what it
/// said it speaks. `None` if it offered no name with a major.
pub(super) fn majors_offered(offered: &[&[u8]]) -> Option<Majors> {
    let numbers = offered.iter().filter_map(|name| Some(Alpn::of(name)?.major()?.number()));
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
