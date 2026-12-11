//! Which processes are a terminal's, found as cheaply as each kind allows,
//! and never more than [`MAX_TERMINAL_PROCESSES`] of them: past that a
//! lookup fails rather than tell the ports of part of them.

use crate::holder::sweep::{self, Session};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// The most processes of one terminal looked at: as many as its cgroup
/// may hold.
pub(super) const MAX_TERMINAL_PROCESSES: usize = 4096;

/// Which processes are a terminal's.
#[derive(Debug, Clone)]
pub(crate) enum Processes {
    /// Those in its cgroup, this directory.
    Cgroup(PathBuf),
    /// Its program and every process descended from it, while that
    /// program runs.
    Program(Session),
    /// Its program not known (its record lost it, and its holder hasn't
    /// said it): every process of this user carrying its token.
    Token(String),
}

impl Processes {
    /// Their pids now. Blocks on the system.
    pub(super) fn pids(&self) -> io::Result<Vec<u32>> {
        let pids = match self {
            Processes::Cgroup(dir) => cgroup_processes(dir)?,
            Processes::Program(program) => match running(*program) {
                Some(pid) => descendants(pid, super::os::children()?),
                None => Vec::new(),
            },
            Processes::Token(token) => sweep::carrying(token, &[]),
        };
        at_most_a_terminals(pids)
    }
}

/// The pid of `program` while that process is still the program: started
/// when it did (a pid reused since started at another time).
fn running(program: Session) -> Option<u32> {
    let now = Session::of_program(program.id).started;
    (program.started.is_some() && now == program.started).then_some(program.id)
}

/// `root` and every process descended from it, as `children_of` says
/// each one's children are, at most one past [`MAX_TERMINAL_PROCESSES`]:
/// enough to tell there are too many.
fn descendants(root: u32, mut children_of: impl FnMut(u32) -> Vec<u32>) -> Vec<u32> {
    let mut found = vec![root];
    let mut seen = BTreeSet::from([root]);
    let mut next = 0;
    while let Some(&pid) = found.get(next) {
        next += 1;
        for child in children_of(pid) {
            if found.len() > MAX_TERMINAL_PROCESSES {
                return found;
            }
            if seen.insert(child) {
                found.push(child);
            }
        }
    }
    found
}

/// `pids`, unless there are more than a terminal may have: then an error,
/// as only part of them could be looked at.
fn at_most_a_terminals(pids: Vec<u32>) -> io::Result<Vec<u32>> {
    if pids.len() > MAX_TERMINAL_PROCESSES {
        return Err(io::Error::other(format!(
            "a terminal has more than {MAX_TERMINAL_PROCESSES} processes: its ports aren't looked up"
        )));
    }
    Ok(pids)
}

/// The processes in the cgroup `dir`; none once it is removed (its
/// terminal's program has ended).
fn cgroup_processes(dir: &Path) -> io::Result<Vec<u32>> {
    let procs = match std::fs::read_to_string(dir.join("cgroup.procs")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        read => read?,
    };
    Ok(procs.lines().filter_map(|l| l.trim().parse().ok()).collect())
}

#[cfg(test)]
mod tests;
