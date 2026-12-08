//! `yori machines`'s commands, as the command line reads them, and what
//! runs each.

use crate::connect;
use anyhow::Result;
use clap::Subcommand;

/// `yori machines`'s commands. A machine is named by its
/// name here, or by at least 8 hex digits of its fingerprint.
#[derive(Subcommand)]
pub enum MachinesCommand {
    /// Dial a machine from now on, by its key, at its addresses: one that
    /// already trusts this machine as a device (`yori trust add` there).
    /// Only on this machine, never over the network.
    Add {
        /// What to call it here.
        name: String,
        /// Where to dial it: a host name or an IP address, with a port if it isn't 4710.
        #[arg(required = true)]
        addresses: Vec<String>,
        /// Its key, as `yori key` prints it there.
        #[arg(long)]
        key: String,
    },
    /// Dial a machine no more: this home's chats of its sessions are
    /// deleted at once.
    Rm {
        who: String,
        /// Don't ask.
        #[arg(long)]
        yes: bool,
    },
    /// Call a machine something else here (a label: it is dialed by key).
    Name { who: String, name: String },
    /// Give a machine the SSH address this home opens its folders in an
    /// editor over (`user@host`, or a host from your ssh config), or take
    /// it away with `--clear`. Only on this machine, never over the network.
    Ssh {
        who: String,
        /// Where ssh goes: `user@host`, or a host from your ssh config.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        address: Option<String>,
        /// The SSH port, instead of the one ssh would use.
        #[arg(long, conflicts_with = "clear")]
        port: Option<u16>,
        /// Take its SSH address away.
        #[arg(long)]
        clear: bool,
    },
    /// Dial a machine through its relay as well as at its addresses (`on`),
    /// so it is reached from anywhere, or only at its addresses (`off`).
    /// Asked of the machine too, which must be reachable now: it is at its
    /// relay while a device it lets in reaches it so. One added with a
    /// `y1:` address has it on already.
    Relay {
        who: String,
        #[arg(value_enum)]
        state: RelayState,
    },
}

/// `yori machines relay`'s `on` or `off`.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum RelayState {
    On,
    Off,
}

/// Run `yori machines`: the list, or `command`.
pub async fn run(
    command: Option<MachinesCommand>,
    json: bool,
    no_check: bool,
    dials: &yori_client::Dials,
) -> Result<()> {
    // Each asks this machine's daemon.
    let here = connect().await?;
    match command {
        None => super::list(here, json, no_check, dials).await,
        Some(MachinesCommand::Add { name, addresses, key }) => super::add(here, name, addresses, key).await,
        Some(MachinesCommand::Rm { who, yes }) => super::remove::remove(here, who, yes).await,
        Some(MachinesCommand::Name { who, name }) => super::rename(here, who, name).await,
        Some(MachinesCommand::Ssh { who, address, port, clear: _ }) => {
            super::ssh(here, who, address.map(|address| yori_proto::SshAddress { address, port })).await
        }
        Some(MachinesCommand::Relay { who, state }) => {
            super::relay::set(here, &who, matches!(state, RelayState::On), dials).await
        }
    }
}
