//! The commands that orchestrate terminals and their agents: `yori run`,
//! `send`, `keys`, `read`, `wait` and `agents`.

use super::On;
use crate::{orchestrate, orchestrated};
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

/// The commands that orchestrate terminals and their agents.
#[derive(Subcommand)]
pub(crate) enum OrchestrateCommand {
    /// From inside a terminal, start a helper of it: a terminal in its
    /// session, started as its starter, that ends with it (unless
    /// --outlive), in no tab. Prints its address once it runs.
    Run {
        /// Its name in the session (only numbered without it).
        #[arg(long)]
        name: Option<String>,
        /// Where it starts (the folder you're in, without it).
        #[arg(long, value_name = "FOLDER")]
        cwd: Option<PathBuf>,
        /// It keeps running when this terminal's program ends.
        #[arg(long)]
        outlive: bool,
        /// Sent to it, as `yori send` would, once it is ready (it first
        /// reports a state other than working).
        #[arg(long, value_name = "TEXT")]
        task: Option<String>,
        /// How long to wait for it to be ready for its task.
        #[arg(long, value_name = "SECS", default_value_t = orchestrate::READY_TIMEOUT)]
        ready_timeout: u64,
        /// Print one JSON object when it ends.
        #[arg(long)]
        json: bool,
        /// The program to run, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Type text into a terminal as an agent does, then Enter: once nobody
    /// has typed in it for a second, never while another person drives it,
    /// never taking control.
    Send {
        terminal: String,
        /// The text (`-` reads it from stdin), at most 1 MiB.
        text: String,
        /// Don't press Enter after it.
        #[arg(long)]
        no_enter: bool,
        /// Print one JSON object when it ends.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
    /// Press named keys in a terminal as an agent does (`enter`, `esc`,
    /// `up`, `pageup`, `f5`, `ctrl-c`, `shift-tab`), in its modes.
    Keys {
        terminal: String,
        #[arg(required = true)]
        keys: Vec<String>,
        /// Print one JSON object when it ends.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
    /// Print a terminal's screen as text, without attaching.
    Read {
        terminal: String,
        /// Lines of its history before the screen (at most 10000).
        #[arg(long, value_name = "LINES", default_value_t = 0)]
        history: u32,
        /// Print one JSON object instead.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
    /// Wait until each terminal's agent has finished the turn it was last
    /// asked for, needs you, failed or exited (exit 0, 3, 4, 5), or the
    /// timeout passes (124).
    Wait {
        terminals: Vec<String>,
        /// Every running helper of the terminal this runs in.
        #[arg(long, conflicts_with = "terminals")]
        helpers: bool,
        /// Give up after this many seconds (at most 86400).
        #[arg(long, value_name = "SECS", default_value_t = orchestrate::WAIT_TIMEOUT)]
        timeout: u64,
        /// Print one JSON object when it ends.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
    /// List every agent, most urgent first: what needs you, what has
    /// finished, what works, what is idle.
    Agents {
        /// This machine's and every machine's this home dials.
        #[arg(long, conflicts_with = "on")]
        all: bool,
        /// Only agents you started, and their helpers.
        #[arg(long)]
        mine: bool,
        /// Print one JSON object instead.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        on: On,
    },
}

impl OrchestrateCommand {
    /// Run it, and exit with its code.
    pub(crate) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        match self {
            OrchestrateCommand::Run { name, cwd, outlive, task, ready_timeout, json, command } => {
                let ask = orchestrate::Run { name, cwd, outlive, task, ready_timeout, command };
                orchestrated(json, orchestrate::run(ask, dials), dials).await
            }
            OrchestrateCommand::Send { terminal, text, no_enter, json, on } => {
                orchestrated(json, orchestrate::send(on.on.as_deref(), &terminal, &text, !no_enter, dials), dials).await
            }
            OrchestrateCommand::Keys { terminal, keys, json, on } => {
                orchestrated(json, orchestrate::keys(on.on.as_deref(), &terminal, &keys, dials), dials).await
            }
            OrchestrateCommand::Read { terminal, history, json, on } => {
                orchestrated(json, orchestrate::read(on.on.as_deref(), &terminal, history, dials), dials).await
            }
            OrchestrateCommand::Wait { terminals, helpers, timeout, json, on } => {
                orchestrated(json, orchestrate::wait(on.on.as_deref(), &terminals, helpers, timeout, dials), dials)
                    .await
            }
            OrchestrateCommand::Agents { all, mine, json, on } => {
                orchestrated(json, orchestrate::agents(on.on.as_deref(), all, mine, dials), dials).await
            }
        }
    }
}
