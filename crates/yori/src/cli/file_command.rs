//! `yori file`'s commands.

use clap::Subcommand;
use std::path::PathBuf;

/// `yori file`'s commands.
#[derive(Subcommand)]
pub(crate) enum FileCommand {
    /// Print a file (at most 8 MiB of it).
    Read {
        path: PathBuf,
        /// Print what it is (path, size, modified, mode, stamp) and its text as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace a file (or make it) with what stdin holds, atomically, keeping its mode. At most 8 MiB.
    Write {
        path: PathBuf,
        /// Write what this file holds instead of stdin.
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
        /// Only if it is still as this stamp (from `yori file read --json`) says.
        #[arg(long, value_name = "STAMP")]
        if_unchanged: Option<yori_proto::Stamp>,
        #[arg(long)]
        json: bool,
    },
    /// Replace each --old text (which must be there exactly once) with the
    /// --new after it, in order: all of them, or none.
    Edit {
        path: PathBuf,
        #[arg(long, required = true)]
        old: Vec<String>,
        #[arg(long, required = true)]
        new: Vec<String>,
        /// Only if it is still as this stamp (from `yori file read --json`) says.
        #[arg(long, value_name = "STAMP")]
        if_unchanged: Option<yori_proto::Stamp>,
        #[arg(long)]
        json: bool,
    },
    /// List a folder (this one if none is given), hidden files too.
    Ls {
        path: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}
