//! Explicit agent setup for the desktop app and CLI. Run on a blocking worker.
//! Add an agent by describing its existing directory, instruction file and
//! optional server file in the catalog. A shared directory needs a binary test.

mod files;
mod guard;
mod instructions;
mod servers;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{env, io};

/// Which managed content should remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Install or refresh instructions and the default MCP server.
    Install,
    /// Strip only managed content.
    Remove,
}

/// What the caller wants to change.
pub struct Setup<'a> {
    /// Stable absolute path to the installed CLI.
    pub binary: &'a Path,
    /// Install or remove.
    pub action: Action,
    /// Report prospective changes without writing.
    pub dry_run: bool,
}

/// Result for one file or an agent that was skipped.
#[derive(Debug, Serialize)]
pub struct Outcome {
    /// Catalog display name.
    pub agent: String,
    /// Which file was considered, if installed.
    pub file: Option<PathBuf>,
    /// What happened, including the reason for a skip or failure.
    pub outcome: String,
}

impl Outcome {
    const FAILED: &str = "failed";

    /// Whether this file could not be processed.
    pub fn failed(&self) -> bool {
        self.outcome.starts_with(Self::FAILED)
    }
}

#[derive(Deserialize)]
struct Catalog {
    agent: Vec<Agent>,
}

#[derive(Deserialize)]
struct Agent {
    name: String,
    directory: String,
    override_dir: Option<String>,
    binary: Option<String>,
    instructions: String,
    server: Option<Server>,
    home_server: Option<String>,
}

#[derive(Deserialize)]
struct Server {
    file: String,
    #[serde(flatten)]
    schema: servers::Schema,
}

impl Setup<'_> {
    /// Apply to installed agents only after checking all real home defaults.
    pub fn apply(&self) -> io::Result<Vec<Outcome>> {
        let home = guard::real()?;
        if self.action == Action::Install && !self.dry_run && !guard::stable(self.binary) {
            return Err(io::Error::other("run setup-agents with an installed yori binary outside the build tree"));
        }
        self.run(&home, None, env::var_os("PATH").as_deref())
    }

    /// Test against a separate home. Ignore ambient config overrides, including PATH.
    /// Only files inside this home may be changed.
    pub fn isolated(&self, home: &Path, search: &std::ffi::OsStr) -> io::Result<Vec<Outcome>> {
        let root = guard::isolated(home)?;
        self.run(&root, Some(&root), Some(search))
    }

    fn run(&self, home: &Path, root: Option<&Path>, search: Option<&std::ffi::OsStr>) -> io::Result<Vec<Outcome>> {
        if !self.binary.is_absolute() || self.binary.to_str().is_none() {
            return Err(io::Error::other("expected an absolute UTF-8 yori path"));
        }
        let catalog: Catalog = toml::from_str(include_str!("agent_setup/agents.toml")).map_err(io::Error::other)?;
        let mut outcomes = Vec::new();
        for agent in catalog.agent {
            let custom =
                agent.override_dir.as_ref().filter(|_| root.is_none()).and_then(env::var_os).map(PathBuf::from);
            let dir = custom.clone().unwrap_or_else(|| home.join(&agent.directory));
            let mut record = |file, outcome| outcomes.push(Outcome { agent: agent.name.clone(), file, outcome });
            if !agent.present(&dir, self.action, search) {
                record(None, "skipped (not installed)".into());
                continue;
            }
            let mut edit = |path: PathBuf, kind| {
                let status =
                    files::change(&path, root, self, kind).unwrap_or_else(|e| format!("{} ({e})", Outcome::FAILED));
                record(Some(path), status);
            };
            edit(dir.join(&agent.instructions), files::Kind::Instructions);
            if let Some(server) = agent.server {
                let path = match (custom, agent.home_server) {
                    (None, Some(name)) => home.join(name),
                    _ => dir.join(server.file),
                };
                edit(path, files::Kind::Server(server.schema));
            }
        }
        Ok(outcomes)
    }
}

impl Agent {
    fn present(&self, dir: &Path, action: Action, search: Option<&std::ffi::OsStr>) -> bool {
        dir.is_absolute()
            && dir.is_dir()
            && (action == Action::Remove || self.binary.as_ref().is_none_or(|b| installed(b, search)))
    }
}

fn installed(name: &str, search: Option<&std::ffi::OsStr>) -> bool {
    let Some(search) = search else { return false };
    env::split_paths(search).any(|dir| {
        let Ok(meta) = dir.join(name).metadata() else { return false };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        meta.is_file()
    })
}

#[cfg(test)]
mod tests;
