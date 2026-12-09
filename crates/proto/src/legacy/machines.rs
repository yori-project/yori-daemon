//! The machines this home dials, as the daemon lists them.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::letter;
use super::relay;
use super::{Fingerprint, Gives};
use serde::{Deserialize, Serialize};

/// What a client of this home tells of a machine it holds a connection to
/// (`ClientMsg::ReachedMachine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReachKind {
    GotIn,
    Answering,
    Ended,
}

/// A machine this home dials (the reply to `Machines`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    pub addresses: Vec<String>,
    pub gives: Gives,
    pub since: u64,
    pub refused: Option<MachineRefused>,
    pub ssh: Option<SshAddress>,
    pub seen_ago: Option<u64>,
    pub relay: Option<Result<relay::MachineRelay, relay::NoRelay>>,
    pub let_in: Vec<letter::Letter>,
}

/// An SSH address: where ssh goes, as a person typed it
/// (`alice@build`, or a `Host` name of the ssh config), and the port, only
/// when one was given (ssh's config decides it otherwise).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshAddress {
    pub address: String,
    pub port: Option<u16>,
}

/// What a machine said when it refused this home's key (`MachineInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRefused {
    pub why: String,
    pub since: u64,
}
