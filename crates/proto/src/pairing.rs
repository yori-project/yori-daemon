//! Pairing two machines, and the machines nearby.

use crate::{Fingerprint, shape};
use serde::{Deserialize, Serialize};

/// What a pairing's channel is (`Pairing`): this machine as the other
/// will know it, and for a window, how long it stays open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInfo {
    pub name: String,
    pub fingerprint: Fingerprint,
    /// A window: the seconds it stays open. `None` when this machine dials.
    pub window_secs: Option<u32>,
    /// A window opened for someone outside this machine's networks: the
    /// `y1:` address they pair with. [`RELAY_SINCE`](crate::RELAY_SINCE), in the other side's shape.
    #[serde(default, skip_serializing_if = "shape::before_relay", deserialize_with = "shape::since_relay")]
    pub anywhere: Option<String>,
}

/// The code to compare (`PairCode`), and what the
/// pairing does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCode {
    /// This attempt: what its `PairConfirm` names.
    pub attempt: u64,
    /// The other machine, as it says it is (its key as TLS proved it).
    pub peer: PairPeer,
    /// Both ways: each machine lets the other in as an owner.
    pub both: bool,
    pub code: Code,
}

/// The other machine in a pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairPeer {
    /// What it calls itself, and the user it runs as: labels.
    pub name: String,
    pub user: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    /// Where it was dialed, or where it dialed in from.
    pub address: String,
}

/// A pairing's six digits (`482913`): its `Debug` prints `[secret]`, so it
/// never reaches a log; shown only to the person comparing it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Code(pub String);

impl Code {
    /// As the screens show it: `482 · 913`.
    pub fn shown(&self) -> String {
        match self.0.len() {
            6 => format!("{} · {}", &self.0[..3], &self.0[3..]),
            _ => self.0.clone(),
        }
    }
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code([secret])")
    }
}

/// How one pairing attempt ended (`PairEnded`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairEnd {
    /// Paired: the other machine, as it is called here now, and the
    /// device that let this machine in there, as the other side named it
    /// (kept by the daemon already; none from a side that named none: a
    /// dialer without `both`). `let_in_by` is chat's version
    /// ([`CHAT_SINCE`](crate::CHAT_SINCE)), in the other side's shape.
    Paired {
        name: String,
        fingerprint: Fingerprint,
        #[serde(default, skip_serializing_if = "shape::before_chat", deserialize_with = "shape::since_chat")]
        let_in_by: Option<[u8; 32]>,
    },
    /// Not paired, and why: nothing was recorded.
    Refused(String),
}

/// A machine announcing on the LAN (the reply to `Nearby`, and what a
/// watch's `NearbyFound` tells).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyMachine {
    pub name: String,
    pub fingerprint: Fingerprint,
    /// Where to dial it (`ip:port`).
    pub addresses: Vec<String>,
    /// A live key code's tag, if it announces one.
    pub tag: Option<u16>,
}
