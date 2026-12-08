//! Each process machine's own systemd slice (when this harness can reach a
//! systemd user manager): its daemon and holders run in scopes there, and
//! the slice is capped as a whole, so a runaway scenario can't hurt the
//! host. Without a user manager, machines run as before and their programs
//! get Yori's `RLIMIT_NPROC` fallback.
//!
//! The slice is `yori_scenarios-<run>_<machine>.slice` (inside
//! `yori_scenarios.slice`, never the real `yori.slice`), capped at
//! [`TASKS`] tasks and [`MEMORY`]; it is killed, stopped and its runtime
//! settings reverted when the machine stops, and by the watchdog if the
//! harness dies. Reverting never reloads the user manager (`--no-reload`):
//! a reload re-announces every unit, and a desktop listening to the
//! manager can answer each one with calls that keep the manager busy for
//! seconds, so every `systemd-run` and `systemctl` on the host (the real
//! Yori's too) waits. The parent, `yori_scenarios.slice`, is capped too
//! ([`ALL_TASKS`], [`ALL_MEMORY`]), so several jobs of several machines
//! can't add up to more than the host has. That setting is shared by every
//! run at once, so it is never reverted: it lasts until the next boot (or
//! `systemctl --user revert yori_scenarios.slice`).

use std::ffi::OsString;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::Path;
use yori_proto::test_started::SLICE_VAR;

/// The most tasks (processes and threads) one machine may have.
pub const TASKS: u32 = 1024;

/// The most memory one machine may use.
pub const MEMORY: &str = "2G";

/// The prefix of every scenario slice; the watchdog knows it too.
pub const PREFIX: &str = "yori_scenarios-";

/// The parent of every machine's slice.
pub const PARENT: &str = "yori_scenarios.slice";

/// The most tasks all scenario machines on this host may have together.
pub const ALL_TASKS: u32 = 4096;

/// The most memory all scenario machines on this host may use together.
pub const ALL_MEMORY: &str = "6G";

/// `systemctl --user <args>`, quietly; true if it succeeded.
fn systemctl(args: &[&str]) -> bool {
    std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A machine's own capped slice, while the machine runs.
pub struct MachineSlice {
    /// `yori_scenarios-<run>_<machine>.slice`.
    name: String,
    /// The user manager's runtime folder, which `systemd-run` reaches it by.
    runtime_dir: OsString,
}

impl MachineSlice {
    /// The slice of machine `name`, whose home is `home` (in the run's
    /// root), made and capped; `None` without a user manager.
    pub(crate) fn make(home: &Path, name: &str) -> Option<MachineSlice> {
        MachineSlice::find(home, name).ok()
    }

    /// [`MachineSlice::make`], or why there is none.
    pub fn find(home: &Path, name: &str) -> Result<MachineSlice, String> {
        let run = home
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("yori-"))
            .ok_or_else(|| format!("{} isn't in a scratch root", home.display()))?;
        let slice = format!("{PREFIX}{run}_{}.slice", name.replace('-', "_"));
        let runtime_dir = user_manager()?;
        let (all_tasks, all_memory) = (format!("TasksMax={ALL_TASKS}"), format!("MemoryMax={ALL_MEMORY}"));
        if !systemctl(&["set-property", "--runtime", PARENT, &all_tasks, &all_memory]) {
            return Err(format!("{PARENT} couldn't be capped"));
        }
        let (tasks, memory) = (format!("TasksMax={TASKS}"), format!("MemoryMax={MEMORY}"));
        if !systemctl(&["set-property", "--runtime", &slice, &tasks, &memory]) {
            return Err(format!("{slice} couldn't be capped"));
        }
        Ok(MachineSlice { name: slice, runtime_dir })
    }

    /// Its name: `yori_scenarios-<run>_<machine>.slice`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `bin` run in a new scope of the slice (`yori-daemon-<random>.scope`),
    /// so the daemon's own memory and tasks count too: `systemd-run` execs
    /// it in place, so its pid is the daemon's.
    pub(crate) fn daemon(&self, bin: &Path) -> tokio::process::Command {
        let unit = format!("--unit=yori-daemon-{:016x}", std::hash::RandomState::new().build_hasher().finish());
        let mut cmd = tokio::process::Command::new("systemd-run");
        cmd.env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--slice={}", self.name))
            .arg(unit)
            .arg("--")
            .arg(bin);
        cmd
    }

    /// What a `yori` command needs in its (otherwise clean) environment to
    /// start its daemons and holders in the slice.
    pub(crate) fn env(&self) -> [(&'static str, String); 2] {
        let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
        [("XDG_RUNTIME_DIR", runtime), (SLICE_VAR, self.name().to_string())]
    }

    /// Kill everything still in the slice (so stopping it never waits out
    /// a stop timeout), stop it, and drop its settings without reloading
    /// the user manager: the stopped slice is unloaded in a moment, so
    /// nothing loaded keeps the old settings.
    pub fn remove(&self) {
        systemctl(&["kill", "--signal=KILL", self.name()]);
        systemctl(&["stop", self.name()]);
        systemctl(&["--no-reload", "revert", self.name()]);
    }
}

/// The systemd user manager this process reaches, by its runtime folder, or
/// why there is none: one needs cgroup v2 (Linux) and a manager listening in
/// `$XDG_RUNTIME_DIR`.
fn user_manager() -> Result<OsString, String> {
    if !Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
        return Err("cgroup v2 isn't mounted at /sys/fs/cgroup".into());
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .ok_or("XDG_RUNTIME_DIR isn't set, so there is no systemd user manager to ask")?;
    let private = Path::new(&runtime_dir).join("systemd/private");
    if !private.exists() {
        return Err(format!("no systemd user manager runs ({} doesn't exist)", private.display()));
    }
    Ok(runtime_dir)
}
