//! Run folders: every
//! run of a scenario gets its own folder `<root>/<id>/<timestamp>/`. A
//! failed run's is its failure report; a passing run's holds its
//! `story.md` and its one-line `summary.txt`. The last [`REPORTS_KEPT`]
//! failures and the last [`PASSES_KEPT`] passes are kept per id, each
//! counted on its own (see [`Kind`]).
//!
//! A folder is written into a hidden `.writing-…` folder next to the
//! others and renamed into place when it is complete, so pruning (which
//! only looks at finished folders) never deletes one that is still being
//! written, and runs of the same id in parallel never share a folder. The
//! folder is named after the time it was renamed into place, so "the last
//! five" are the last five to finish, and every prune that runs after a
//! rename sees it: when runs finish together, the last prune leaves
//! exactly the five newest.
//! The layout and `report.json`'s schema are documented in
//! docs/engineering/scenarios.md ("When a scenario fails").

mod folders;
mod home_copy;
mod machine;
mod net;
mod person;
pub(crate) mod stamp;
mod steps;

use folders::{prune, publish};
use machine::{MachineJson, write_machine};
use net::NetJson;
use person::{PersonJson, write_person};
use stamp::Stamp;
use steps::{FailedStepJson, StepJson, failed_step};

use crate::run::{Outcome, Scenario};
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Failure reports kept per scenario id.
pub const REPORTS_KEPT: usize = 5;

/// Passing runs' folders kept per scenario id. Counted apart from failures, so
/// the passes of a `--repeat 20` never prune the failure you need. To keep the
/// last runs of either kind together instead, make [`Kind::counts`] say yes to
/// both.
pub const PASSES_KEPT: usize = 5;

/// A passing run's one-line summary, in its folder beside its `story.md`.
pub const PASS_SUMMARY: &str = "summary.txt";

/// Files that earlier versions shared between the runs of an id, in
/// `<root>/<id>/`. Every run removes them, so nobody reads a story that
/// isn't any recent run's.
const OLD_SHARED: [&str; 2] = ["story.md", "last-pass.txt"];

/// Which kind of run a finished folder holds, which decides how many are
/// kept and which folders a prune counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A failure report: has `report.json`.
    Failure,
    /// A pass: has [`PASS_SUMMARY`] and no `report.json`.
    Pass,
}

impl Kind {
    /// How many of this kind are kept per id.
    fn kept(self) -> usize {
        match self {
            Kind::Failure => REPORTS_KEPT,
            Kind::Pass => PASSES_KEPT,
        }
    }

    /// Whether a prune of this kind counts (and may delete) the finished
    /// folder `dir`. Anything else, a folder still being written among
    /// them, is never touched.
    fn counts(self, dir: &Path) -> bool {
        let report = dir.join("report.json").is_file();
        match self {
            Kind::Failure => report,
            Kind::Pass => !report && dir.join(PASS_SUMMARY).is_file(),
        }
    }
}

/// `report.json`'s `schema`. Bumped when a field changes meaning or goes
/// away; new fields don't bump it.
pub const REPORT_SCHEMA: u32 = 1;

/// How much of a machine's home is copied into a report.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// A file bigger than this isn't copied (`daemon.log` keeps its last
    /// this-many bytes instead).
    file: u64,
    /// At most this much of one home.
    home: u64,
    /// At most this many files and folders of one home.
    entries: usize,
    /// Folders deeper than this inside a home aren't copied.
    depth: usize,
}

const LIMITS: Limits = Limits { file: 4 << 20, home: 32 << 20, entries: 2_000, depth: 16 };

/// File and folder names in a report are at most this many bytes (before
/// a `-2` for a repeat), well inside every filesystem's limit.
const MAX_NAME: usize = 64;

/// Distinguishes the staging folders of reports written by this process.
static WRITING: AtomicU64 = AtomicU64::new(0);

/// Write the report of the failed run `o`, which started at `started`,
/// under `root`, and prune old reports of its id. Every machine's home
/// must still be on disk. Returns the report folder.
pub(crate) fn write_failure(root: &Path, s: &Scenario, o: &Outcome, started: SystemTime) -> Result<PathBuf> {
    write_failure_with(root, s, o, started, publish)
}

/// [`write_failure`], publishing the finished staging folder with `publish`.
fn write_failure_with(
    root: &Path,
    s: &Scenario,
    o: &Outcome,
    started: SystemTime,
    publish: impl FnOnce(&Path, &Path, &str) -> Result<PathBuf>,
) -> Result<PathBuf> {
    write_run(root, o.id, started, Kind::Failure, |stage| fill(stage, s, o, started), publish)
}

/// Write the folder of the passing run `o`, which started at `started`,
/// under `root`: its `story.md` and its one-line [`PASS_SUMMARY`]. Then
/// prune old passes of its id. Returns the folder.
pub(crate) fn write_pass(root: &Path, o: &Outcome, started: SystemTime) -> Result<PathBuf> {
    write_pass_with(root, o, started, publish)
}

/// [`write_pass`], publishing the finished staging folder with `publish`.
fn write_pass_with(
    root: &Path,
    o: &Outcome,
    started: SystemTime,
    publish: impl FnOnce(&Path, &Path, &str) -> Result<PathBuf>,
) -> Result<PathBuf> {
    let line = format!("{} pass {} {} {:.3} s\n", Stamp::of(started).rfc3339(), o.id, o.name, o.took.as_secs_f64());
    let fill = |stage: &Path| {
        write(&stage.join("story.md"), o.story.as_bytes())?;
        write(&stage.join(PASS_SUMMARY), line.as_bytes())
    };
    write_run(root, o.id, started, Kind::Pass, fill, publish)
}

/// Make a private staging folder in `<root>/<id>/`, `fill` it, `publish`
/// it under the time it finished, and prune old folders of its `kind`.
/// A folder that can't be filled or published is removed.
fn write_run(
    root: &Path,
    id: &str,
    started: SystemTime,
    kind: Kind,
    fill: impl FnOnce(&Path) -> Result<()>,
    publish: impl FnOnce(&Path, &Path, &str) -> Result<PathBuf>,
) -> Result<PathBuf> {
    let id_dir = root.join(file_name(id));
    fs::create_dir_all(&id_dir).with_context(|| format!("making {}", id_dir.display()))?;
    for old in OLD_SHARED {
        // Usually not there; another run may have just removed it.
        let _ = fs::remove_file(id_dir.join(old));
    }
    let n = WRITING.fetch_add(1, Ordering::Relaxed);
    let stage = id_dir.join(format!(".writing-{}-{}-{n}", Stamp::of(started).folder(), std::process::id()));
    make_dir(&stage).with_context(|| format!("making {}", stage.display()))?;
    let written = fill(&stage).and_then(|()| publish(&stage, &id_dir, &Stamp::of(SystemTime::now()).folder()));
    match written {
        Ok(dir) => {
            prune(&id_dir, kind, kind.kept());
            Ok(dir)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            Err(e)
        }
    }
}

/// Write everything into the (empty, private) staging folder `dir`.
/// `story.md` and `report.json` are always written; a person's or a
/// machine's file that can't be is listed in `report.json`'s `skipped`
/// instead, and the rest of the report is still written.
fn fill(dir: &Path, s: &Scenario, o: &Outcome, started: SystemTime) -> Result<()> {
    let t = &o.transcript;
    write(&dir.join("story.md"), o.story.as_bytes())?;
    let mut files = Files { dir, skipped: Vec::new() };
    // Top-level names: the two files, then a folder per person, then per machine.
    let mut used: BTreeSet<String> = ["report.json", "story.md"].map(String::from).into();
    let people: Vec<PersonJson> =
        t.people.iter().map(|p| write_person(&mut files, p, unique(&mut used, &p.name))).collect();
    let machines: Vec<MachineJson> =
        t.machines.iter().map(|m| write_machine(&mut files, m, unique(&mut used, &m.name))).collect();

    let steps: Vec<StepJson> = t.steps.iter().enumerate().map(|(i, s)| StepJson::of(i, s)).collect();
    let report = ReportJson {
        schema: REPORT_SCHEMA,
        id: o.id,
        name: o.name,
        story: s.story,
        passed: o.passed,
        started_at: Stamp::of(started).rfc3339(),
        seconds: seconds(o.took),
        failure: o.failure.as_deref().unwrap_or_default(),
        failed_step: failed_step(&t.steps),
        steps,
        people,
        machines,
        net: NetJson::of(&t.net),
        programs: &t.programs,
        skipped: files.skipped,
    };
    let json = serde_json::to_string_pretty(&report).context("writing report.json")?;
    write(&dir.join("report.json"), format!("{json}\n").as_bytes())
}

/// The files of one report as they're written, and those that couldn't be.
struct Files<'a> {
    dir: &'a Path,
    /// Paths relative to the report folder, with why.
    skipped: Vec<SkippedJson>,
}

impl Files<'_> {
    /// Make the private folder `rel`; whether it was made.
    fn folder(&mut self, rel: &str) -> bool {
        match make_dir(&self.dir.join(rel)) {
            Ok(()) => true,
            Err(e) => {
                self.skipped.push(SkippedJson { path: rel.into(), why: format!("couldn't be made: {e}") });
                false
            }
        }
    }

    /// Write the file `rel`, in `folder` if that was made: its path, or
    /// `None` with why in `skipped`.
    fn file(&mut self, folder_made: bool, rel: String, bytes: &[u8]) -> Option<String> {
        if !folder_made {
            self.skipped.push(SkippedJson { path: rel, why: "its folder couldn't be made".into() });
            return None;
        }
        match write(&self.dir.join(&rel), bytes) {
            Ok(()) => Some(rel),
            Err(e) => {
                let why = e.root_cause().to_string();
                self.skipped.push(SkippedJson { path: rel, why: format!("couldn't be written: {why}") });
                None
            }
        }
    }
}

/// A new folder only its owner can open, like the homes it holds copies of.
fn make_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// A new file only its owner can read: homes are private, and so are
/// copies of them.
fn create(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    create(path).and_then(|mut f| f.write_all(bytes)).with_context(|| format!("writing {}", path.display()))
}

/// A unique, safe file name for `name` among `used` (which holds names
/// in lower case): [`file_name`], and a repeat gets `-2`, `-3`… A repeat
/// ignores case, so `Pair` and `pair` don't share a file where the
/// filesystem ignores case (macOS).
fn unique(used: &mut BTreeSet<String>, name: &str) -> String {
    let base = file_name(name);
    let mut pick = base.clone();
    let mut n = 1;
    while !used.insert(pick.to_ascii_lowercase()) {
        n += 1;
        pick = format!("{base}-{n}");
    }
    pick
}

/// `name` as a safe file name: anything but letters, digits, `.`, `_` and
/// `-` becomes `_`, it never starts with `.`, and a name longer than
/// [`MAX_NAME`] bytes is cut short and ends with a hash of the whole name,
/// so two long names that start the same stay apart.
fn file_name(name: &str) -> String {
    let safe: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let safe = if safe.is_empty() || safe.starts_with('.') { format!("_{safe}") } else { safe };
    if safe.len() <= MAX_NAME {
        return safe;
    }
    // `safe` is ASCII, so any byte index is a character boundary.
    format!("{}-{:08x}", &safe[..MAX_NAME - 9], fnv1a(name.as_bytes()))
}

/// FNV-1a, 32 bits: a short hash that is the same on every run and machine.
fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

/// Seconds, to the millisecond.
fn seconds(d: Duration) -> f64 {
    d.as_millis() as f64 / 1000.0
}

// report.json, as documented in docs/engineering/scenarios.md.

#[derive(Serialize)]
struct ReportJson<'a> {
    schema: u32,
    id: &'a str,
    name: &'a str,
    story: &'a str,
    passed: bool,
    started_at: String,
    seconds: f64,
    failure: &'a str,
    failed_step: Option<FailedStepJson>,
    steps: Vec<StepJson>,
    people: Vec<PersonJson>,
    machines: Vec<MachineJson>,
    net: NetJson,
    /// Each program the run used: its name, version and where it came from.
    programs: &'a [crate::runner::programs::ProgramRecord],
    /// Report files that couldn't be written, relative to the report folder.
    skipped: Vec<SkippedJson>,
}

#[derive(Serialize)]
struct SkippedJson {
    path: String,
    why: String,
}

#[cfg(test)]
mod tests;
