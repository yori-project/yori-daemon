//! What `yori` is asked: its arguments and commands, as clap reads them.
//! The commands come in groups, each flattened into [`Command`] in the
//! order `yori help` lists them, and each group runs its own commands.

mod access_command;
mod agent_tools;
mod browser_command;
mod file_command;
mod forward_command;
mod invite_command;
mod layout_command;
mod new_command;
mod orchestrate_command;
mod process_command;
mod remote_command;
mod sandbox_command;
mod sharing_command;
mod terminal_command;
mod trust_command;
mod upkeep_command;

use access_command::AccessCommand;
pub(crate) use browser_command::{BrowserArgs, BrowserSubcommand};
use clap::{Parser, Subcommand};
use new_command::NewArgs;
pub(crate) use process_command::DaemonArgs;
use process_command::ProcessCommand;
use remote_command::RemoteCommand;
pub(crate) use sandbox_command::{MountSubcommand, NetworkChoice, ResourceChoice, SandboxArgs, SandboxSubcommand};
pub(crate) use sharing_command::SharingCommand;
use terminal_command::TerminalCommand;
use upkeep_command::UpkeepCommand;

#[derive(Parser)]
#[command(name = "yori", version = shown_version(), about = "Terminals that keep running, in sessions you can share")]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Command,
}

/// What `yori --version` says after `yori`: `0.2.0 (a1b2c3d)`. A line follows
/// it when a newer release is out ([`newer_release`](crate::newer_release)).
fn shown_version() -> &'static str {
    static SHOWN: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| yori_version::Version::parse(yori_version::stamped!()).shown());
    &SHOWN
}

/// `--on <machine>`: the command is for another machine this
/// home dials, by its name in `yori machines` or a fingerprint prefix.
#[derive(clap::Args, Clone)]
pub(crate) struct On {
    /// Do it on another machine this home dials (`yori machines`), not this one.
    #[arg(long, value_name = "MACHINE", global = true)]
    pub(crate) on: Option<String>,
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// Run this machine's daemon in the foreground (other commands start it when needed).
    Daemon(DaemonArgs),
    /// Start a session with one terminal and attach to it; with --in, start
    /// another terminal in a session. A session is named after the folder
    /// you're in (its repository's name, else the folder's; `api`, then
    /// `api-2`). Names are set once and never change.
    New(NewArgs),
    /// Remember a foreground agent's conversation ID from hook JSON on stdin.
    RememberChat,
    /// Control an embedded browser pane in an attached Yori app (or run MCP).
    Browser(BrowserArgs),
    /// Manage this machine's daemon-hosted sandbox VM.
    Sandbox(SandboxArgs),
    /// Inspect, check or switch window layouts on this machine.
    Layout(layout_command::LayoutArgs),
    #[command(flatten)]
    AgentTools(agent_tools::AgentTools),
    #[command(flatten)]
    Terminal(TerminalCommand),
    #[command(flatten)]
    Upkeep(UpkeepCommand),
    #[command(flatten)]
    Remote(RemoteCommand),
    #[command(flatten)]
    Access(AccessCommand),
    #[command(flatten)]
    Sharing(SharingCommand),
    #[command(flatten)]
    Process(ProcessCommand),
}
