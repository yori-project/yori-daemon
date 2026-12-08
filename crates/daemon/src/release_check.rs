//! Noticing a new release: the daemon learns the
//! latest signed release at start and then every five minutes, and tells
//! every Owner of the machine (`Release`), so no client asks or guesses.
//!
//! The daemon fetches and checks nothing itself: it runs its own `yori`
//! as `yori update --check`, which fetches the latest release's checksum
//! list and its signature, checks them with the key built into that
//! `yori`, and prints the version they are signed as. So where releases
//! are, how they are fetched and the key stay in one place, the one
//! `Update` installs with ([`crate::update`]). One check runs at a time:
//! the next begins `release_check` ([`proto::timers`]) after the last
//! ended.
//!
//! A check that fails (no network, the host down, a list the key didn't
//! sign, nothing published) changes nothing: what was told stays told,
//! and the next check is the retry. The log says the first failure, and
//! no more until a check has succeeded again.
//!
//! Only `yori daemon` checks ([`Daemon::check_for_releases`]), and only
//! with `check_for_updates` on in `config.toml`: a daemon with no `yori`
//! of its own (an in-process one) never does, and tells every owner
//! `None`.

use crate::log::log;
use crate::{Conn, Daemon, TaskGuard};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::release::ReleaseVersion;
use yori_proto::{self as proto, ServerMsg};

/// The newest signed release this daemon knows of: `None` until a check
/// has succeeded.
pub(crate) struct Latest(watch::Sender<Option<String>>);

impl Default for Latest {
    fn default() -> Latest {
        Latest(watch::channel(None).0)
    }
}

impl Latest {
    /// A check found `version` signed: kept, and told if it is news.
    fn learned(&self, version: String) {
        self.0.send_if_modified(|latest| {
            let news = latest.as_deref() != Some(version.as_str());
            if news {
                *latest = Some(version);
            }
            news
        });
    }
}

impl Daemon {
    /// Check for new releases for as long as the task this returns is
    /// kept (`yori daemon` keeps it). `None`, checking nothing: with
    /// `check_for_updates = false`, or no `yori` to check with
    /// ([`crate::Config::updater`]).
    pub fn check_for_releases(self: &Arc<Self>) -> Option<ReleaseChecks> {
        if !self.identity.settings().check_for_updates {
            log!(self.config.log, "yori: not checking for new releases: check_for_updates = false in config.toml");
            return None;
        }
        let updater = self.config.updater.clone()?;
        let me = Arc::downgrade(self);
        let task = TaskGuard::spawn(async move {
            let mut failing = false;
            loop {
                let checked = latest_signed(&updater).await;
                let Some(daemon) = me.upgrade() else { return };
                daemon.checked_for_a_release(checked, &mut failing);
                drop(daemon);
                tokio::time::sleep(proto::timers::get().release_check).await;
            }
        });
        Some(ReleaseChecks { _task: task })
    }

    /// Take what a check found. `failing`: the last one failed, and the
    /// log has said so.
    fn checked_for_a_release(&self, checked: Result<String>, failing: &mut bool) {
        match checked {
            Ok(version) => {
                *failing = false;
                self.latest_release.learned(version);
            }
            Err(e) if !*failing => {
                *failing = true;
                let every = proto::timers::get().release_check.as_secs();
                log!(
                    self.config.log,
                    "yori: couldn't check for a new release (tried again every {every} s; said once until a check \
                     succeeds): {e:#}"
                );
            }
            Err(_) => {}
        }
    }
}

/// The daemon's checks for new releases: they stop when this is dropped.
pub struct ReleaseChecks {
    _task: TaskGuard,
}

/// Tell `conn` the latest release now, and again each time it changes,
/// until the task this returns is dropped: only an Owner of the machine,
/// and only a client that reads `Release`. The first is
/// queued before this returns, so before the answer to anything the
/// connection asks.
pub(crate) async fn tell(latest: &Latest, conn: &Conn) -> Option<TaskGuard> {
    if !conn.grant.owns_machine() || conn.version < proto::RELEASE_SINCE {
        return None;
    }
    let mut latest = latest.0.subscribe();
    let out = conn.out.clone();
    let now = latest.borrow_and_update().clone();
    out.send((0, ServerMsg::Release { latest: now })).await.ok()?;
    Some(TaskGuard::spawn(async move {
        while latest.changed().await.is_ok() {
            let now = latest.borrow_and_update().clone();
            if out.send((0, ServerMsg::Release { latest: now })).await.is_err() {
                return;
            }
        }
    }))
}

/// Run `updater update --check`: the version the latest release is signed
/// as. It is killed if this is dropped first.
async fn latest_signed(updater: &Path) -> Result<String> {
    let mut check = tokio::process::Command::new(updater);
    check
        .args(["update", "--check"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        // Not one of a terminal's: ending it never ends the check.
        .env_remove(crate::holder::sweep::TOKEN_VAR);
    // SAFETY: it only sets descriptor flags, which is async-signal-safe.
    unsafe {
        check.pre_exec(|| {
            // The home's lock and the daemon's sockets aren't the check's
            // to hold: a restart would wait for it to let go of them.
            crate::platform::fds::close_on_exec_from(3);
            Ok(())
        });
    }
    let ran = check.output().await.with_context(|| format!("running {} update --check", updater.display()))?;
    if !ran.status.success() {
        let why = String::from_utf8_lossy(&ran.stderr);
        bail!("{}", why.trim().strip_prefix("yori: ").unwrap_or(why.trim()));
    }
    let said = String::from_utf8_lossy(&ran.stdout);
    let version = said.trim();
    // Told to clients as it is: only ever a version, written one way.
    if ReleaseVersion::parse(version).is_none_or(|v| v.to_string() != version) {
        bail!("the latest release says it is {version:?}, which isn't a version");
    }
    Ok(version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `yori` in a scratch folder: a script that runs
    /// `body` for `update --check`.
    fn updater(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yori-release-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yori");
        std::fs::write(&path, format!("#!/bin/sh\n[ \"$*\" = \"update --check\" ] || exit 9\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    fn remove(updater: &Path) {
        std::fs::remove_dir_all(updater.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn a_check_is_the_version_yori_prints_once_it_checked_the_signature() {
        let yori = updater("signed", "echo 0.4.18");
        assert_eq!(latest_signed(&yori).await.unwrap(), "0.4.18");
        remove(&yori);
    }

    #[tokio::test]
    async fn a_check_that_fails_or_prints_anything_but_a_version_is_an_error() {
        let refused = updater("refused", "echo \"yori: SHA256SUMS isn't signed by Yori's release key\" >&2; exit 1");
        let why = latest_signed(&refused).await.unwrap_err().to_string();
        assert_eq!(why, "SHA256SUMS isn't signed by Yori's release key");
        remove(&refused);
        for (name, printed) in [("words", "soon"), ("build", "0.4.18+a1b2c3d"), ("zeros", "0.04.18"), ("none", "")] {
            let yori = updater(name, &format!("echo '{printed}'"));
            let why = latest_signed(&yori).await.unwrap_err().to_string();
            assert!(why.contains("isn't a version"), "{printed:?}: {why}");
            remove(&yori);
        }
        let gone = std::env::temp_dir().join("yori-release-check-no-such-yori");
        assert!(latest_signed(&gone).await.unwrap_err().to_string().contains("update --check"));
    }

    #[test]
    fn only_a_change_of_the_latest_release_is_news() {
        let latest = Latest::default();
        let mut told = latest.0.subscribe();
        assert_eq!(*told.borrow_and_update(), None, "before any check");
        latest.learned("0.4.18".into());
        assert!(told.has_changed().unwrap());
        assert_eq!(told.borrow_and_update().as_deref(), Some("0.4.18"));
        latest.learned("0.4.18".into());
        assert!(!told.has_changed().unwrap(), "the same one again is no news");
        latest.learned("0.4.19".into());
        assert_eq!(told.borrow_and_update().as_deref(), Some("0.4.19"));
    }
}
