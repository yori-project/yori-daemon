//! Settling a connection's protocol major before its first message
//! (docs/protocol.md, "Framing").
//!
//! On a local socket the connecting side writes the [`preamble`] first and
//! the daemon [`answer`]s it: the major chosen, after which that major's
//! frames begin, or a refusal saying which side to update. A daemon tells
//! a preamble from a legacy hello by the first four bytes ([`opening`]),
//! and a client reads an answer that doesn't begin with them, or none, as
//! a daemon of 0.1.1, and says its legacy hello on a new connection
//! ([`dial`]). Over the network the connection's application protocol
//! name settles it; a connection settled on `yori-majors` carries one
//! [`majors`] frame and closes.
//!
//! Every layout here is fixed for every major, so any two releases read
//! each other's.

pub mod answer;
pub mod dial;
pub mod majors;
pub mod opening;
pub mod preamble;

/// The four bytes a preamble, its answer and the majors frame begin with:
/// `YORI`. Read as a legacy frame's length they are about 1.5 GB, past
/// any legacy limit, and a legacy frame's first byte is 0 or 1.
pub const MAGIC: [u8; 4] = *b"YORI";

#[cfg(test)]
mod tests;
