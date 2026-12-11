//! How each of the daemon's state files is being written: one write at a
//! time, whether one is due, whether it is the daemon's to write at all
//! (sealed by a hand-over, left alone as a later release's), and what the
//! file held that this release doesn't understand, which each write carries.

use crate::{state, structure};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// Every state file's writing.
#[derive(Default)]
pub(crate) struct StateFiles {
    /// `state/terminals.state`: the running terminals' records.
    pub(crate) records: RecordsFile,
    /// `state/sessions.state`.
    pub(crate) sessions: SessionsFile,
    /// `state/structure.state`.
    pub(crate) structure: StructureFile,
    /// `state/restart.state`.
    pub(crate) restart: RestartFile,
}

/// `state/terminals.state`'s writing.
#[derive(Default)]
pub(crate) struct RecordsFile {
    /// One write at a time, each of the newest records.
    pub(crate) writing: Mutex<()>,
    /// What each person has seen changed since the records were last
    /// written for it (`Daemon::save_seen`), and whether a writer for it is
    /// queued or writing: many raises at once are one write.
    pub(crate) seen_owed: AtomicBool,
    pub(crate) seen_writing: AtomicBool,
    /// It is of a newer file major, needs a feature this release lacks, or
    /// is a damaged one that couldn't be moved aside: never written over.
    pub(crate) left_alone: AtomicBool,
    /// What it had that this release doesn't understand, which each write
    /// of it carries.
    pub(crate) kept: Mutex<state::TerminalsKept>,
    /// This daemon handed over and wrote it for the last time: the next
    /// daemon owns it, so nothing more is written to it.
    pub(crate) sealed: AtomicBool,
}

/// `state/sessions.state`'s writing.
#[derive(Default)]
pub(crate) struct SessionsFile {
    /// One write at a time, each of the newest sessions.
    pub(crate) writing: Mutex<()>,
    /// A write is on its way and will write the newest: another change
    /// meanwhile needs no write of its own.
    pub(crate) due: AtomicBool,
    /// This daemon handed over and wrote it for the last time: the next
    /// daemon owns it, so nothing more is written to it.
    pub(crate) sealed: AtomicBool,
    /// It is of a newer file major, needs a feature this release lacks, or
    /// is a damaged one that couldn't be moved aside: never written over.
    pub(crate) left_alone: AtomicBool,
    /// What it had that this release doesn't understand, which each write
    /// of it carries.
    pub(crate) kept: Mutex<state::SessionsKept>,
    /// It is a later release's, left alone as this daemon started: which
    /// sessions are there isn't known ([`crate::Daemon::sessions_there`]),
    /// nor which exited terminals its screens in `state/screens/` belong
    /// to, so none is pruned.
    pub(crate) of_a_later_release: AtomicBool,
}

/// `state/structure.state`'s writing.
#[derive(Default)]
pub(crate) struct StructureFile {
    /// One write at a time, each of the newest structure, carrying what the
    /// file last read or written held that this release doesn't
    /// understand (none before a file is read).
    pub(crate) writing: Mutex<Option<structure::body::KeptStructure>>,
    /// A write is on its way and will write the newest.
    pub(crate) due: AtomicBool,
    /// This daemon handed over and wrote it for the last time: the next
    /// daemon owns it.
    pub(crate) sealed: AtomicBool,
    /// It is a later release's, needs a feature this build lacks, or is a
    /// damaged one that couldn't be moved aside: never written over, and
    /// every edit refused.
    pub(crate) left_alone: AtomicBool,
}

/// `state/restart.state`'s writing.
#[derive(Default)]
pub(crate) struct RestartFile {
    /// It is of a newer file major, or needs a feature this release lacks:
    /// written over only by a hand-over, which describes the terminals
    /// running then.
    pub(crate) left_alone: AtomicBool,
    /// What it had that this release doesn't understand, which each write
    /// of it carries.
    pub(crate) kept: Mutex<state::RestartKept>,
}
