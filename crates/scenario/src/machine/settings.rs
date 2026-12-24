//! The settings a machine's daemon reads from its home: loopback only, the
//! run's timers and `PATH`, and what a story sets.

use super::starting::StartedBy;
use crate::stand_ins::STAND_INS;
use anyhow::{Context as _, Result};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;

/// What a machine's `config.toml` says of looking for new releases until a
/// scenario about them says otherwise (`Machine::sets_check_for_updates`):
/// no run's daemon ever asks the real releases' host, whatever starts it.
pub(crate) const NEVER_CHECKS: &str = "check_for_updates = false";

/// What the harness writes in a machine's `config.toml` before its daemon
/// starts: always that it listens on loopback only and
/// whether it has a home relay (the run's own, or none: never the hosted
/// one), and the settings the scenario gave.
#[derive(Debug, Clone, Default)]
pub(crate) struct Settings {
    pub idle_timeout: Option<Duration>,
    /// The run's LAN (`crate::lan`), where it announces and browses.
    pub lan: Option<SocketAddr>,
    /// Programs its `PATH` leaves out (`MachineBuilder::without`).
    pub without: Vec<String>,
    /// Its home relay, as `network.relay` writes one (`crate::relay`): the
    /// run's own, never a real one. `None` is `"off"`.
    pub relay: Option<String>,
    /// Where its processes fetch releases from: the run's release host
    /// (`crate::RunReleaseHost`), never the real one.
    pub releases: Option<String>,
    /// The `yori` its daemon runs (`MachineBuilder::running`), if not this
    /// build's.
    pub binary: Option<std::path::PathBuf>,
    /// Who starts its daemon (`MachineBuilder::started_by_its_service_manager`).
    pub started_by: StartedBy,
    pub shell: Option<std::path::PathBuf>,
}

/// The variable a `yori` reads the place it fetches releases from from.
pub(crate) const RELEASES_VAR: &str = "YORI_RELEASES";

/// What the run gives every daemon a machine starts: its LAN, never a real
/// one, and its release host, never the real one.
pub(crate) fn from_the_run(lan: Option<SocketAddr>, releases: Option<&str>) -> Vec<(&'static str, String)> {
    let lan = lan.map(|at| (yori_net::nearby::TEST_LAN_VAR, at.to_string()));
    lan.into_iter().chain(releases.map(|at| (RELEASES_VAR, at.to_string()))).collect()
}

/// The `PATH` a machine's daemon (and so its terminals and commands) runs
/// with: its stand-ins' folder (`.bin/`, [`install_stand_ins`]), then its
/// `.path/` folder when it is a machine without some program, otherwise
/// `/usr/bin:/bin`.
pub(crate) fn path_for(home: &Path) -> String {
    let own = home.join(".path");
    let rest = if own.is_dir() { own.display().to_string() } else { "/usr/bin:/bin".to_string() };
    format!("{}:{rest}", home.join(STAND_INS).display())
}

impl Settings {
    pub(super) fn shell(&self) -> &Path {
        self.shell.as_deref().unwrap_or(Path::new("/bin/sh"))
    }

    pub(super) fn text(&self) -> String {
        let mut text = String::from(
            "# Written by the scenario harness: this machine's daemon listens on\n\
             # loopback only, never on a real network.\n\
             [network]\n\
             listen = [\"127.0.0.1\"]\n",
        );
        if let Some(d) = self.idle_timeout {
            let idle = d.as_secs().clamp(3, 300);
            text.push_str(&format!("idle_timeout = {idle}\nkeepalive = {}\n", (idle / 2).max(1)));
        }
        text.push_str(&format!("relay = \"{}\"\n", self.relay.as_deref().unwrap_or("off")));
        text
    }

    /// Write `config.toml` into a new home, private like the rest of it:
    /// the machine calls itself `name` (as it is called in the story, and
    /// as it tells a machine it pairs with), whatever the host is called.
    pub(super) async fn write(&self, home: &Path, name: &str) -> Result<()> {
        let path = home.join(crate::paths::SETTINGS_FILE);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .await
            .with_context(|| format!("writing {}", path.display()))?;
        let text = format!("name = \"{name}\"\n{NEVER_CHECKS}\n{}", self.text());
        file.write_all(text.as_bytes()).await?;
        file.flush().await?;
        Ok(())
    }
}
