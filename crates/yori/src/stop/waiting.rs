//! Waiting, after the signal, for the daemon's process to exit and the
//! home's lock to be free: stopped is both. A process that let go of its
//! lock but lives can still hold its holders' connections, so a daemon
//! started then would find them busy.

use super::decision::LockSeen;
use super::lock;
use super::outcome::NotStopped;
use super::process::Handle;
use anyhow::{Context as _, Result};
use std::path::Path;
use tokio::time::Instant;

/// How the wait ended.
pub(super) enum Ended {
    Stopped,
    NotStopped(NotStopped),
}

/// Wait for the daemon `pid`, held by `handle`, to exit and for `lock` to
/// be free, until `deadline`.
pub(super) async fn wait(lock: &Path, handle: &Handle, pid: u32, deadline: Instant) -> Result<Ended> {
    let Ok(exited) = tokio::time::timeout_at(deadline, handle.exited()).await else {
        // Still running: it holds the home only while the lock names it.
        return Ok(Ended::NotStopped(match reading(lock)? {
            LockSeen::Held(Some(holder)) if holder == pid => NotStopped::DidntStop { pid },
            LockSeen::Free | LockSeen::Held(_) => NotStopped::LetGoButRunning { pid },
        }));
    };
    exited.with_context(|| format!("waiting for the daemon (pid {pid}) to exit"))?;
    match reading(lock)? {
        LockSeen::Free => Ok(Ended::Stopped),
        LockSeen::Held(Some(another)) if another != pid => Ok(another_daemon(pid, another)),
        // Its own pid still: on macOS an exited process's files may still
        // be closing; on Linux a child it forked holds a copy until it
        // execs, or a new daemon hasn't written its pid yet.
        LockSeen::Held(_) => freed_after_exit(lock, pid, deadline).await,
    }
}

/// The daemon `pid` exited with `lock` still held as its: wait for it to
/// be free until `deadline`, then read it again.
async fn freed_after_exit(lock: &Path, pid: u32, deadline: Instant) -> Result<Ended> {
    if lock::freed_by(lock, deadline).await.with_context(|| format!("reading {}", lock.display()))? {
        return Ok(Ended::Stopped);
    }
    Ok(match reading(lock)? {
        LockSeen::Free => Ended::Stopped,
        LockSeen::Held(Some(another)) if another != pid => another_daemon(pid, another),
        LockSeen::Held(_) => Ended::NotStopped(NotStopped::StillHeld { pid }),
    })
}

fn another_daemon(pid: u32, another: u32) -> Ended {
    Ended::NotStopped(NotStopped::AnotherDaemon { pid, another })
}

/// What `lock` says now.
fn reading(lock: &Path) -> Result<LockSeen> {
    lock::seen(lock).with_context(|| format!("reading {}", lock.display()))
}
