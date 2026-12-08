//! What both ends of one TLS session know, and what the exchange derives
//! from it: the dialer's commitment and the code both screens show.

use super::{CODE_LABEL, COMMIT_LABEL, EXPORTED, EXPORTER_LABEL};
use crate::key::PublicKey;
use crate::secret::Secret;
use anyhow::{Result, anyhow, bail};
use sha2::{Digest, Sha256};

/// A nonce: 32 random bytes, fresh for each exchange.
pub type Nonce = Secret<[u8; 32]>;

/// Which end of a `yori-pair` connection this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// It dialed: the TLS client.
    Dialer,
    /// It accepted: the TLS server.
    Accepter,
}

/// What both ends of one TLS session know: who dialed, who accepted, and
/// the value exported from it.
#[derive(Clone, Debug)]
pub struct Session {
    dialer: PublicKey,
    accepter: PublicKey,
    exported: Secret<[u8; EXPORTED]>,
}

impl Session {
    /// The session between `dialer` and `accepter` that exported `exported`.
    /// Refused if they are the same key: a machine never pairs with itself
    /// (reflection).
    pub fn new(dialer: PublicKey, accepter: PublicKey, exported: Secret<[u8; EXPORTED]>) -> Result<Session> {
        if dialer == accepter {
            bail!("the other end holds this machine's own key: a machine never pairs with itself");
        }
        Ok(Session { dialer, accepter, exported })
    }

    /// The session of `conn`, on which this side is `side` and holds `me`.
    pub fn of(conn: &crate::quic::Connection, side: Side, me: PublicKey) -> Result<Session> {
        let exported = conn.export(EXPORTER_LABEL)?;
        match side {
            Side::Dialer => Session::new(me, conn.peer(), exported),
            Side::Accepter => Session::new(conn.peer(), me, exported),
        }
    }

    pub fn dialer(&self) -> PublicKey {
        self.dialer
    }

    pub fn accepter(&self) -> PublicKey {
        self.accepter
    }

    /// The fixed-length fields every hash of this session starts with.
    fn hash(&self, label: &[u8]) -> Sha256 {
        let mut h = Sha256::new();
        h.update(label);
        h.update([0]);
        h.update(self.dialer.as_bytes());
        h.update(self.accepter.as_bytes());
        h.update(self.exported.expose());
        h
    }
}

/// A fresh nonce from the OS's random numbers.
pub fn nonce() -> Result<Nonce> {
    let mut n = [0u8; 32];
    getrandom::fill(&mut n).map_err(|e| anyhow!("no random numbers: {e}"))?;
    Ok(Secret::new(n))
}

/// What the dialer sends in place of its nonce: it binds the dialer to it,
/// in this session only.
pub fn commitment(session: &Session, dialer_nonce: &Nonce) -> [u8; 32] {
    let mut h = session.hash(COMMIT_LABEL);
    h.update(dialer_nonce.expose());
    h.finalize().into()
}

/// The code both screens show.
pub fn code(session: &Session, dialer_nonce: &Nonce, accepter_nonce: &Nonce) -> Code {
    let mut h = session.hash(CODE_LABEL);
    h.update(dialer_nonce.expose());
    h.update(accepter_nonce.expose());
    let digest: [u8; 32] = h.finalize().into();
    let first = u64::from_be_bytes(digest[..8].try_into().expect("8 bytes"));
    Code(Secret::new((first % 1_000_000) as u32))
}

/// A six-digit code. Its `Debug` and `Display` print `[secret]`: it is
/// shown only to the person comparing it ([`Code::shown`]), never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(Secret<u32>);

impl Code {
    /// As the screens show it: `482 · 913`.
    pub fn shown(&self) -> String {
        let n = *self.0.expose();
        format!("{:03} · {:03}", n / 1000, n % 1000)
    }

    /// Its six digits, `482913`, as the protocol carries it to the person's
    /// client.
    pub fn digits(&self) -> String {
        format!("{:06}", self.0.expose())
    }

    /// A code read from six digits (`482913`, or as shown, `482 · 913`).
    pub fn parse(text: &str) -> Option<Code> {
        let digits: String = text.chars().filter(|c| !c.is_whitespace() && *c != '·').collect();
        if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok().map(|n| Code(Secret::new(n)))
    }
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code([secret])")
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}
