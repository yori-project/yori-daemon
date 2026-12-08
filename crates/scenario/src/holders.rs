//! The holder processes of a machine: found, waited for and, when a run
//! ends, stopped. Holders outlive daemons on purpose (in their own
//! sessions), so stopping a daemon's process group doesn't stop them.
//!
//! A holder's record is its socket, `<home>/holders/<pid>.sock`. A pid
//! counts only while its command line is a `yori holder` for this home, so
//! a reused pid is never touched. Killing a holder's group closes its PTYs,
//! which hangs up the programs in them.

use std::path::Path;
use std::time::Duration;

/// The pids of the holders running for `home`.
pub(crate) fn running(home: &Path) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(home.join("holders")) else { return Vec::new() };
    let mut pids: Vec<u32> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".sock")?.parse().ok())
        .filter(|&pid| is_holder_of(pid, home))
        .collect();
    pids.sort();
    pids
}

/// [`running`], off the async threads (it reads the file system and `/proc`).
pub async fn find(home: &Path) -> Vec<u32> {
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || running(&home)).await.unwrap_or_default()
}

/// Wait (without polling) until every pid in `pids` has exited; SIGKILL
/// the groups of any still running after `patience` (zero: at once, for
/// holders that can't exit by themselves), then wait up to `within` for
/// those.
pub async fn stop(home: &Path, pids: Vec<u32>, patience: Duration, within: Duration) {
    let home = home.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        for pid in pids {
            if !platform::exits_within(pid, patience) && is_holder_of(pid, &home) {
                kill_group(pid);
                platform::exits_within(pid, within);
            }
        }
    })
    .await;
}

/// SIGKILL every holder of `home` now, without waiting: for destructors.
pub fn kill_now(home: &Path) {
    for pid in running(home) {
        kill_group(pid);
    }
}

/// SIGKILL the group of a holder (a session leader, so its group is its pid).
fn kill_group(pid: u32) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: kill has no memory effects; the pid was checked to be a
        // holder of a home this harness made.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

/// Is `pid` a `yori holder --home <home>`?
fn is_holder_of(pid: u32, home: &Path) -> bool {
    runs(pid, &format!(" holder --home {} ", home.display()))
}

/// Does `pid`'s command line (arguments joined by spaces, with a trailing
/// space) contain `args`?
pub(crate) fn runs(pid: u32, args: &str) -> bool {
    platform::command_line(pid).is_some_and(|line| line.contains(args))
}

/// `pid`'s command line, arguments joined by spaces with a trailing space.
pub(crate) fn command_line(pid: u32) -> Option<String> {
    platform::command_line(pid)
}

mod platform {
    use std::time::Duration;

    /// The process's arguments joined by spaces, with a trailing space.
    #[cfg(target_os = "linux")]
    pub fn command_line(pid: u32) -> Option<String> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let mut args: String = raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a) + " ").collect();
        args.truncate(args.trim_end().len());
        args.push(' ');
        Some(args)
    }

    #[cfg(target_os = "macos")]
    pub fn command_line(pid: u32) -> Option<String> {
        let out = std::process::Command::new("/bin/ps").args(["-o", "args=", "-p", &pid.to_string()]).output().ok()?;
        let args = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!args.is_empty()).then(|| format!("{args} "))
    }

    /// Linux: a pidfd becomes readable when the process exits.
    #[cfg(target_os = "linux")]
    pub fn exits_within(pid: u32, within: Duration) -> bool {
        // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if fd < 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ms = i32::try_from(within.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one valid pollfd; the fd is ours and closed right after.
        let ready = unsafe { libc::poll(&mut poll, 1, ms) };
        // SAFETY: closing the fd pidfd_open gave us.
        unsafe { libc::close(fd) };
        ready == 1
    }

    /// Linux: a readable pidfd means its files are closed.
    #[cfg(target_os = "linux")]
    pub fn released(_pid: u32) -> bool {
        true
    }

    /// macOS: a zombie, or gone. One still exiting is neither: kqueue has
    /// said so ([`exits_within`]) and `proc_pidinfo` no longer answers for
    /// it, but it still holds its files (a daemon's socket still takes
    /// connections) while the system's process list has it.
    #[cfg(target_os = "macos")]
    pub fn released(pid: u32) -> bool {
        // SAFETY: a zeroed plain-data struct for proc_pidinfo to fill.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is valid for `size` bytes.
        let got =
            unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
        if got == size {
            return info.pbi_status == libc::SZOMB;
        }
        !listed(pid)
    }

    /// Whether the system's process list (`sysctl` `KERN_PROC_PID`) has `pid`.
    #[cfg(target_os = "macos")]
    fn listed(pid: u32) -> bool {
        let mut name = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid as libc::c_int];
        // Room for one `kinfo_proc` (648 bytes), which libc doesn't define.
        let mut buf = [0u8; 1024];
        let mut len = buf.len();
        // SAFETY: `name` has 4 entries; `buf` is valid for `len` bytes.
        let r =
            unsafe { libc::sysctl(name.as_mut_ptr(), 4, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
        r == 0 && len > 0
    }

    /// macOS: kqueue reports NOTE_EXIT; a process already gone, or already
    /// exiting, is ESRCH.
    #[cfg(target_os = "macos")]
    pub fn exits_within(pid: u32, within: Duration) -> bool {
        // SAFETY: plain kqueue calls on a queue we own and close.
        unsafe {
            let kq = libc::kqueue();
            if kq < 0 {
                return false;
            }
            let change = libc::kevent {
                ident: pid as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: libc::NOTE_EXIT,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let mut event: libc::kevent = std::mem::zeroed();
            let timeout = libc::timespec { tv_sec: within.as_secs() as libc::time_t, tv_nsec: 0 };
            let n = libc::kevent(kq, &change, 1, &mut event, 1, &timeout);
            let gone = std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            libc::close(kq);
            n == 1 || (n < 0 && gone)
        }
    }
}

/// Wait until `pid` (not necessarily our child) has exited and let go of
/// its files: without polling for its exit, then polling for the moment
/// it takes to close them where the system doesn't say ([`platform::released`]).
pub(crate) async fn exits_within(pid: u32, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    let exited = tokio::task::spawn_blocking(move || platform::exits_within(pid, within)).await.unwrap_or(false);
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    exited && crate::wait::poll(left, || async move { platform::released(pid).then_some(()).ok_or(()) }).await.is_ok()
}
