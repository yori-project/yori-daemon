//! The network settings a machine's daemon runs with, as the daemon itself
//! reads them (`yori_daemon::settings`): an in-process daemon's own, or what
//! a process machine's daemon read from its `config.toml`.

use crate::in_process::InProcessDaemon;
use anyhow::{Context as _, Result, bail};
use yori_daemon::settings::{Network, Settings};
use yori_scenario::{Machine, Mode};

/// The settings a machine's daemon runs with.
pub trait MachineNetworkSettings {
    /// The network settings its daemon runs with: an in-process daemon's
    /// own, or what a process machine's daemon read from its `config.toml`
    /// (the daemon's own reader), once its `Net` says nothing in that file
    /// was ignored.
    fn network_settings(&self) -> impl Future<Output = Result<Network>> + Send;
}

impl MachineNetworkSettings for Machine {
    async fn network_settings(&self) -> Result<Network> {
        match self.mode() {
            Mode::Added(_) => {
                let added = self.added::<InProcessDaemon>().context("a machine of another kind")?;
                Ok(added.daemon().settings().network.clone())
            }
            Mode::Process => {
                let net = self.net_status().await?;
                let file = yori_daemon::settings::SETTINGS_FILE;
                if let Some(p) = net.problems.iter().find(|p| p.contains(file)) {
                    bail!("{}'s daemon ignored part of its {file}: {p}", self.name());
                }
                Ok(Settings::load(self.home()).0.network)
            }
        }
    }
}

#[cfg(test)]
mod tests;
