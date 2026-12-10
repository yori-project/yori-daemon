//! What both ends of one pairing's TLS session derive from it: the
//! dialer's commitment and the code both screens show.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{CODE_LABEL, COMMIT_LABEL, EXPORTED, Nonce};
use sha2::{Digest, Sha256};

/// What both ends of one TLS session know: the dialer's device key, the
/// accepter's, and the value exported from it ([`super::EXPORTER_LABEL`]).
#[derive(Clone)]
pub struct Session {
    pub dialer: [u8; 32],
    pub accepter: [u8; 32],
    pub exported: [u8; EXPORTED],
}

/// The exported value is a secret: never printed.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Session([secret])")
    }
}

impl Session {
    /// The fixed-length fields every hash of this session starts with.
    fn hash(&self, label: &[u8]) -> Sha256 {
        let mut h = Sha256::new();
        h.update(label);
        h.update([0]);
        h.update(self.dialer);
        h.update(self.accepter);
        h.update(self.exported);
        h
    }
}

/// What the dialer sends in place of its nonce.
pub fn commitment(session: &Session, dialer_nonce: &Nonce) -> [u8; 32] {
    let mut h = session.hash(COMMIT_LABEL);
    h.update(dialer_nonce.0);
    h.finalize().into()
}

/// The code both screens show.
pub fn code(session: &Session, dialer_nonce: &Nonce, accepter_nonce: &Nonce) -> Code {
    let mut h = session.hash(CODE_LABEL);
    h.update(dialer_nonce.0);
    h.update(accepter_nonce.0);
    let digest: [u8; 32] = h.finalize().into();
    let first = u64::from_be_bytes(digest[..8].try_into().expect("8 bytes"));
    Code((first % 1_000_000) as u32)
}

/// A six-digit code: its `Debug` prints `[secret]`.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(pub u32);

impl Code {
    /// Its six digits, `482913`, as the client protocol carries it.
    pub fn digits(&self) -> String {
        format!("{:06}", self.0)
    }
}

/// A code is a secret: never printed.
impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code([secret])")
    }
}
