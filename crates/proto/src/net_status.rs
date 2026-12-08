//! How this machine is reached: its connections and direct paths.

use crate::{Fingerprint, MemberSession, shape};
use serde::{Deserialize, Serialize};

/// The reply to `Net`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetStatus {
    /// The addresses it listens on; none if it doesn't listen.
    pub listening: Vec<String>,
    /// Why it doesn't listen, if it doesn't.
    pub not_listening: Option<String>,
    /// What it couldn't use, each saying what it did instead: a setting in
    /// `config.toml` ignored, a key or trust store it can't read.
    pub problems: Vec<String>,
    /// Each connection that reached it over the network.
    pub connections: Vec<NetConnection>,
    /// Whether it goes direct to the machines it reaches through a relay
    /// (the owner's answer of 2026-11-24).
    /// [`RELAY_SINCE`](crate::RELAY_SINCE), in the other side's shape.
    #[serde(default, skip_serializing_if = "shape::before_relay", deserialize_with = "shape::since_relay")]
    pub direct_paths: DirectPaths,
}

/// Whether a machine goes direct to the machines it reaches through a
/// relay, as its daemon knows (D27): a fact only it has, never guessed by
/// a client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DirectPaths {
    /// On: a session through a relay goes direct where a path answers.
    #[default]
    On,
    /// Off, because this machine's networks can't be read: it goes through
    /// its relays alone, from sockets whose source the system chooses,
    /// telling no address and pinging none, and notices a move only when a
    /// relay stops answering. On again once they can be read.
    OffNetworksUnreadable,
}

/// One network connection, in [`NetStatus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetConnection {
    /// Its member id.
    pub member: u64,
    /// Where it came from (`127.0.0.1:52011`, `[2001:db8::7]:4710`).
    pub address: String,
    /// Its round trip now, in microseconds, as the transport measures it.
    pub rtt_us: u64,
    /// The name its key has here.
    pub name: String,
    pub fingerprint: Fingerprint,
    /// What its key gives it: Owner of this machine, or roles in these
    /// sessions.
    pub owner: bool,
    pub sessions: Vec<MemberSession>,
}
