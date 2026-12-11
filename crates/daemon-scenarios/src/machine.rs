//! The daemon's end's steps of a machine, as extension traits on the core's
//! `Machine`: what only this workspace's daemon, through its own crate,
//! knows of it.

mod at_relay;
mod file_numbers;
mod install;
mod kept_folders;
mod network_settings;
mod port_lookups;
mod processes;

pub use at_relay::MachineAtRelay;
pub use file_numbers::{FileNumbers, MachineFileNumbers};
pub use install::MachineInstall;
pub use kept_folders::MachineKeptFolders;
pub use network_settings::MachineNetworkSettings;
pub use port_lookups::MachinePortLookups;
pub use processes::{MachineProcesses, TerminalProcesses};
