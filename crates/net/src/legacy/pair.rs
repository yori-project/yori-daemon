//! Pairing and joining with a key code: the messages on a `yori-pair`
//! connection's stream at pairing version 3, each postcard-encoded in a
//! frame of a big-endian `u32` length, and what both ends derive from
//! the TLS session ([`commitment`], [`code`]).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

#[cfg(test)]
mod session;

#[cfg(test)]
#[expect(
    unused_imports,
    reason = "0.1.1's paths, kept whole: the tests read a code's digits, never its type by name"
)]
pub use session::{Code, Session, code, commitment};

use super::relay::RelayAddress;
use super::trust::TrustRole;
use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// The label the exported value is taken with (RFC 8446, 7.5).
#[cfg(test)]
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-yori-pair";

/// How many bytes are exported from each TLS session.
#[cfg(test)]
pub const EXPORTED: usize = 32;

/// The commitment's hash starts with this, then a NUL.
#[cfg(test)]
pub const COMMIT_LABEL: &[u8] = b"yori pairing commitment";

/// The code's hash starts with this, then a NUL.
#[cfg(test)]
pub const CODE_LABEL: &[u8] = b"yori pairing code";

/// The pairing messages' own version: refused unless the same.
pub const VERSION: u32 = 3;

/// The longest message, encoded.
pub const MAX_MESSAGE: usize = 4096;

/// What a machine refuses a `yori-pair` connection with when no pairing
/// window is open and no invite is live there: a joiner reads it as a
/// wrong key code.
#[cfg(test)]
pub const NO_WINDOW: &str = "nobody is pairing with that machine now: run `yori pair` on it first";

/// What a pairing window refuses a join with: a joiner reads it as a
/// wrong key code.
#[cfg(test)]
pub const JOIN_AT_WINDOW: &str = "this is a pairing window: a join with a key code goes to an invite";

/// A pairing nonce: its `Debug` prints `[secret]`, so it never reaches a
/// log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Nonce(pub [u8; 32]);

/// A nonce is a secret: never printed.
impl std::fmt::Debug for Nonce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

/// What a `yori-pair` connection is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    Pair { both: bool },
    Join { tag: u16 },
}

/// The dialer's first message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub version: u32,
    pub purpose: Purpose,
    pub name: String,
    pub user: String,
    pub addresses: Vec<String>,
}

/// The accepter's answer to a [`Hello`] it goes ahead with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub name: String,
    pub user: String,
    pub addresses: Vec<String>,
}

/// A message on a `yori-pair` connection's stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Msg {
    Hello(Hello),
    Welcome(Welcome),
    Commit([u8; 32]),
    Nonce(Nonce),
    Reveal(Nonce),
    Confirm(bool),
    Paired { let_in_by: [u8; 32] },
    Refused(String),
    Salt([u8; 16]),
    Proof([u8; 32]),
    Joined { session: u64, session_name: String, role: TrustRole, let_in_by: [u8; 32] },
    HomeRelay(Option<RelayAddress>),
    LetInBy([u8; 32]),
}

impl Msg {
    /// Encoded, at most [`MAX_MESSAGE`] bytes.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = postcard::to_stdvec(self).context("encoding a pairing message")?;
        if bytes.len() > MAX_MESSAGE {
            bail!("a pairing message of {} bytes is over {MAX_MESSAGE}", bytes.len());
        }
        Ok(bytes)
    }

    /// One message, exactly: nothing left over, at most [`MAX_MESSAGE`].
    pub fn decode(bytes: &[u8]) -> Result<Msg> {
        if bytes.len() > MAX_MESSAGE {
            bail!("a pairing message of {} bytes is over {MAX_MESSAGE}", bytes.len());
        }
        let (msg, rest) =
            postcard::take_from_bytes::<Msg>(bytes).map_err(|_| anyhow!("an unreadable pairing message"))?;
        if !rest.is_empty() {
            bail!("an unreadable pairing message ({} bytes left over)", rest.len());
        }
        Ok(msg)
    }

    /// As it goes on the stream: its length, a big-endian `u32`, then its
    /// encoding.
    pub fn framed(&self) -> Result<Vec<u8>> {
        let bytes = self.encode()?;
        let mut frame = Vec::with_capacity(4 + bytes.len());
        frame.extend_from_slice(&u32::try_from(bytes.len()).expect("bounded").to_be_bytes());
        frame.extend_from_slice(&bytes);
        Ok(frame)
    }
}
