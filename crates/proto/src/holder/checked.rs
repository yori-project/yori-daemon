//! Typed holder checks for direct private launches and one-shot PTY paste.

use crate::agent_handover::{Refusal, ReviewedBrief};
use std::fmt;

/// Invalid fixed-size binding length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidFingerprint;

/// Fixed-size observation equality binding, never an authorization token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Read exactly 32 bytes; variable length bindings are invalid.
    pub fn read(bytes: &[u8]) -> Result<Self, InvalidFingerprint> {
        bytes.try_into().map(Self).map_err(|_| InvalidFingerprint)
    }

    /// The canonical wire bytes.
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Fingerprint([redacted])")
    }
}

/// Ordinary spawn parameters, carried inside the checked operation.
#[derive(Clone, PartialEq, Eq)]
pub struct Spawn {
    /// Holder-local destination ID.
    pub id: u64,
    /// Public terminal address.
    pub name: String,
    /// Display command, without any handover brief.
    pub command: String,
    /// Direct executable followed by literal arguments; no fallback shell.
    pub argv: Vec<String>,
    /// Absolute reviewed working directory.
    pub cwd: String,
    /// Launch environment without any handover brief.
    pub env: Vec<(String, String)>,
    /// Initial width.
    pub cols: u16,
    /// Initial height.
    pub rows: u16,
}

impl fmt::Debug for Spawn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Spawn([redacted])")
    }
}

/// Live source process facts, not inferred from reported status or prompt text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceProcessCheck {
    /// Source process session leader.
    pub session: u32,
    /// Session leader birth identity.
    pub session_started: u64,
    /// Current foreground group leader.
    pub group: u32,
    /// Foreground leader birth identity.
    pub started: u64,
    /// Canonical executable/image identity.
    pub image: Fingerprint,
}

/// Identity of the directory to open, compare and enter with fchdir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryIdentity {
    /// Filesystem device.
    pub device: u64,
    /// Directory inode.
    pub inode: u64,
}

/// Installed executable's filesystem facts, checked again before direct spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledCommandCheck {
    /// Executable filesystem device.
    pub device: u64,
    /// Executable inode.
    pub inode: u64,
    /// Executable byte length.
    pub length: u64,
    /// Nanosecond modification timestamp.
    pub modified: (i64, i64),
    /// Nanosecond metadata change timestamp.
    pub changed: (i64, i64),
    /// Executable mode bits.
    pub mode: u32,
}

/// Immutable origin created only by a checked handover spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverOrigin {
    /// Original client connection; not an authority supplied by a client request.
    pub caller: u64,
    /// Original reviewed source descriptor binding.
    pub source: Fingerprint,
}

/// Additional checks for a strict direct spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSpawn {
    /// Source process that must still match.
    pub source: SourceProcessCheck,
    /// Pinned working-directory identity.
    pub directory: DirectoryIdentity,
    /// Installed executable identity.
    pub command: InstalledCommandCheck,
    /// Fork-only source launch observation; absent for agent handover.
    pub fork_observation: Option<Fingerprint>,
    /// Present only when creating a one-shot handover destination.
    pub handover: Option<HandoverOrigin>,
}

/// One no-Enter paste admitted only when no other input is queued or in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPaste {
    /// Holder-link-local request ID, for cancellation and completion.
    pub request: u64,
    /// Exact holder terminal ID.
    pub terminal: u64,
    /// Immutable origin, also matched against the current transport claimant.
    pub origin: HandoverOrigin,
    /// Digest of the destination launch token; binding only, not authority.
    pub launch: Fingerprint,
    /// Output offset corresponding to the daemon's observed paste mode.
    pub observed_output: u64,
    /// Exact reviewed text, redacted from diagnostics.
    pub brief: ReviewedBrief,
}

/// Separate checked-write completion; never credits ordinary input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteResult {
    /// Complete framing and all brief bytes were written, with no added Enter.
    Complete { bytes_written: u32 },
    /// No write was attempted and the one-shot marker remains unused.
    Refused(Refusal),
    /// Write attempted, possibly partial; the one-shot marker is consumed.
    Incomplete { bytes_written: Option<u32> },
}
