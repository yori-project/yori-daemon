//! **Legacy**: the network protocols before major 1, 0.1.1's, frozen.
//!
//! A copy of what 0.1.1 says, reads and derives between machines, encoded
//! as 0.1.1 encodes it (postcard, which is positional, so a field added to
//! one of this crate's own types would change its bytes: legacy can't use
//! them):
//!
//! - pairing and joining at pairing version 3, with the commitment and
//!   code derived from the TLS session and the refusals a joiner reads
//!   ([`pair`]), and what a key code derives ([`code`]);
//! - a device key's fingerprint, text and derived secrets ([`key`]), and
//!   how TLS carries it ([`tls`]);
//! - the default port, the protocols a handshake agrees on, the close
//!   codes and moving's frames ([`quic`]);
//! - a relay's and a `y1:` address's text, and the messages and probes
//!   that take a relayed connection direct ([`relay`]);
//! - what a daemon announces nearby ([`nearby`]).
//!
//! It holds the types, the constants and labels their bytes depend on and
//! how each is laid out, and how pairing's messages, moving's frames and
//! the direct paths' datagrams turn into this crate's own and back
//! (`into_own`), nothing more. Protocol types inside them are
//! `yori_proto::legacy`'s.
//!
//! **Frozen:** nothing here ever changes, since it must keep encoding
//! exactly what 0.1.1 does; the golden bytes captured from 0.1.1
//! (`golden/0.1.1/`) hold it to that. What this build's speakers don't
//! use (keys, codes, TLS, nearby announcements, probes, pairing's
//! derivations, and the constants and labels beside them) is reference
//! alone, compiled for the tests that hold it to those bytes. Only this crate's legacy speakers
//! use it (pairing, joining, moving and the direct paths are all this
//! crate's), and it is deleted with legacy, in the release after the next
//! protocol major.
//!
//! Its paths mirror 0.1.1's: `yori_net::X` there is
//! `yori_net::legacy::X` here, a module that held one message type of
//! these alone left out (0.1.1's `quic::moving::frame::Frame` is
//! [`quic::moving::Frame`], `relay::direct::exchange::Said` is
//! [`relay::direct::Said`]).

#[cfg(test)]
pub mod code;
#[cfg(test)]
pub mod key;
#[cfg(test)]
pub mod nearby;
pub mod pair;
pub mod quic;
pub mod relay;
#[cfg(test)]
pub mod tls;
pub mod trust;

mod into_own;

#[cfg(test)]
pub(crate) mod tests;
