//! Pruning unused browser tools folders on daemon startup and fetching
//! missing tools in the background for standalone release installs
//! (respecting `check_for_updates = false`).

use crate::Daemon;
use crate::config::Launch;
use crate::log::log;
use std::path::{Path, PathBuf};
use std::time::Duration;
use yori_browser_tools::pins::{self, Platform};
use yori_browser_tools::store::{InstalledState, Store, beside_yori};

const RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);

impl Daemon {
    /// Prune unused browser tools from `home`, and on release installs without
    /// a bundled package beside `yori` (and with `check_for_updates = true`),
    /// fetch missing tools in the background.
    pub(crate) fn tend_browser_tools(&self, home: &Path) {
        let Some(platform) = Platform::current() else { return };
        let wanted = pins::wanted_id(platform);
        let store = Store::in_home(home);
        let log_sink = self.config.log.clone();
        let wanted_for_prune = wanted.clone();
        let store_for_prune = store.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(why) = store_for_prune.prune(wanted_for_prune.as_deref()) {
                log!(log_sink, "yori: pruning old browser tools: {why:#}");
            }
        });

        let Some(id) = wanted else { return };
        let Launch::Process { exe } = &self.config.launch else { return };
        if !self.identity.settings().check_for_updates
            || !yori_version::Version::parse(&self.config.build.version).released
        {
            return;
        }
        if beside_yori(exe, platform).is_some() {
            return;
        }
        let task = FetchTask {
            me: self.me.clone(),
            store,
            home: home.to_path_buf(),
            exe: exe.clone(),
            id,
            log_sink: self.config.log.clone(),
        };
        let guard = crate::TaskGuard::spawn(fetch_loop(task));
        *self.browser_tools_tending.lock().unwrap() = Some(guard);
    }
}

struct FetchTask {
    me: std::sync::Weak<Daemon>,
    store: Store,
    home: PathBuf,
    exe: PathBuf,
    id: String,
    log_sink: crate::log::Log,
}

async fn fetch_loop(task: FetchTask) {
    loop {
        if task.me.upgrade().is_none() {
            return;
        }
        let (check_store, check_id) = (task.store.clone(), task.id.clone());
        let ready = tokio::task::spawn_blocking(move || {
            matches!(check_store.check_installed(&check_id), Ok(InstalledState::Ready(_)))
        })
        .await
        .unwrap_or(false);
        if ready {
            return;
        }
        let out = tokio::process::Command::from(crate::platform::command::new(&task.exe))
            .args(["browser", "tools", "--get"])
            .env("YORI_HOME", &task.home)
            .output()
            .await;
        match out {
            Ok(out) if out.status.success() => {
                log!(task.log_sink, "yori: fetched browser tools ({})", task.id);
                return;
            }
            Ok(out) => {
                let why = String::from_utf8_lossy(&out.stderr);
                log!(task.log_sink, "yori: background browser tools fetch failed (retrying hourly): {}", why.trim());
            }
            Err(why) => {
                log!(task.log_sink, "yori: background browser tools fetch failed (retrying hourly): {why}");
            }
        }
        tokio::time::sleep(RETRY_INTERVAL).await;
    }
}
