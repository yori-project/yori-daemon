//! Typed holder checks for direct private launches.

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
    /// Display command.
    pub command: String,
    /// Direct executable followed by literal arguments; no fallback shell.
    pub argv: Vec<String>,
    /// Absolute reviewed working directory.
    pub cwd: String,
    /// Launch environment.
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

/// Additional checks for a strict direct spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedSpawn {
    /// Source process that must still match.
    pub source: SourceProcessCheck,
    /// Pinned working-directory identity.
    pub directory: DirectoryIdentity,
    /// Installed executable identity.
    pub command: InstalledCommandCheck,
    /// Fork-only source launch observation.
    pub fork_observation: Option<Fingerprint>,
}
