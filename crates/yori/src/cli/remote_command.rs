//! Working on a machine without a terminal: `yori exec`, `file`, `put`
//! and `forward`.

use super::On;
use super::file_command::FileCommand;
use super::forward_command::ForwardArgs;
use crate::machines::{self, Target};
use crate::remote;
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

/// The commands that work on a machine without a terminal.
#[derive(Subcommand)]
pub(crate) enum RemoteCommand {
    /// Run a command on this machine without a terminal, through your login
    /// shell, in the folder you're in (with --on, in that machine's home):
    /// its output, then its exit code as yours (128 and the signal if one
    /// ended it, 124 if it ran past its timeout). Each output is cut at 1 MiB.
    Exec {
        /// End it after this many seconds (1 to 3600).
        #[arg(long, value_name = "SECONDS", default_value_t = yori_proto::EXEC_TIMEOUT)]
        timeout: u32,
        /// Run it in this folder instead.
        #[arg(long, value_name = "FOLDER")]
        cwd: Option<PathBuf>,
        /// Add NAME=VALUE to its environment (again for more).
        #[arg(long, value_name = "NAME=VALUE")]
        env: Vec<String>,
        /// Give it what this reads from its stdin (at most 1 MiB); otherwise its input is empty.
        #[arg(long)]
        stdin: bool,
        /// Print one JSON object when it ends: code, signal, timed_out, stdout, stderr, and whether each was cut.
        #[arg(long)]
        json: bool,
        /// The command, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
        #[command(flatten)]
        on: On,
    },
    /// Read, write, edit or list files on this machine. A relative path is
    /// from the folder you're in (with --on, from that machine's home);
    /// symlinks are followed.
    File {
        #[command(subcommand)]
        command: FileCommand,
        #[command(flatten)]
        on: On,
    },
    /// Put a file next to a terminal: it goes in a private folder for that
    /// terminal (removed with it), and its path is printed, for the program
    /// there to read. An owner of the session, or the terminal's driver.
    Put {
        /// The file to send, or `-` for stdin (then say --name). At most 64 MiB.
        file: PathBuf,
        /// The terminal: `<session>/<terminal>`, `<session>` when it has one, or its id.
        #[arg(long, value_name = "TERMINAL")]
        to: String,
        /// Call it this (the file's own name otherwise). A name already there is kept; this one gets the next free name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        on: On,
    },
    /// Open a machine's port on this device: `yori forward build:3000`,
    /// and localhost:3000 here reaches what listens at port 3000 on
    /// build's loopback (at another port here when 3000 is taken, said).
    /// This device's daemon holds it until --stop, or it stops; it prints
    /// where it listens and returns. An owner of that machine only.
    Forward(ForwardArgs),
}

impl RemoteCommand {
    /// Run it.
    pub(crate) async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        match self {
            RemoteCommand::Exec { timeout, cwd, env, stdin, json, command, on } => {
                let ask = remote::Exec { argv: command, cwd, env, timeout: Some(timeout), stdin, json };
                let conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
                let code = remote::exec(conn, ask).await?;
                machines::close_all(dials).await;
                std::process::exit(code);
            }
            RemoteCommand::File { command, on } => file(command, on, dials).await,
            RemoteCommand::Forward(args) => args.run(dials).await,
            RemoteCommand::Put { file, to, name, on } => {
                let conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
                remote::put(conn, file, to, name).await
            }
        }
    }
}

/// `yori file`: one of its commands, on the machine `on` names.
async fn file(command: FileCommand, on: On, dials: &yori_client::Dials) -> Result<()> {
    let conn = Target::of(on.on.as_deref()).await?.connect(dials).await?;
    match command {
        FileCommand::Read { path, json } => remote::read(conn, path, json).await,
        FileCommand::Write { path, from, if_unchanged, json } => {
            remote::write(conn, path, from, if_unchanged, json).await
        }
        FileCommand::Edit { path, old, new, if_unchanged, json } => {
            remote::edit(conn, path, remote::Edits { old, new }, if_unchanged, json).await
        }
        FileCommand::Ls { path, json } => remote::ls(conn, path.unwrap_or_else(|| PathBuf::from(".")), json).await,
    }
}
