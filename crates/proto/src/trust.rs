//! Device keys and who the trust store lets in.

use crate::Role;
use serde::{Deserialize, Serialize};

/// A device key's **fingerprint**: the first 8 bytes of
/// SHA-256 over a fixed label and the 32-byte public key (`yori_net`
/// computes it), shown as 16 hex digits in four groups (`4f2c 91d0 77ab
/// a91e`), or first and last four where space is tight (`4f2c…a91e`). A
/// label people compare and type; it never authenticates anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub [u8; 8]);

impl Fingerprint {
    /// Its 16 hex digits, without spaces: `4f2c91d077aba91e`.
    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// First and last four hex digits: `4f2c…a91e`.
    pub fn short(&self) -> String {
        let hex = self.hex();
        format!("{}…{}", &hex[..4], &hex[12..])
    }
}

impl std::fmt::Display for Fingerprint {
    /// `4f2c 91d0 77ab a91e`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hex = self.hex();
        write!(f, "{} {} {} {}", &hex[..4], &hex[4..8], &hex[8..12], &hex[12..])
    }
}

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
    /// Owners of this machine: its owner's own paired devices.
    pub devices: Vec<TrustedDevice>,
    /// People with roles in some sessions.
    pub members: Vec<TrustedMember>,
}

/// A device trusted as an Owner of this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// Its name here: a label, unique among those who may connect here.
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub added: Added,
    /// When it was added, in seconds since 1970.
    pub since: u64,
    /// When it last connected, in seconds since 1970, if it has.
    pub last_seen: Option<u64>,
}

/// How a device came to be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Added {
    /// Paired, matching a code on both screens.
    Pair,
    /// Added on this machine (`yori trust add`, what the SSH bootstrap runs).
    Ssh,
}

/// Someone with a role in some sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedMember {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    /// When they were first let in, in seconds since 1970.
    pub since: u64,
    pub sessions: Vec<MemberSession>,
}

/// A role in one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberSession {
    pub session: u64,
    /// Its name, while it has terminals listed.
    pub name: Option<String>,
    pub role: Role,
}

/// The reply to `Untrust`: who, and what ended (or would end).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Untrusted {
    pub name: String,
    pub fingerprint: Fingerprint,
    /// The key itself, so a removal after a `check` names exactly the key
    /// the check found.
    pub key: [u8; 32],
    /// Nothing is left of it here: its key may no longer connect.
    pub entirely: bool,
    /// The sessions it lost its role in.
    pub sessions: Vec<String>,
    /// How many of its connections were closed, having nothing left.
    pub disconnected: u32,
    /// The terminals it had attached where it lost its role (their
    /// channels closed), and those of them it drove.
    pub watching: Vec<String>,
    pub driving: Vec<String>,
}
