//! The programs a run uses, and where each comes from, as data from the
//! runner's end: a build a variable names, else one the end makes from its own
//! source or takes from a release ([`Origin`]). Each is said in every run's
//! story and report by its version: a fetched one by its signed version and
//! commit, any other by what its `--version` says.

use super::release::Release;
use crate::Scenario;
use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// A program a run uses.
pub struct Program {
    /// Its name, as the report says it: `yori`.
    pub name: &'static str,
    /// The variable that names a build of it to use, in place of the end's.
    pub named_by: &'static str,
    /// Whether the selected scenarios use it.
    pub needed: fn(&[&'static Scenario]) -> bool,
    /// Where it comes from when `named_by` is unset.
    pub origin: Origin,
    /// Use it, from now on in this process, at its path.
    pub used: fn(PathBuf),
}

/// Where a program comes from when no variable names a build of it.
pub enum Origin {
    /// Made from the end's own source: its path.
    Built(fn() -> Result<PathBuf>),
    /// Taken from a release, fetched and checked before any run.
    Released(Release),
}

impl Program {
    /// `yori`, which every run uses: the build `YORI_BIN` names, else
    /// `origin`'s (the daemon's end builds it from its own workspace,
    /// [`super::build_yori`]; the app's end takes a release).
    pub fn yori(origin: Origin) -> Program {
        Program { name: "yori", named_by: crate::YORI_BIN, needed: |_| true, origin, used: crate::use_yori }
    }
}

/// A program a run used, as its story and report say it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProgramRecord {
    /// Its name: `yori`.
    pub name: String,
    /// What its `--version` says (`yori 0.4.38 (a1b2c3d, local build)`),
    /// or, fetched, its signed version and commit (`yori 0.4.38 a1b2c3d…`).
    pub version: String,
    /// Where it came from: `built here`, the variable that named it, or the
    /// release it was fetched from.
    pub from: String,
}

/// The programs this process's runs use, once its runner has them ready.
static PREPARED: OnceLock<Vec<ProgramRecord>> = OnceLock::new();

/// Ready each of `programs` the `scenarios` use: the build its variable
/// names, which must be an executable file, else the end's own build. Their
/// paths by name, and their versions kept for every run's report.
pub fn prepare(programs: &[Program], scenarios: &[&'static Scenario]) -> Result<Vec<(&'static str, PathBuf)>> {
    let mut ready = Vec::new();
    let mut records = Vec::new();
    for program in programs.iter().filter(|program| (program.needed)(scenarios)) {
        let (path, record) = had(program)?;
        (program.used)(path.clone());
        records.push(record);
        ready.push((program.name, path));
    }
    let _ = PREPARED.set(records);
    Ok(ready)
}

/// `program`, had as [`prepare`] says: its path, and how the report says it.
fn had(program: &Program) -> Result<(PathBuf, ProgramRecord)> {
    let record = |path: &Path, version: String, from: String| {
        (path.to_path_buf(), ProgramRecord { name: program.name.to_string(), version, from })
    };
    if let Some(named) = std::env::var_os(program.named_by) {
        let path = named_build(program.named_by, PathBuf::from(named))?;
        return Ok(record(&path, version_of(&path), program.named_by.to_string()));
    }
    match &program.origin {
        Origin::Built(built) => {
            let path = built()?;
            Ok(record(&path, version_of(&path), "built here".to_string()))
        }
        Origin::Released(release) => {
            let (path, fetched) = release.program()?;
            let signed = format!("{} {} {}", program.name, fetched.sums.version, fetched.sums.commit);
            Ok(record(&path, signed, release.said()))
        }
    }
}

/// What this process's runs use, as [`prepare`] found them: none for a
/// world built by hand, outside a runner.
pub(crate) fn prepared() -> &'static [ProgramRecord] {
    PREPARED.get().map_or(&[], Vec::as_slice)
}

/// `path`, which `var` names: it must be an executable file.
fn named_build(var: &str, path: PathBuf) -> Result<PathBuf> {
    if !super::builds::is_executable_file(&path) {
        bail!("{var} is {}, which isn't an executable file; nothing ran", path.display());
    }
    Ok(path)
}

/// The first line its `--version` says, or why there is none.
fn version_of(path: &Path) -> String {
    let said = Command::new(path).arg("--version").output().context("running it with --version");
    match said {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or_default().trim().to_string()
        }
        Ok(out) => format!("unknown: --version exited {}", out.status),
        Err(e) => format!("unknown: {e:#}"),
    }
}

#[cfg(test)]
mod tests;
