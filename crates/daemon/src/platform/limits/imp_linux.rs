//! Linux: RAM, this user's tasks and processes' cgroups from `/proc` and
//! `/sys/fs/cgroup`, signals through a pidfd, and `pids.events` watched
//! with inotify.

use std::collections::BTreeMap;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub fn supported() -> Result<(), String> {
    if Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
        Ok(())
    } else {
        Err("cgroup v2 isn't mounted at /sys/fs/cgroup".into())
    }
}

pub fn ram() -> u64 {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.trim().strip_suffix("kB"))
        .and_then(|kb| kb.trim().parse::<u64>().ok())
        .map_or(0, |kb| kb * 1024)
}

/// What `RLIMIT_NPROC` counts here: every thread of every process.
pub const COUNTED: &str = "processes and threads";

/// The threads of every process whose real user id is this process's,
/// from `/proc/<pid>/status` (a process that ends meanwhile is skipped).
pub fn user_tasks() -> Option<u64> {
    // SAFETY: getuid can't fail.
    let me = unsafe { libc::getuid() }.to_string();
    let mut tasks = 0u64;
    for pid in crate::platform::procfs::pids().ok()? {
        let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else { continue };
        let field = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
        let real = field("Uid:").and_then(|ids| ids.split_whitespace().next());
        if real == Some(me.as_str()) {
            tasks += field("Threads:").and_then(|n| n.parse::<u64>().ok()).unwrap_or(1);
        }
    }
    Some(tasks)
}

/// This process's cgroup directory (cgroup v2).
pub fn own_cgroup() -> Result<PathBuf, String> {
    let text = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| format!("reading /proc/self/cgroup: {e}"))?;
    let path =
        text.lines().find_map(|l| l.strip_prefix("0::")).ok_or("this process isn't in a cgroup v2 hierarchy")?.trim();
    Ok(Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

/// The pids in cgroup `dir`.
pub fn members(dir: &Path) -> Vec<u32> {
    let procs = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
    procs.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

/// Is `pid` in cgroup `dir`?
fn is_in(pid: u32, dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) else { return false };
    let Some(path) = text.lines().find_map(|l| l.strip_prefix("0::")) else { return false };
    Path::new("/sys/fs/cgroup").join(path.trim().trim_start_matches('/')) == dir
}

/// Signal `pid` if it is still in `dir`: through a pidfd opened before
/// the check, so a pid reused meanwhile is never signalled.
pub fn signal_if_in(pid: u32, dir: &Path, signal: libc::c_int) -> bool {
    let Ok(raw) = libc::pid_t::try_from(pid) else { return false };
    if raw <= 1 {
        return false;
    }
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw, 0) };
    let Ok(fd) = i32::try_from(fd) else { return false };
    if fd < 0 {
        return false;
    }
    // SAFETY: a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if !is_in(pid, dir) {
        return false;
    }
    let null = std::ptr::null::<libc::siginfo_t>();
    // SAFETY: a pidfd we own, a signal number, no siginfo, no flags.
    unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, null, 0) == 0 }
}

type Hit = Box<dyn Fn(u64) + Send>;

pub struct Watch {
    fd: Arc<OwnedFd>,
    ids: Arc<Mutex<BTreeMap<i32, u64>>>,
}

impl Watch {
    pub fn start(hit: Hit) -> Result<Watch, String> {
        // SAFETY: inotify_init1 takes flags and returns a new fd or -1.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(format!("inotify: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: a new descriptor that nothing else owns.
        let fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let ids: Arc<Mutex<BTreeMap<i32, u64>>> = Arc::default();
        let (reading, names) = (fd.clone(), ids.clone());
        std::thread::Builder::new()
            .name("yori holder caps".into())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    // SAFETY: `buf` is valid for its length; the fd is ours.
                    let n = unsafe { libc::read(reading.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                    if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    let Ok(n) = usize::try_from(n) else { return };
                    if n == 0 {
                        return;
                    }
                    let mut at = 0;
                    let header = std::mem::size_of::<libc::inotify_event>();
                    while at + header <= n {
                        // SAFETY: the kernel wrote whole events; read one unaligned.
                        let event: libc::inotify_event = unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
                        at += header + event.len as usize;
                        let id = {
                            let mut ids = names.lock().unwrap();
                            if event.mask & libc::IN_IGNORED != 0 {
                                ids.remove(&event.wd);
                                continue;
                            }
                            ids.get(&event.wd).copied()
                        };
                        if let Some(id) = id {
                            hit(id);
                        }
                    }
                }
            })
            .map_err(|e| format!("starting the cap watcher: {e}"))?;
        Ok(Watch { fd, ids })
    }

    pub fn watch(&self, id: u64, events: &Path) {
        use std::os::unix::ffi::OsStrExt as _;
        let Ok(path) = std::ffi::CString::new(events.as_os_str().as_bytes()) else { return };
        // SAFETY: our inotify fd and a NUL-terminated path.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), libc::IN_MODIFY) };
        if wd >= 0 {
            self.ids.lock().unwrap().insert(wd, id);
        }
    }
}
