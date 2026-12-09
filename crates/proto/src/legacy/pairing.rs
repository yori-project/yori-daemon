//! Pairing two machines, and the machines nearby.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Fingerprint;
use serde::{Deserialize, Serialize};

/// What a pairing's channel is (`Pairing`): this machine as the other
/// will know it, and for a window, how long it stays open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInfo {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub window_secs: Option<u32>,
    pub anywhere: Option<String>,
}

/// The code to compare (`PairCode`), and what the
/// pairing does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCode {
    pub attempt: u64,
    pub peer: PairPeer,
    pub both: bool,
    pub code: Code,
}

/// The other machine in a pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairPeer {
    pub name: String,
    pub user: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub address: String,
}

/// A pairing's six digits (`482913`): its `Debug` prints `[secret]`, so it
/// never reaches a log; shown only to the person comparing it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Code(pub String);

/// A code is a secret: never printed.
impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code([secret])")
    }
}

/// How one pairing attempt ended (`PairEnded`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairEnd {
    Paired { name: String, fingerprint: Fingerprint, let_in_by: Option<[u8; 32]> },
    Refused(String),
}

/// A machine announcing on the LAN (the reply to `Nearby`, and what a
/// watch's `NearbyFound` tells).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyMachine {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub addresses: Vec<String>,
    pub tag: Option<u16>,
}
