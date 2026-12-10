//! Whether a successor may take over: every running holder in a major it
//! speaks, every file on disk in a file major it reads and needing no
//! feature it lacks. Each would otherwise lose terminals or data, so none
//! yields to `--force`. Release order decides nothing: an earlier release
//! of the major may take over.

use std::path::PathBuf;
use yori_proto::Successor;
use yori_proto::keeping::OnDisk;

/// A holder running terminals now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningHolder {
    pub major: HolderMajor,
    /// Its terminals' addresses.
    pub terminals: Vec<String>,
}

/// The protocol major a holder speaks, as far as this daemon can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HolderMajor {
    Told(u32),
    /// The holder on `socket` doesn't answer, and what says its major
    /// can't be read: why.
    Untold {
        socket: PathBuf,
        why: String,
    },
}

/// A file on disk, of a kind this build knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileFound {
    pub path: PathBuf,
    pub kind: String,
    pub on_disk: OnDisk,
}

/// Why `successor` may not take over, every reason named: none when it
/// may.
pub(crate) fn refused(successor: &Successor, holders: &[RunningHolder], files: &[FileFound]) -> Option<String> {
    let reasons: Vec<String> = holders
        .iter()
        .filter_map(|holder| holder_refused(successor, holder))
        .chain(files.iter().filter_map(|file| file_refused(successor, file)))
        .collect();
    if reasons.is_empty() {
        return None;
    }
    Some(format!("{successor} can't take over: {}", reasons.join("; ")))
}

/// A holder whose major the successor doesn't speak, or whose major
/// can't be told: its terminals would be lost to it.
fn holder_refused(successor: &Successor, holder: &RunningHolder) -> Option<String> {
    if holder.terminals.is_empty() {
        return None;
    }
    let terminals = holder.terminals.join(", ");
    match &holder.major {
        HolderMajor::Told(major) if u8::try_from(*major).is_ok_and(|m| successor.holder_majors.contains(&m)) => None,
        HolderMajor::Told(major) => Some(format!(
            "a holder of protocol major {major}, which it doesn't speak, runs {terminals}: end them first"
        )),
        HolderMajor::Untold { socket, why } => Some(format!(
            "the holder on {}, whose protocol major can't be told ({why}), runs {terminals}: end them first",
            socket.display()
        )),
    }
}

/// A file in a major the successor doesn't read for its kind, or needing
/// features it lacks: it would leave the file alone.
fn file_refused(successor: &Successor, file: &FileFound) -> Option<String> {
    let path = file.path.display();
    let (kind, major) = (&file.kind, file.on_disk.major);
    let Some(reading) = successor.reading(kind).filter(|reading| reading.majors.contains(&major)) else {
        return Some(format!("{path} ({kind} file) is in file major {major}, which it doesn't read"));
    };
    let lacking: Vec<&str> = file
        .on_disk
        .required
        .iter()
        .filter(|feature| !reading.features.contains(feature))
        .map(String::as_str)
        .collect();
    if lacking.is_empty() {
        return None;
    }
    Some(format!("{path} ({kind} file) needs features it lacks: {}", lacking.join(", ")))
}

#[cfg(test)]
mod tests;
