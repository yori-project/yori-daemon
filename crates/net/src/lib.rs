//! A machine's identity on the network and the transport
//! between machines: its **device key** ([`key`]), the
//! **fingerprints** people compare and type, the **trust store** of who
//! may connect to it and which machines it dials ([`trust`]), the names
//! those carry ([`name`]), and QUIC dialed by device key ([`quic`], over
//! raw-public-key TLS, [`tls`]) at the addresses a machine is known by
//! ([`address`]), or through a relay when no address reaches it
//! ([`relay`]).
//!
//! It owns the formats of `YORI_HOME/device.key` and `YORI_HOME/trust.json`
//! and how they are read and written ([`fs`]: private, atomic, never past
//! their limits). It doesn't decide anything: the daemon is the one writer
//! of both files, holds the trust store while it runs and decides every
//! connection by it (D3, D18); the transport hands it each connection with
//! the key its peer proved. Pairing and invites build on this
//! crate: both run [`pair`]'s exchange, which makes a man in the middle
//! show as two screens showing different codes.
//!
//! Secrets (the private key, and later key codes, their hashes and pairing
//! nonces) are wrapped so that their `Debug` and `Display` print
//! `[secret]` ([`secret::Secret`], [`key::DeviceKey`]), and no error says
//! anything of what they hold.

pub mod address;
pub mod code;
pub mod file_format;
pub mod fs;
pub mod join;
pub mod key;
#[expect(
    dead_code,
    unused_imports,
    reason = "frozen ahead of this crate's legacy speakers, which are built next and use it, its paths 0.1.1's"
)]
pub(crate) mod legacy;
pub mod name;
pub mod nearby;
pub mod pair;
mod platform;
pub mod quic;
pub mod relay;
pub mod secret;
pub mod tls;
pub mod trust;

pub use key::{DeviceKey, KeyFile, PublicKey, fingerprint};
pub use secret::Secret;
pub use trust::{Trust, TrustLoad};
pub use yori_proto::Fingerprint;
