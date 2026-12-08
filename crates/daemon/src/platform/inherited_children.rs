//! The children a daemon restarted in place inherits from the images
//! before it. The exec keeps the process, so every process an earlier
//! image started and nobody has waited for yet (a holder, a running
//! `yori update`, a release check killed on the way out, a git command
//! still finishing) is still this process's child, but the handles that
//! would have waited for it went with the old image. Unwaited, each would
//! stay a zombie once it exits.
//!
//! The new image lists its children first thing, before it starts any
//! process of its own, so each one listed is an earlier image's
//! ([`list`]), and waits for exactly those pids as they exit
//! ([`reap_as_they_exit`]). It never waits for any other pid, so a child
//! the new image starts itself is still waited for by whatever started it
//! (tokio's process handles, the standard library's), and never loses its
//! exit status to this: a pid can't be reused while it is still this
//! process's unwaited child, and is never waited for again once it was.

use crate::log::{Log, log};
use std::collections::BTreeSet;
use tokio::signal::unix::{SignalKind, signal};

/// A child's pid: positive, so it names one process (0 and below name a
/// process group, or any child, to `waitpid`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChildPid(libc::pid_t);

impl ChildPid {
    /// `pid`, if it is one process's.
    pub fn new(pid: libc::pid_t) -> Option<ChildPid> {
        (pid > 0).then_some(ChildPid(pid))
    }
}

impl std::fmt::Display for ChildPid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// This process's children, running or exited and not yet waited for.
pub fn list() -> std::io::Result<BTreeSet<ChildPid>> {
    imp::children_of(std::process::id())
}

/// Wait for each of `pids` (children [`list`] found) once it has exited,
/// so none is left a zombie. Returns once every one has been waited for.
/// Each is looked at once at first and again on every `SIGCHLD`, without
/// blocking; the signal is watched before the first look, so an exit
/// after it is never missed.
pub async fn reap_as_they_exit(mut pids: BTreeSet<ChildPid>, log: &Log) -> std::io::Result<()> {
    if pids.is_empty() {
        return Ok(());
    }
    let mut exits = signal(SignalKind::child())?;
    loop {
        pids.retain(|&pid| !waited_for(pid, log));
        if pids.is_empty() {
            return Ok(());
        }
        if exits.recv().await.is_none() {
            return Err(std::io::Error::other("SIGCHLD can no longer be watched"));
        }
    }
}

/// Wait for child `pid` if it has exited, without blocking: whether it
/// is done with, waited for now or (`ECHILD`) not this process's child
/// to wait for. Any other failure is logged, and it is looked at again
/// on the next `SIGCHLD`.
fn waited_for(pid: ChildPid, log: &Log) -> bool {
    let mut status = 0;
    // SAFETY: waitpid for this one pid, without blocking; it writes one int.
    match unsafe { libc::waitpid(pid.0, &mut status, libc::WNOHANG) } {
        0 => false,
        -1 => {
            let failed = std::io::Error::last_os_error();
            if failed.raw_os_error() == Some(libc::ECHILD) {
                return true;
            }
            log!(log, "yori: couldn't wait for {pid}, a process the images before started ({failed}); trying again");
            false
        }
        _ => true,
    }
}

/// Linux: every process's `stat` in `/proc` names its parent; an exited
/// one keeps its entry until it is waited for.
#[cfg(target_os = "linux")]
mod imp {
    use super::ChildPid;
    use crate::platform::procfs::{self, Stat};
    use std::collections::BTreeSet;

    pub fn children_of(parent: u32) -> std::io::Result<BTreeSet<ChildPid>> {
        Ok(procfs::pids()?
            // One gone meanwhile wasn't ours: ours stay until we wait.
            .filter(|&pid| Stat::of(pid).is_some_and(|stat| stat.parent == parent))
            .filter_map(|pid| ChildPid::new(libc::pid_t::try_from(pid).ok()?))
            .collect())
    }
}

/// macOS: libproc lists a parent's children, exited ones not yet waited
/// for among them.
#[cfg(target_os = "macos")]
mod imp {
    use super::ChildPid;
    use std::collections::BTreeSet;

    /// Room for this many pids at first, doubled until the list fits.
    const FIRST_ROOM: usize = 256;

    pub fn children_of(parent: u32) -> std::io::Result<BTreeSet<ChildPid>> {
        let parent = libc::pid_t::try_from(parent).map_err(std::io::Error::other)?;
        let mut room = FIRST_ROOM;
        loop {
            let mut pids: Vec<libc::pid_t> = vec![0; room];
            let bytes = libc::c_int::try_from(room * size_of::<libc::pid_t>()).map_err(std::io::Error::other)?;
            // SAFETY: proc_listchildpids writes at most `bytes` bytes of
            // pids into the buffer, and returns how many it wrote, or -1.
            let found = unsafe { libc::proc_listchildpids(parent, pids.as_mut_ptr().cast(), bytes) };
            let Ok(found) = usize::try_from(found) else { return Err(std::io::Error::last_os_error()) };
            // A full buffer may have left some out: again, with more room.
            if found >= room {
                room *= 2;
                continue;
            }
            return Ok(pids[..found].iter().filter_map(|&pid| ChildPid::new(pid)).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// The most a child here takes to exit.
    const WAIT: Duration = Duration::from_secs(60);

    #[test]
    fn a_child_running_and_one_exited_are_listed() {
        let mut exited = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        let mut running = Command::new("/bin/cat").stdin(Stdio::piped()).spawn().unwrap();
        until_zombie(&exited);
        let listed = list().unwrap();
        assert!(listed.contains(&pid_of(&exited)) && listed.contains(&pid_of(&running)), "{listed:?}");
        drop(running.stdin.take());
        assert!(running.wait().unwrap().success() && exited.wait().unwrap().success());
    }

    #[tokio::test]
    async fn only_the_children_listed_are_waited_for() {
        // Waited for by the reaper under test, never by its handle.
        #[allow(clippy::zombie_processes)]
        let mut listed = Command::new("/bin/cat").stdin(Stdio::piped()).spawn().unwrap();
        let cat = pid_of(&listed);
        // Exited before the reaper's first look, and not in its set: its
        // status stays its own handle's.
        let mut other = Command::new("/bin/sh").args(["-c", "exit 7"]).spawn().unwrap();
        until_zombie(&other);
        let log = Log::stderr();
        let reaping = reap_as_they_exit(BTreeSet::from([cat]), &log);
        tokio::pin!(reaping);
        // Polled here, so its first look has run when this times out:
        // `cat` still runs, so it waits on, having taken nothing.
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut reaping).await.is_err());
        drop(listed.stdin.take());
        tokio::time::timeout(WAIT, reaping).await.expect("cat exits and is waited for").unwrap();
        assert!(!list().unwrap().contains(&cat), "cat was waited for");
        assert_eq!(other.wait().unwrap().code(), Some(7));
    }

    fn pid_of(child: &Child) -> ChildPid {
        ChildPid::new(libc::pid_t::try_from(child.id()).unwrap()).unwrap()
    }

    /// Wait until `child` has exited, without waiting for it.
    fn until_zombie(child: &Child) {
        let deadline = Instant::now() + WAIT;
        while !zombie(child.id()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(zombie(child.id()), "the child exited, and is a zombie until waited for");
    }

    /// Whether child `pid` has exited, without waiting for it.
    fn zombie(pid: u32) -> bool {
        let out = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim_start().starts_with('Z'))
    }
}
