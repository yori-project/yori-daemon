//! An exec's bounds, outputs and end.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// Which of an exec's outputs bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// How an exec ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecEnd {
    pub code: Option<u32>,
    pub signal: Option<u32>,
    pub timed_out: bool,
    pub stdout_cut: bool,
    pub stderr_cut: bool,
}
