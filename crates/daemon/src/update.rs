//! Updating this machine through its daemon: `Update` starts `yori update
//! [<version>]`, detached, and `LastUpdate` says how the last one went.
//!
//! The daemon can't update itself in its own process (the update ends by
//! replacing it), so it starts its own `yori` as `yori update [<version>]
//! --report <home>/update.json`: in its own session, outside every
//! terminal (without their token, so ending one never ends it), its output
//! appended to `<home>/update.log`. That process fetches and checks the
//! release and restarts the daemon onto it in place, as at the command
//! line, and writes how it ended into `update.json`, which the daemon
//! running then (usually the new build) reads for `LastUpdate`.
//! `update.json` says the version asked for, when it started, the
//! updater's pid, and how it ended: an update whose updater is gone
//! without saying failed. It has no number: another release's `yori
//! update` may write it, so the keys and the ends this release doesn't
//! know are kept and written back, and one that can't be read reads as no
//! record, which is harmless.

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::{UpdateEnd, UpdateReport};

/// The record of the last update, in the daemon's home.
pub const RECORD: &str = "update.json";

/// Where the updater's output goes, in the daemon's home.
pub const LOG: &str = "update.log";

/// How long an update may run before another may start anyway (its
/// updater is then taken to be stuck).
const RUNS_AT_MOST: u64 = 30 * 60;

/// `update.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub asked: Option<String>,
    pub started: u64,
    pub pid: u32,
    pub ended: Option<OrUnknown<Ended>>,
    #[serde(flatten)]
    pub other: OtherKeys,
}

/// How an update ended, as `update.json` keeps it ([`UpdateEnd`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ended {
    Updated {
        version: String,
        #[serde(flatten)]
        other: OtherKeys,
    },
    Failed {
        why: String,
        #[serde(flatten)]
        other: OtherKeys,
    },
}

impl From<UpdateEnd> for Ended {
    fn from(end: UpdateEnd) -> Ended {
        let other = OtherKeys::default();
        match end {
            UpdateEnd::Updated { version } => Ended::Updated { version, other },
            UpdateEnd::Failed { why } => Ended::Failed { why, other },
        }
    }
}

impl From<Ended> for UpdateEnd {
    fn from(end: Ended) -> UpdateEnd {
        match end {
            Ended::Updated { version, .. } => UpdateEnd::Updated { version },
            Ended::Failed { why, .. } => UpdateEnd::Failed { why },
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Read `update.json`, if there is one to read.
pub fn read(home: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(home.join(RECORD)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Replace `update.json` with `record`, in one rename.
pub fn write(home: &Path, record: &Record) -> Result<()> {
    let path = home.join(RECORD);
    let tmp = home.join(format!(".{RECORD}.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(record)?).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))
}

/// The updater's last word (`yori update --report`): how it ended.
pub fn ended(record_path: &Path, end: UpdateEnd) -> Result<()> {
    let home = record_path.parent().context("the record has no folder")?;
    let mut record = read(home).unwrap_or_else(|| new_record(None, std::process::id()));
    record.ended = Some(OrUnknown::Known(end.into()));
    write(home, &record)
}

/// A record of an update starting now, asking for `asked`, run by `pid`.
fn new_record(asked: Option<String>, pid: u32) -> Record {
    Record { asked, started: now(), pid, ended: None, other: OtherKeys::default() }
}

/// How the last update went, as `LastUpdate` says it: one whose updater
/// is gone without saying ended in failure. One that ended in a way only
/// a later release can read says nothing this one can tell: as no record.
pub fn last(home: &Path) -> Option<UpdateReport> {
    let r = read(home)?;
    let ended = match r.ended {
        Some(OrUnknown::Known(end)) => Some(end.into()),
        Some(OrUnknown::Unknown(_)) => return None,
        None if alive(r.pid) && now().saturating_sub(r.started) < RUNS_AT_MOST => None,
        None => Some(UpdateEnd::Failed { why: format!("the update stopped without saying how it went: see {LOG}") }),
    };
    Some(UpdateReport { asked: r.asked, started: r.started, ended })
}

/// Why `version` can't be asked for, if it can't: `major.minor.patch`.
fn version_problem(version: &str) -> Option<String> {
    let parts: Vec<&str> = version.split('.').collect();
    let ok = parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()));
    (!ok).then(|| format!("{version:?} isn't a version: give one as major.minor.patch, like 0.2.0"))
}

/// Start `updater update [<version>] --report <home>/update.json`,
/// detached: refused while another update runs.
pub fn start(home: &Path, updater: &Path, version: Option<String>) -> Result<()> {
    let version = version.map(|v| v.trim().trim_start_matches('v').to_string()).filter(|v| !v.is_empty());
    if let Some(why) = version.as_deref().and_then(version_problem) {
        bail!("{why}");
    }
    if let Some(r) = read(home)
        && r.ended.is_none()
        && alive(r.pid)
        && now().saturating_sub(r.started) < RUNS_AT_MOST
    {
        bail!("this machine is being updated already (since {} s ago)", now().saturating_sub(r.started));
    }
    let log_path = home.join(LOG);
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("opening {}", log_path.display()))?;
    let err = log.try_clone()?;
    let mut cmd = crate::platform::command::new(updater);
    cmd.arg("update");
    if let Some(v) = &version {
        cmd.arg(v);
    }
    cmd.arg("--report").arg(home.join(RECORD));
    cmd.stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(err)
        // Not one of a terminal's: ending it never ends the update.
        .env_remove(crate::holder::sweep::TOKEN_VAR);
    if let Some((k, v)) = yori_proto::timers::pass_on() {
        cmd.env(k, v);
    }
    use std::os::unix::process::CommandExt as _;
    // SAFETY: setsid is async-signal-safe and touches no memory of ours.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            crate::platform::fds::close_on_exec_from(3);
            Ok(())
        });
    }
    let child = cmd.spawn().with_context(|| format!("running {} update", updater.display()))?;
    write(home, &new_record(version, child.id()))?;
    // Waited for here if it ends while this image runs. It usually ends
    // after its restart: one in place keeps this process, so it is still
    // this process's child and the next image waits for it
    // (`platform::inherited_children`); a daemon that exits instead
    // leaves it to whoever adopts it.
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod kept;

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("yori-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn an_update_is_started_detached_and_says_how_it_ended() {
        let h = home("start");
        // A stand-in updater: writes its arguments, then that it updated.
        let updater = h.join("yori");
        std::fs::write(&updater, "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/args\"\nsleep 1\n").unwrap();
        std::fs::set_permissions(&updater, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        start(&h, &updater, Some("v0.2.0".into())).unwrap();
        let running = last(&h).unwrap();
        assert_eq!(running.asked.as_deref(), Some("0.2.0"));
        assert_eq!(running.ended, None, "it runs");
        let why = start(&h, &updater, None).unwrap_err().to_string();
        assert!(why.contains("being updated already"), "{why}");
        ended(&h.join(RECORD), UpdateEnd::Updated { version: "0.2.0+a1b2c3d".into() }).unwrap();
        assert_eq!(last(&h).unwrap().ended, Some(UpdateEnd::Updated { version: "0.2.0+a1b2c3d".into() }));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // Until its line is all there: the shell makes the file before
        // `echo` writes to it.
        let read = || std::fs::read_to_string(h.join("args")).unwrap_or_default();
        while !read().ends_with('\n') && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let args = read();
        assert_eq!(args.trim(), format!("update 0.2.0 --report {}", h.join(RECORD).display()));
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn a_bad_version_is_refused_and_an_updater_gone_without_saying_failed() {
        let h = home("refused");
        let why = start(&h, Path::new("/bin/true"), Some("0.2; rm".into())).unwrap_err().to_string();
        assert!(why.contains("isn't a version"), "{why}");
        assert!(last(&h).is_none(), "never updated");
        // A pid no system gives out (Linux's are below 2^22, macOS's below
        // 100 000): one that might be a live process makes this pass only
        // some runs.
        let gone = i32::MAX as u32;
        write(&h, &new_record(None, gone)).unwrap();
        let r = last(&h).unwrap();
        assert!(matches!(r.ended, Some(UpdateEnd::Failed { ref why }) if why.contains("stopped without saying")));
        std::fs::remove_dir_all(&h).unwrap();
    }
}
