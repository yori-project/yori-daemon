//! What `Status` answers: the daemon's build, holders and limits.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::holder::ProcessCap;
use serde::{Deserialize, Serialize};

/// What a build of Yori is, for handing over between builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    pub version: String,
    pub build: String,
    pub generation: u32,
    pub holder_revision: u32,
    pub state_format: u32,
}

/// The state format a status in legacy says this build reads: 0.1.1's,
/// which this build reads too.
pub const STATE_FORMAT: u32 = 15;

/// The reply to `Status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub build: BuildInfo,
    pub pid: u32,
    pub holders: Vec<HolderInfo>,
    pub terminals: Vec<TerminalStatus>,
    pub lost: Vec<String>,
    pub ended: Vec<EndedTerminal>,
}

/// A terminal whose program ended while no daemon was running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedTerminal {
    pub name: String,
    pub code: Option<u32>,
}

/// One holder process the daemon knows of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderInfo {
    pub build: String,
    pub version: String,
    pub generation: u32,
    pub revision: u32,
    pub pid: Option<u32>,
    pub terminals: u32,
    pub current: bool,
    pub problem: Option<String>,
}

/// One terminal in `DaemonStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalStatus {
    pub name: String,
    pub holder: String,
    pub approximate: Option<String>,
    pub unreachable: bool,
}

/// The limits a daemon's terminals run under (version 3, after `Status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsStatus {
    pub memory: MemoryGuard,
    pub holders: Vec<HolderLimits>,
    pub terminals: Vec<TerminalLimit>,
}

/// The memory guard: one systemd slice that every holder and terminal (and
/// the daemon, when it was started in a scope) runs in, capped as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryGuard {
    Slice { slice: String, max: u64, ram: u64 },
    None { why: String },
}

/// One holder's cap for new terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderLimits {
    pub build: String,
    pub pid: Option<u32>,
    pub cap: Option<ProcessCap>,
}

/// One terminal's process cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLimit {
    pub name: String,
    pub cap: Option<ProcessCap>,
    pub hit: bool,
}
