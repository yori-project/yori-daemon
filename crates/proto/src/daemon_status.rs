//! What `Status` answers: the daemon's build, holders and limits.

use crate::ProcessCap;
use serde::{Deserialize, Serialize};
use yori_version::Made;

/// What a build of Yori is, for handing over between builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    /// The release version, `0.1.0`.
    pub version: String,
    /// Tells two builds of the same version apart: a hash of the binary.
    pub build: String,
    /// The holder protocol generation ([`holder::GENERATION`](crate::holder::GENERATION)). A daemon
    /// only speaks to holders of its own generation.
    pub generation: u32,
    /// The holder protocol revision within the generation ([`holder::REVISION`](crate::holder::REVISION)).
    pub holder_revision: u32,
    /// The format of the files in `YORI_HOME/state/`.
    pub state_format: u32,
}

impl std::fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (build {})", self.version, self.build)
    }
}

/// Which build a daemon is: its release, the hash of its binary, and how
/// it was made. The same in every major; legacy's numbers beside it
/// (holder generation and revision, state format) are filled where legacy
/// is said, and only there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// Its release, `0.1.2`.
    pub release: String,
    /// A hash of its binary, which tells two builds of one release apart.
    pub build: String,
    /// The commit it was built from and whether the release pipeline built
    /// it; [`Made::Unsaid`] from a daemon of 0.1.2, which says neither.
    pub made: Made,
}

impl Build {
    /// As people read it, by the one rule every build is shown by
    /// ([`Made::shown`]): `0.1.3 (a1b2c3d)`, `0.1.3 (a1b2c3d, local
    /// build)`, or the release alone when the build doesn't say.
    pub fn shown(&self) -> String {
        self.made.shown(&self.release)
    }
}

/// Its release and build id, `0.1.2 (build 0123456789ab)`: what `yori
/// holders` says of a running daemon, which `yori connect`'s probe reads
/// on another machine, so it never changes.
impl std::fmt::Display for Build {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (build {})", self.release, self.build)
    }
}

/// The reply to `Status`. Legacy says it as 0.1.1 did, without the files
/// left alone, which only major 1 carries: its bytes are legacy's own
/// type's ([`crate::legacy::DaemonStatus`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "crate::legacy::DaemonStatus", from = "crate::legacy::DaemonStatus")]
pub struct DaemonStatus {
    pub build: Build,
    pub pid: u32,
    pub holders: Vec<HolderInfo>,
    pub terminals: Vec<TerminalStatus>,
    /// Terminals lost since this daemon started: their holder stopped.
    pub lost: Vec<String>,
    /// Terminals whose program ended while no daemon was there to show it
    /// (during a restart), with the exit code if it had one.
    pub ended: Vec<EndedTerminal>,
    /// Each kind of file the daemon left as it was, never writing it, and
    /// why.
    pub left_alone: Vec<FileLeftAlone>,
    /// Each file the daemon found damaged as it started, and set aside.
    pub set_aside: Vec<FileSetAside>,
}

impl DaemonStatus {
    /// The files it says it didn't read, as the daemon tells them.
    pub fn files_not_read(&self) -> FilesNotRead {
        FilesNotRead { left_alone: self.left_alone.clone(), set_aside: self.set_aside.clone() }
    }
}

/// The files a daemon didn't read, as its status says them: told by
/// itself to an Owner of the machine whose client lists the capability
/// `files-not-read-news`, right after its welcome and whenever they
/// differ from what it last told that connection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FilesNotRead {
    pub left_alone: Vec<FileLeftAlone>,
    pub set_aside: Vec<FileSetAside>,
}

/// A file the daemon found damaged as it started (it couldn't be
/// decoded): moved aside, and what it held lost to this daemon. A damaged
/// sessions file's sessions have ended, but those whose terminals still
/// run, which come back through their records.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileSetAside {
    /// Its kind, as the file's schema names it (`sessions`, …).
    pub kind: String,
    /// Where its copy was moved; `None` when it couldn't be moved, and it
    /// is left as it is, never written.
    pub copy: Option<String>,
}

/// A kind of file the daemon left as it was, never written, and why.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct FileLeftAlone {
    /// Its kind, as the file's schema names it (`sessions`, `history`, …).
    pub kind: String,
    pub why: LeftAlone,
}

/// Why a file is left as it is: never written, since what it holds would
/// be lost.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub enum LeftAlone {
    /// It is in this file major, newer than this release reads.
    NewerMajor(u32),
    /// It requires these features, which this release lacks.
    Lacks(Vec<String>),
}

impl std::fmt::Display for LeftAlone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LeftAlone::NewerMajor(major) => write!(f, "it is in file major {major}, newer than this release reads"),
            LeftAlone::Lacks(features) => {
                write!(f, "it needs features this release lacks: {}", features.join(", "))
            }
        }
    }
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
    /// The build of the daemon version it belongs to.
    pub build: String,
    pub version: String,
    pub generation: u32,
    /// The holder protocol revision the two speak: the lower of theirs.
    pub revision: u32,
    pub pid: Option<u32>,
    pub terminals: u32,
    /// It belongs to this daemon's build: new terminals start in it.
    pub current: bool,
    /// Why the daemon can't speak to it. It is left running.
    pub problem: Option<String>,
}

/// One terminal in [`DaemonStatus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalStatus {
    /// Its address, `session/terminal`.
    pub name: String,
    /// The build of the holder it runs in.
    pub holder: String,
    /// Why its screen is approximate (see `ScreenApproximate`), if it is.
    pub approximate: Option<String>,
    /// Its holder stopped answering but still runs: the program may still
    /// run, but this daemon can't reach it until it restarts.
    pub unreachable: bool,
}

/// The limits a daemon's terminals run under (version 3, after `Status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsStatus {
    /// The memory guard for everything Yori runs, or why there is none.
    pub memory: MemoryGuard,
    /// How each holder caps its new terminals' processes.
    pub holders: Vec<HolderLimits>,
    /// Each terminal's process cap, and whether it was hit.
    pub terminals: Vec<TerminalLimit>,
}

/// The memory guard: one systemd slice that every holder and terminal (and
/// the daemon, when it was started in a scope) runs in, capped as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryGuard {
    /// `slice` may use at most `max` bytes of this machine's `ram`. Yori
    /// sets 80% of RAM when nothing else set a cap; a user's own setting
    /// for the slice is kept.
    Slice { slice: String, max: u64, ram: u64 },
    /// No guard, and why.
    None { why: String },
}

/// One holder's cap for new terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderLimits {
    pub build: String,
    pub pid: Option<u32>,
    /// `None`: it doesn't say (an older holder, or one that isn't answering).
    pub cap: Option<ProcessCap>,
}

/// One terminal's process cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLimit {
    pub name: String,
    /// `None`: its holder doesn't say (older, or not answering).
    pub cap: Option<ProcessCap>,
    /// Starting a process in it failed because of its cap, at least once.
    pub hit: bool,
}
