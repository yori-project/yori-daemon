//! Linux: pids, users, sessions and start times from `/proc`, the
//! environment from `/proc/<pid>/environ`, and signals through a pidfd, so
//! a pid reused between the check and the signal is never hit.

use super::{MAX_ARGUMENTS, MAX_ENVIRONMENT, MAX_PROCESSES, my_uid};
use crate::platform::procfs::{self, Stat};
use std::io::Read as _;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// Read at most `limit` bytes of `r`.
fn read_bounded(mut r: impl std::io::Read, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    r.by_ref().take(limit as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Every pid in `/proc`, at most [`MAX_PROCESSES`].
pub fn pids() -> Vec<u32> {
    let Ok(pids) = procfs::pids() else { return Vec::new() };
    pids.take(MAX_PROCESSES).collect()
}

/// Is `pid` this user's (real and effective uid)?
pub fn same_user(pid: u32) -> bool {
    let mine = my_uid();
    uids(pid) == Some((mine, mine))
}

/// The real and effective uid of `pid`, from `/proc/<pid>/status`.
pub fn uids(pid: u32) -> Option<(libc::uid_t, libc::uid_t)> {
    let status = read_bounded(std::fs::File::open(format!("/proc/{pid}/status")).ok()?, 64 << 10)?;
    let status = String::from_utf8_lossy(&status);
    let uids = status.lines().find_map(|l| l.strip_prefix("Uid:"))?;
    let mut ids = uids.split_whitespace().map(|n| n.parse::<libc::uid_t>().ok());
    // Real, then effective.
    Some((ids.next()??, ids.next()??))
}

pub fn environment(pid: u32) -> Option<Vec<u8>> {
    read_bounded(std::fs::File::open(format!("/proc/{pid}/environ")).ok()?, MAX_ENVIRONMENT)
}

/// The NUL-separated arguments of `pid`, from `/proc/<pid>/cmdline`.
pub fn arguments(pid: u32) -> Option<Vec<u8>> {
    read_bounded(std::fs::File::open(format!("/proc/{pid}/cmdline")).ok()?, MAX_ARGUMENTS)
}

/// The session `pid` is in, unless it is a zombie (or gone).
pub fn session_of(pid: u32) -> Option<u32> {
    if Stat::of(pid)?.has_exited() {
        return None;
    }
    super::session_id(pid)
}

/// When `pid` started, in clock ticks since boot.
pub fn started(pid: u32) -> Option<u64> {
    Some(Stat::of(pid)?.started)
}

/// Signal `pid` if `check` still holds: through a pidfd opened before
/// the check, so a pid reused meanwhile is never signalled.
pub fn signal_if(pid: u32, signal: libc::c_int, check: &dyn Fn(u32) -> bool) -> bool {
    let Ok(raw) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw, 0) };
    let Ok(fd) = i32::try_from(fd) else { return false };
    if fd < 0 {
        return false;
    }
    // SAFETY: a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if !check(pid) {
        return false;
    }
    let null = std::ptr::null::<libc::siginfo_t>();
    // SAFETY: a pidfd we own, a signal number, no siginfo, no flags.
    unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, null, 0) == 0 }
}
