//! Cgroups (Linux): a holder's scope divided into one cgroup per terminal
//! or exec, each capped, ended with `cgroup.kill`, watched for forks that
//! failed at the cap, and left by a daemon that finds itself in one.

use super::imp;
use super::systemd::random_hex;
use std::path::{Path, PathBuf};

/// A holder's scope, divided into one cgroup per terminal.
#[derive(Debug)]
pub struct Cgroups {
    scope: PathBuf,
}

impl Cgroups {
    /// Called by a holder started in a delegated scope: move it into
    /// `<scope>/holder` (a cgroup with child cgroups can't hold processes
    /// itself) and give the scope's child cgroups the pids controller. Or
    /// why that can't be done; then the holder falls back to rlimits.
    pub fn enter() -> Result<Cgroups, String> {
        let scope = imp::own_cgroup()?;
        let controllers = read(&scope.join("cgroup.controllers"))?;
        if !controllers.split_whitespace().any(|c| c == "pids") {
            return Err(format!(
                "the pids controller isn't delegated to the systemd user manager ({} has {controllers:?})",
                scope.display()
            ));
        }
        let holder = scope.join("holder");
        make_dir(&holder)?;
        write(&holder.join("cgroup.procs"), &std::process::id().to_string())?;
        write(&scope.join("cgroup.subtree_control"), "+pids")?;
        Ok(Cgroups { scope })
    }

    /// The scope's cgroup.
    pub fn scope(&self) -> &Path {
        &self.scope
    }

    /// A new cgroup for terminal `id`, capped at `max` processes.
    /// Named `terminal-<id>-<random>`: a terminal id can come back (a new
    /// daemon may reuse one), and a cgroup that still has processes in it
    /// is never taken over.
    pub fn terminal(&self, id: u64, max: u32) -> Result<TerminalCgroup, String> {
        self.make("terminal", id, max)
    }

    /// A new cgroup for exec `id`, capped at `max`
    /// processes as a terminal's is: `exec-<id>-<random>`.
    pub fn exec(&self, id: u64, max: u32) -> Result<TerminalCgroup, String> {
        self.make("exec", id, max)
    }

    fn make(&self, kind: &str, id: u64, max: u32) -> Result<TerminalCgroup, String> {
        let dir = self.scope.join(format!("{kind}-{id}-{}", random_hex()));
        // Never one that already exists: it would have someone else's processes.
        std::fs::create_dir(&dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
        let made = (|| {
            write(&dir.join("pids.max"), &max.to_string())?;
            let procs = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join("cgroup.procs"))
                .map_err(|e| format!("opening {}/cgroup.procs: {e}", dir.display()))?;
            Ok(TerminalCgroup { dir: dir.clone(), procs: procs.into() })
        })();
        if made.is_err() {
            let _ = std::fs::remove_dir(&dir);
        }
        made
    }
}

/// One terminal's cgroup (or one exec's): its program and everything it
/// starts.
#[derive(Debug)]
pub struct TerminalCgroup {
    dir: PathBuf,
    pub(super) procs: std::os::fd::OwnedFd,
}

/// How long [`TerminalCgroup::end`] waits for the cgroup to empty after
/// `cgroup.kill` before it gives up and lets the token sweep try.
pub const KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

impl TerminalCgroup {
    /// Its directory under `/sys/fs/cgroup`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Its `pids.events`, which changes when a fork fails at the cap.
    pub fn events(&self) -> PathBuf {
        self.dir.join("pids.events")
    }

    /// A fork failed in it because of its cap, at least once.
    pub fn hit(&self) -> bool {
        read(&self.events()).is_ok_and(|e| {
            e.lines().any(|l| l.strip_prefix("max ").and_then(|n| n.trim().parse::<u64>().ok()).is_some_and(|n| n > 0))
        })
    }

    /// Anything still runs in it.
    pub fn populated(&self) -> bool {
        populated(&self.dir)
    }

    /// End everything in it: hang it up (with SIGCONT, so stopped ones see
    /// it), then terminate it, `grace` apart (sooner once it is empty), as
    /// the token sweep does; then kill all of it at once with `cgroup.kill`
    /// (Linux 5.14; signalling every process found, a few rounds, before
    /// that) and wait up to [`KILL_WAIT`] for it to be empty. Never signals
    /// a pid in `spare`. Returns how many processes the hangup reached and
    /// whether it emptied. Blocks: run it off the async threads.
    pub fn end(&self, spare: &[u32], grace: std::time::Duration) -> (usize, bool) {
        let mut found = 0;
        for signal in [libc::SIGHUP, libc::SIGTERM] {
            if !self.populated() {
                return (found, true);
            }
            let pids = imp::members(&self.dir);
            if signal == libc::SIGHUP {
                found = pids.len();
            }
            for pid in pids.into_iter().filter(|p| !spare.contains(p)) {
                if imp::signal_if_in(pid, &self.dir, signal) {
                    imp::signal_if_in(pid, &self.dir, libc::SIGCONT);
                }
            }
            self.wait_empty(grace);
        }
        if !self.populated() {
            return (found, true);
        }
        (found, kill(&self.dir, spare, grace))
    }

    /// Wait up to `within` for it to be empty; true if it is.
    fn wait_empty(&self, within: std::time::Duration) -> bool {
        wait_empty(&self.dir, within)
    }

    /// Remove it, once empty. Something still in it (which left neither by
    /// itself nor by [`TerminalCgroup::end`]) keeps it until systemd removes
    /// the scope.
    pub fn remove(&self) {
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Kill everything in cgroup `dir` at once (`cgroup.kill`, Linux 5.14;
/// signalling each process found, a few rounds, before that) and wait up
/// to [`KILL_WAIT`] for it to be empty. True if it is.
fn kill(dir: &Path, spare: &[u32], grace: std::time::Duration) -> bool {
    if write(&dir.join("cgroup.kill"), "1").is_err() {
        for _ in 0..20 {
            for pid in imp::members(dir).into_iter().filter(|p| !spare.contains(p)) {
                imp::signal_if_in(pid, dir, libc::SIGKILL);
            }
            if wait_empty(dir, grace / 5) {
                break;
            }
        }
    }
    wait_empty(dir, KILL_WAIT)
}

/// Is anything still in cgroup `dir`? (Unreadable, so removed: no.)
fn populated(dir: &Path) -> bool {
    read(&dir.join("cgroup.events")).is_ok_and(|e| e.lines().any(|l| l.trim() == "populated 1"))
}

/// Wait up to `within` for cgroup `dir` to be empty; true if it is.
fn wait_empty(dir: &Path, within: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + within;
    loop {
        if !populated(dir) {
            return true;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(10)));
    }
}

/// Is `dir` a Yori terminal's cgroup, or an exec's:
/// `/sys/fs/cgroup/…/yori-holder-….scope/terminal-…` (or `exec-…`)?
pub(super) fn is_terminal_cgroup(dir: &Path) -> bool {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let scope = dir.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
    dir.is_absolute()
        && dir.starts_with("/sys/fs/cgroup")
        && !dir.components().any(|c| matches!(c, std::path::Component::ParentDir))
        && (name.starts_with("terminal-") || name.starts_with("exec-"))
        && scope.starts_with("yori-holder-")
        && scope.ends_with(".scope")
}

/// Called by a daemon whose holder died: kill everything still in the
/// terminal's cgroup `dir` (its record says where), wait for it to be
/// empty (up to [`KILL_WAIT`]), and remove it. `Ok(true)` once it is
/// empty or gone; refuses any directory that isn't a Yori terminal's
/// cgroup. Blocks: run it off the async threads.
pub fn kill_terminal_cgroup(dir: &Path) -> Result<bool, String> {
    if !is_terminal_cgroup(dir) {
        return Err(format!("{} isn't a Yori terminal's cgroup", dir.display()));
    }
    if !dir.exists() {
        return Ok(true);
    }
    let empty = !populated(dir) || kill(dir, &[], std::time::Duration::from_millis(500));
    if empty {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(empty)
}

/// Called by a daemon as it starts: if it is in a Yori terminal's cgroup
/// (started from inside a terminal without a scope of its own, say by
/// `yori restart` in a cleared environment), move it into its holder
/// scope's `outside/` cgroup, so ending that terminal never ends it.
/// `Ok(Some(where))` if it moved, `Ok(None)` if it wasn't in one, and why
/// not if it couldn't move.
pub fn leave_terminal_cgroup() -> Result<Option<PathBuf>, String> {
    let Ok(own) = imp::own_cgroup() else { return Ok(None) };
    if !is_terminal_cgroup(&own) {
        return Ok(None);
    }
    let outside = own.parent().map(|scope| scope.join("outside")).ok_or("a cgroup with no parent")?;
    make_dir(&outside)?;
    write(&outside.join("cgroup.procs"), &std::process::id().to_string())?;
    Ok(Some(outside))
}

pub(super) fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))
}

fn write(path: &Path, what: &str) -> Result<(), String> {
    std::fs::write(path, what).map_err(|e| format!("writing {what:?} to {}: {e}", path.display()))
}

fn make_dir(dir: &Path) -> Result<(), String> {
    match std::fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!("making {}: {e}", dir.display())),
    }
}

/// Wakes a callback with a terminal's id when its `pids.events` changes
/// (a fork failed at its cap): inotify on Linux, one thread that blocks
/// until something happens, so an idle holder uses no CPU.
pub struct CapWatch {
    imp: imp::Watch,
}

impl CapWatch {
    /// Start watching; `hit` runs on the watcher's thread.
    pub fn start(hit: impl Fn(u64) + Send + 'static) -> Result<CapWatch, String> {
        Ok(CapWatch { imp: imp::Watch::start(Box::new(hit))? })
    }

    /// Watch terminal `id`'s cgroup until it is removed.
    pub fn watch(&self, id: u64, cgroup: &TerminalCgroup) {
        self.imp.watch(id, &cgroup.events());
    }
}
