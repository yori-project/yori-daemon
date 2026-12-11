//! Which build a `yori` binary is and which one its daemon runs, as `yori`
//! says them: `--version`'s line after the version (`build 1a2b3c4d5e6f`,
//! from 0.1.3 on), and the daemon line of `yori holders` (`daemon 0.1.3
//! (build 1a2b3c4d5e6f) (pid 7)`). The harness's core checks a daemon runs
//! the build it was given by these alone, so every end checks it alike.

use anyhow::{Result, bail};

/// What a `yori --version`'s output says of its binary's build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BuildLine {
    /// Its build id.
    Said(String),
    /// It couldn't work its build out, and why.
    Unknown(String),
    /// No such line: a build from before 0.1.3, which says only its
    /// version.
    Absent,
}

/// How a daemon was checked to run the build it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Checked {
    /// Its daemon runs the build id the binary says.
    ByItsDaemon,
    /// The binary says no build id (one before 0.1.3): its SHA-256 alone
    /// was checked.
    BySha256Alone,
}

/// The build line of `printed`, a `yori --version`'s output.
pub(crate) fn build_line(printed: &str) -> BuildLine {
    for line in printed.lines().skip(1) {
        if let Some(why) = line.strip_prefix("build unknown: ") {
            return BuildLine::Unknown(why.to_string());
        }
        if let Some(id) = line.strip_prefix("build ") {
            return BuildLine::Said(id.to_string());
        }
    }
    BuildLine::Absent
}

/// Whether the daemon `holders` (what `yori holders` printed) names runs
/// the build `version` (what the same `yori --version` printed) says. A
/// binary that says no build is checked by its SHA-256 alone, by whoever
/// asks, and said so; one that can't work its build out fails the check.
pub(crate) fn daemon_runs_the_build(version: &str, holders: &str) -> Result<Checked> {
    let id = match build_line(version) {
        BuildLine::Said(id) => id,
        BuildLine::Absent => return Ok(Checked::BySha256Alone),
        BuildLine::Unknown(why) => bail!("`yori --version` couldn't say its build: {why}"),
    };
    let daemon = holders.lines().find(|line| line.starts_with("daemon "));
    match daemon {
        Some(line) if line.contains(&format!("(build {id})")) => Ok(Checked::ByItsDaemon),
        _ => {
            bail!("its daemon isn't running build {id}, the one `yori --version` says: `yori holders` says\n{holders}")
        }
    }
}

#[cfg(test)]
mod tests;
