//! A machine's part of a report: its home copied into its folder, and its
//! entry in report.json.

use super::home_copy::HomeCopy;
use super::{Files, LIMITS, SkippedJson};
use crate::Mode;
use crate::transcript::MachineRecord;
use serde::Serialize;
use std::path::Path;

/// A machine's folder: its home, copied, which has `daemon.log` in
/// process mode.
pub(super) fn write_machine(files: &mut Files, m: &MachineRecord, folder: String) -> MachineJson {
    let made = files.folder(&folder);
    let at = files.dir.join(&folder);
    let mut copy = HomeCopy::new(LIMITS);
    if !made {
        copy.skip("", "the machine's folder in the report couldn't be made".into());
    } else if m.home.is_dir() {
        copy.tree(&m.home, &at, Path::new(""), 0);
    } else {
        copy.skip("", format!("the home {} was already gone", m.home.display()));
    }
    let daemon_log = m
        .log
        .as_ref()
        .filter(|_| made)
        .and_then(|log| log.strip_prefix(&m.home).ok())
        .filter(|rel| at.join(rel).is_file())
        .map(|rel| format!("{folder}/{}", rel.display()));
    MachineJson {
        name: m.name.clone(),
        mode: match m.mode {
            Mode::Process => "process",
            Mode::Added(kind) => kind,
        },
        dir: made.then_some(folder),
        daemon_log,
        skipped: copy.skipped,
    }
}

#[derive(Serialize)]
pub(super) struct MachineJson {
    name: String,
    mode: &'static str,
    dir: Option<String>,
    daemon_log: Option<String>,
    skipped: Vec<SkippedJson>,
}
