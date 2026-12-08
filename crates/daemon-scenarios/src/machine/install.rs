//! What `just install` runs, with this workspace's `scripts/install.sh`.

use anyhow::Result;
use yori_scenario::Machine;

/// Installing a new build on a machine as `just install` does.
pub trait MachineInstall {
    /// What `just install` runs, as a shell command line for a person to
    /// type into one of their terminals: this workspace's
    /// `scripts/install.sh` installing a new build into a scratch install
    /// dir. (`just install` itself would build in release mode and install
    /// into the real `~/.local/bin`.)
    fn install_command(&self) -> impl Future<Output = Result<String>> + Send;
}

impl MachineInstall for Machine {
    async fn install_command(&self) -> Result<String> {
        self.install_command_running(&crate::builds::workspace().join("scripts").join("install.sh")).await
    }
}
