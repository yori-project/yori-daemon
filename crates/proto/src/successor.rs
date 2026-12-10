//! The build a hand-over asks to take over, as its own `yori restart`
//! says it: everything it speaks and reads, which the running daemon
//! checks before anything changes. Release order decides nothing: an
//! earlier release of the major may take over.

use serde::{Deserialize, Serialize};

/// The most items a successor's list holds: kinds of file, majors of
/// each, features of each. Far more than a build has.
pub const MAX_SUCCESSOR_LIST: usize = 256;

/// The longest a successor's text is, in bytes: its release, its build,
/// a kind's name, a feature.
pub const MAX_SUCCESSOR_TEXT: usize = 64;

/// The build that would take over, and everything it speaks and reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Successor {
    /// Its release, `0.1.2`.
    pub release: String,
    /// The hash of its binary.
    pub build: String,
    /// The client protocol majors it speaks, legacy's 0 among them.
    pub protocol_majors: Vec<u8>,
    /// The holder protocol majors its daemon speaks, legacy's 0 among
    /// them: a running holder of any other keeps the hand-over from
    /// happening.
    pub holder_majors: Vec<u8>,
    /// Each kind of file it reads, a kind at most once.
    pub files: Vec<FileReading>,
}

/// What a build reads of one kind of file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReading {
    /// The kind, as its schema names it (`sessions`, `history`, `trust`).
    pub kind: String,
    /// The file majors it reads, legacy's numbers among them.
    pub majors: Vec<u32>,
    /// The features of the kind it knows: a file requiring any other is
    /// one it would leave alone.
    pub features: Vec<String>,
}

impl Successor {
    /// What it reads of `kind`, if it reads any file of it.
    pub fn reading(&self, kind: &str) -> Option<&FileReading> {
        self.files.iter().find(|f| f.kind == kind)
    }
}

impl std::fmt::Display for Successor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (build {})", self.release, self.build)
    }
}
