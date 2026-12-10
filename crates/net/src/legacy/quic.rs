//! The QUIC transport's own words: the port a machine listens at, the
//! protocols a handshake agrees on (ALPN), the codes a connection is
//! closed with, what a listener derives from its device key, and a
//! movable connection's frames ([`moving`]).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]); 0.1.1 keeps
//! [`NO_SUCH_SESSION`] in its `quic::ended` and the derivation labels in
//! its `quic::restarted`, beside the others here.

pub mod moving;

/// The port a machine listens at unless its address gives another.
#[cfg(test)]
pub const PORT: u16 = 4710;

/// The label a listener's stateless reset key is derived from its device
/// key under ([`crate::legacy::key::derive`]).
#[cfg(test)]
pub const RESET_LABEL: &[u8] = b"yori stateless reset key 1";

/// The label a listener's connection ids' key is derived under: its first
/// 8 bytes, little-endian, key the ids.
#[cfg(test)]
pub const IDS_LABEL: &[u8] = b"yori connection id key 1";

/// The client protocol, for keys the trust store knows.
#[cfg(test)]
pub const ALPN: &[u8] = b"yori";

/// Pairing and joining with a key code.
#[cfg(test)]
pub const ALPN_PAIR: &[u8] = b"yori-pair";

/// A connection that takes another's place on another path.
#[cfg(test)]
pub const ALPN_MOVE: &[u8] = b"yori-move";

/// The client protocol on a connection dialed straight that can move.
#[cfg(test)]
pub const ALPN_MOVABLE: &[u8] = b"yori-movable";

/// The close code of a connection refused, with the reason in its text.
#[cfg(test)]
pub const REFUSED: u32 = 1;

/// The close code of a connection turned away for now, with the reason
/// in its text.
#[cfg(test)]
pub const BUSY: u32 = 2;

/// The close code of a connection whose machine's daemon is restarting.
#[cfg(test)]
pub const RESTARTING: u32 = 3;

/// Closed because its stream carried what no stream of a moving
/// connection does.
#[cfg(test)]
pub const BROKEN: u32 = 4;

/// The close code of a move that carries on no session here.
#[cfg(test)]
pub const NO_SUCH_SESSION: u32 = 5;
