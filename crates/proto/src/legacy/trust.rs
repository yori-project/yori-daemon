//! Device keys and who the trust store lets in.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Role;
use serde::{Deserialize, Serialize};

/// A device key's **fingerprint**: the first 8 bytes of
/// SHA-256 over a fixed label and the 32-byte public key (`yori_net`
/// computes it), shown as 16 hex digits in four groups (`4f2c 91d0 77ab
/// a91e`), or first and last four where space is tight (`4f2c…a91e`). A
/// label people compare and type; it never authenticates anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub [u8; 8]);

/// This machine as other machines know it (the reply to `Key`): its name,
/// the fingerprint of its device key and the key itself (the public half,
/// 32 bytes: `yori key` prints it as 52 characters of base32 to paste).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
}

/// Who may connect to this machine (the reply to `Trust`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustInfo {
    pub devices: Vec<TrustedDevice>,
    pub members: Vec<TrustedMember>,
}

/// A device trusted as an Owner of this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub added: Added,
    pub since: u64,
    pub last_seen: Option<u64>,
}

/// How a device came to be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Added {
    Pair,
    Ssh,
}

/// Someone with a role in some sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedMember {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub since: u64,
    pub sessions: Vec<MemberSession>,
}

/// A role in one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberSession {
    pub session: u64,
    pub name: Option<String>,
    pub role: Role,
}

/// The reply to `Untrust`: who, and what ended (or would end).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Untrusted {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub entirely: bool,
    pub sessions: Vec<String>,
    pub disconnected: u32,
    pub watching: Vec<String>,
    pub driving: Vec<String>,
}
