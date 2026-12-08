//! A command run on the machine without a terminal, and how it ended.

use bytes::Bytes;
use std::path::PathBuf;

/// A command to run on the machine without a terminal ([`crate::Client::exec`];
/// protocol.md, Exec): through the user's login shell there, under a
/// terminal's limits, ended at its timeout or when this client goes away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exec {
    /// The command and its arguments.
    pub argv: Vec<String>,
    /// Where it runs: absolute, or from the machine's home (its home if not given).
    pub cwd: Option<PathBuf>,
    /// Added to its environment.
    pub env: Vec<(String, String)>,
    /// Its input (at most 1 MiB); none if not given.
    pub stdin: Option<Bytes>,
    /// When it is ended (1 s to an hour; 60 s if not given).
    pub timeout: Option<std::time::Duration>,
}

/// How an [`Exec`] ended, with all of its output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    /// Its exit code, if it exited.
    pub code: Option<u32>,
    /// The signal that ended it, if one did.
    pub signal: Option<u32>,
    /// It ran past its timeout, and was ended.
    pub timed_out: bool,
    /// What it wrote to stdout (at most 1 MiB).
    pub stdout: Bytes,
    /// What it wrote to stderr (at most 1 MiB).
    pub stderr: Bytes,
    /// It wrote more to stdout than was sent.
    pub stdout_cut: bool,
    /// The same, for stderr.
    pub stderr_cut: bool,
}
