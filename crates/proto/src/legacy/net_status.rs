//! How this machine is reached: its connections and direct paths.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{Fingerprint, MemberSession};
use serde::{Deserialize, Serialize};

/// The reply to `Net`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetStatus {
    pub listening: Vec<String>,
    pub not_listening: Option<String>,
    pub problems: Vec<String>,
    pub connections: Vec<NetConnection>,
    pub direct_paths: DirectPaths,
}

/// Whether a machine goes direct to the machines it reaches through a
/// relay, as its daemon knows (D27): a fact only it has, never guessed by
/// a client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DirectPaths {
    #[default]
    On,
    OffNetworksUnreadable,
}

/// One network connection, in `NetStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetConnection {
    pub member: u64,
    pub address: String,
    pub rtt_us: u64,
    pub name: String,
    pub fingerprint: Fingerprint,
    pub owner: bool,
    pub sessions: Vec<MemberSession>,
}
