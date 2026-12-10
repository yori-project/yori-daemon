//! macOS: launchd, which names the agent it started in that process's
//! environment and knows which domain each agent is loaded in. There are no
//! cgroups.

/// No cgroups here.
pub fn cgroup_of(_who: &str) -> Option<String> {
    None
}

/// The label launchd started this process as (`XPC_SERVICE_NAME`), if
/// launchd started it: its parent is launchd (pid 1). A process started
/// from a terminal inherits that terminal's label, so the variable alone
/// says nothing.
pub fn own_agent() -> Option<String> {
    // SAFETY: getppid has no preconditions.
    if unsafe { libc::getppid() } != LAUNCHD {
        return None;
    }
    std::env::var("XPC_SERVICE_NAME").ok().filter(|label| !label.is_empty() && label != "0")
}

/// launchd's pid.
const LAUNCHD: libc::pid_t = 1;

/// The first of `gui/<uid>` and `user/<uid>` that `launchctl print` finds
/// the agent `label` in: `yori connect` loads it into `gui/<uid>`, or with
/// `launchctl load -w` where that fails (a Mac reached only by SSH).
pub fn agent_domain(label: &str) -> Option<String> {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    [format!("gui/{uid}"), format!("user/{uid}")].into_iter().find(|domain| {
        yori_daemon::platform::command::new("launchctl")
            .args(["print", &format!("{domain}/{label}")])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}
