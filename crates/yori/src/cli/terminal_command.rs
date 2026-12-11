//! The commands for the terminals themselves: `yori ls`, `ports`,
//! `attach`, `kill`, `rm` and `keep`.

use super::On;
use crate::kill::kill;
use crate::ls::ls;
use crate::machines::Target;
use crate::ports::ports;
use crate::{attach, saying};
use anyhow::Result;
use clap::Subcommand;
use yori_proto::ClientMsg;

/// The commands for the terminals themselves.
#[derive(Subcommand)]
pub(crate) enum TerminalCommand {
    /// List the sessions, each with its terminals and their ids.
    Ls {
        #[command(flatten)]
        on: On,
        /// This machine's and every machine's this home dials, each under its name.
        #[arg(long, conflicts_with = "on")]
        all: bool,
    },
    /// List the TCP ports each terminal's programs listen on, with the
    /// address each listens at (an owner of the machine only).
    Ports {
        /// Another machine this home dials (`yori machines`), not this one.
        machine: Option<String>,
        /// Every TCP port your programs there listen on, in a terminal or not.
        #[arg(long)]
        all: bool,
    },
    /// Join a terminal: `<session>/<terminal>` (by name or number),
    /// `<session>` when it has one, or its id (`#9e3779b97f4a7c15`, from
    /// `yori ls`). Ctrl-] then ? shows the keys.
    Attach {
        terminal: String,
        #[command(flatten)]
        on: On,
    },
    /// End a terminal's program: `<session>/<terminal>`, `<session>` when it
    /// has one, or its id (with --all, every terminal in the session).
    Kill {
        terminal: String,
        /// End every terminal in the session.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        on: On,
    },
    /// Remove an exited terminal from the list (it stays listed, with its
    /// last screen, until it is removed).
    Rm {
        terminal: String,
        #[command(flatten)]
        on: On,
    },
    /// Keep a running terminal: if its program is gone without ending by
    /// itself (a reboot, or its holder died), it comes back as a fresh login
    /// shell in its last folder. With --off, it no longer is.
    Keep {
        terminal: String,
        /// Stop keeping it.
        #[arg(long)]
        off: bool,
        #[command(flatten)]
        on: On,
    },
}

impl TerminalCommand {
    /// Run it.
    pub(crate) async fn run(self, dials: &yori_client::Dials, saying: &saying::Saying) -> Result<()> {
        match self {
            TerminalCommand::Ls { on, all } => ls(on.on.as_deref(), all, dials).await,
            TerminalCommand::Ports { machine, all } => ports(machine.as_deref(), all, dials).await,
            TerminalCommand::Attach { terminal, on } => {
                let target = Target::of(on.on.as_deref()).await?;
                attach::run(target, terminal.clone(), terminal, dials, saying).await
            }
            TerminalCommand::Kill { terminal, all, on } => {
                kill(&Target::of(on.on.as_deref()).await?, &terminal, all, dials).await
            }
            TerminalCommand::Rm { terminal, on } => remove(terminal, on, dials).await,
            TerminalCommand::Keep { terminal, off, on } => keep(terminal, off, on, dials).await,
        }
    }
}

/// `yori rm`: take an exited terminal off the list.
async fn remove(terminal: String, on: On, dials: &yori_client::Dials) -> Result<()> {
    let mut conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
    conn.request(|id| ClientMsg::Remove { id, terminal: terminal.clone() }).await?;
    println!("removed {terminal}");
    Ok(())
}

/// `yori keep`: keep a running terminal, or with `off` no longer.
async fn keep(terminal: String, off: bool, on: On, dials: &yori_client::Dials) -> Result<()> {
    let mut conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
    conn.request(|id| ClientMsg::Keep { id, terminal: terminal.clone(), keep: !off }).await?;
    if off {
        println!("{terminal} is no longer kept");
    } else {
        println!("{terminal} is kept: it comes back as a fresh shell if its program is gone");
    }
    Ok(())
}
