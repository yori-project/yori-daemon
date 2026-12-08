//! An exec's bounds, outputs and end.

use serde::{Deserialize, Serialize};

/// The most of each of an exec's output streams (stdout, stderr) that is
/// sent; the rest is read and dropped, and its end says it was cut.
pub const MAX_EXEC_OUTPUT: usize = 1 << 20;

/// The most input an exec may be given (its stdin).
pub const MAX_EXEC_INPUT: usize = 1 << 20;

/// The most bytes an exec's arguments and environment may take together.
pub const MAX_EXEC_ARGS: usize = 256 << 10;

/// An exec's timeout when it names none, in seconds.
pub const EXEC_TIMEOUT: u32 = 60;

/// The longest timeout an exec may name, in seconds.
pub const MAX_EXEC_TIMEOUT: u32 = 60 * 60;

/// Which of an exec's outputs bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// How an exec ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecEnd {
    /// Its exit code, if it exited.
    pub code: Option<u32>,
    /// The signal that ended it, if one did.
    pub signal: Option<u32>,
    /// It ran past its timeout, and was ended.
    pub timed_out: bool,
    /// It wrote more than [`MAX_EXEC_OUTPUT`] to stdout: the rest wasn't sent.
    pub stdout_cut: bool,
    /// The same, for stderr.
    pub stderr_cut: bool,
}
