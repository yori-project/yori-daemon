//! Elsewhere (macOS, the BSDs): no cgroups; this user's processes counted
//! with `ps`.

use std::path::{Path, PathBuf};

pub fn supported() -> Result<(), String> {
    Err(format!("{} has no cgroups or systemd", std::env::consts::OS))
}

pub fn ram() -> u64 {
    0
}

/// What `RLIMIT_NPROC` counts here (macOS, the BSDs): processes.
pub const COUNTED: &str = "processes";

/// The processes whose real user id is this process's, from `ps`.
pub fn user_tasks() -> Option<u64> {
    // SAFETY: getuid can't fail.
    let me = unsafe { libc::getuid() };
    let out = crate::platform::command::new("/bin/ps")
        .args(["-A", "-o", "ruid="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.lines().filter(|l| l.trim().parse::<libc::uid_t>().ok() == Some(me)).count() as u64)
}

pub fn own_cgroup() -> Result<PathBuf, String> {
    supported().map(|()| PathBuf::new())
}

pub fn members(_dir: &Path) -> Vec<u32> {
    Vec::new()
}

pub fn signal_if_in(_pid: u32, _dir: &Path, _signal: libc::c_int) -> bool {
    false
}

pub struct Watch;

impl Watch {
    pub fn start(_hit: Box<dyn Fn(u64) + Send>) -> Result<Watch, String> {
        supported().map(|()| Watch)
    }

    pub fn watch(&self, _id: u64, _events: &Path) {}
}
