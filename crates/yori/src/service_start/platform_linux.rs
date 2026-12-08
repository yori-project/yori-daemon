//! Linux: a process's cgroup, which names the systemd unit it runs in.
//! There are no launch agents.

use std::io::Read as _;

/// The most of a cgroup file read.
const MAX_CGROUP: u64 = 64 << 10;

/// The cgroup file of `who` (`self`, or a pid), if it can be read.
pub fn cgroup_of(who: &str) -> Option<String> {
    let file = std::fs::File::open(format!("/proc/{who}/cgroup")).ok()?;
    let mut text = String::new();
    file.take(MAX_CGROUP).read_to_string(&mut text).ok()?;
    Some(text)
}

/// launchd is macOS's.
pub fn own_agent() -> Option<String> {
    None
}

/// launchd is macOS's.
pub fn agent_domain(_label: &str) -> Option<String> {
    None
}
