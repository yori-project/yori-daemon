//! The holder protocol: between a daemon and one of its holders.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]). Each side first sends a
//! [`Hello`]; after it, both speak [`ToHolder`] and [`FromHolder`] at the
//! lower of their two revisions. A revision only adds variants at the end,
//! so a variant's bytes are the same in every revision that has it: an
//! older holder is simply never sent, and never sends, those after its
//! revision's last.

use super::Program;
use super::framing::{frame_within, unframe_within};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// The holder protocol's generation in 0.1.1: a daemon speaks only to
/// holders of its own.
pub const GENERATION: u32 = 1;

/// 0.1.1's holder protocol revision, its newest.
pub const REVISION: u32 = 9;

/// The largest frame either side accepts, after its big-endian `u32`
/// length (as a client connection's, `LENGTH_BYTES`).
pub const MAX_FRAME: usize = 1 << 20;

/// `body` as a holder connection's frame: its length, then it. Refused
/// past [`MAX_FRAME`].
pub fn frame(body: &[u8]) -> Result<Vec<u8>> {
    frame_within(body, MAX_FRAME)
}

/// The body of the holder connection's frame that `bytes` start with,
/// and the bytes after it. Refused: a length past [`MAX_FRAME`], or fewer
/// bytes than it says.
pub fn unframe(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    unframe_within(bytes, MAX_FRAME)
}

/// The first frame each way. Its fields never change, in any generation,
/// so any two builds can always tell whether they speak the same protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub generation: u32,
    pub revision: u32,
    pub version: String,
    pub build: String,
    pub pid: u32,
    pub instance: u64,
}

/// Daemon → holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToHolder {
    Spawn {
        id: u64,
        name: String,
        command: String,
        argv: Option<Vec<String>>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
    },
    Input {
        id: u64,
        bytes: Vec<u8>,
    },
    Resize {
        id: u64,
        cols: u16,
        rows: u16,
    },
    Kill {
        id: u64,
    },
    Watch {
        id: u64,
        from: u64,
    },
    Forget {
        id: u64,
    },
    Retire,
    // Revision 2.
    Nudge {
        id: u64,
    },
    // Revision 4.
    Release {
        id: u64,
    },
    // Revision 5.
    Exec {
        id: u64,
        argv: Vec<String>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        stdin: bool,
    },
    EndInput {
        id: u64,
    },
}

/// Holder → daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHolder {
    Terminals(Vec<Held>),
    Spawned { id: u64, pid: u32 },
    SpawnFailed { id: u64, reason: String },
    Output { id: u64, at: u64, bytes: Vec<u8> },
    Exited { id: u64, code: Option<u32> },
    Busy,
    // Revision 3.
    Limits(Limits),
    Started(Started),
    // Revision 5.
    ExecOutput { id: u64, stderr: bool, bytes: Vec<u8> },
    ExecEnded { id: u64, code: Option<u32>, signal: Option<u32>, stdout_cut: bool, stderr_cut: bool },
    // Revision 6.
    Wrote { id: u64, bytes: u64 },
    // Revision 7.
    Program { id: u64, program: Option<Program> },
    // Revision 8.
    Folder { id: u64, folder: Option<String> },
    // Revision 9.
    StartedIn { started: Started, folder: Option<String> },
    StartedFolders(Vec<StartedFolder>),
}

/// The folder terminal `id`'s program started in (revision 9; `None`: not
/// UTF-8, or over `MAX_FOLDER`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedFolder {
    pub id: u64,
    pub folder: Option<String>,
}

/// A program that started (revision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub id: u64,
    pub pid: u32,
    pub started: Option<u64>,
    pub cgroup: Option<String>,
}

/// How a holder caps the processes of its terminals (revision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessCap {
    Cgroup { max: u32 },
    Rlimit { max: u64, why: String },
    None { why: String },
}

/// One terminal's cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLimits {
    pub id: u64,
    pub cap: ProcessCap,
    pub hit: bool,
}

/// A holder's limits: how it caps new terminals, and each terminal's cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub cap: ProcessCap,
    pub terminals: Vec<TerminalLimits>,
}

/// A terminal a holder has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub id: u64,
    pub name: String,
    pub command: String,
    pub pid: u32,
    pub cols: u16,
    pub rows: u16,
    pub start: u64,
    pub end: u64,
    pub exited: Option<Option<u32>>,
}
