//! Native fork results retain the distinction between refusal and uncertainty.

use crate::Error;
use std::fmt;

/// Why a native fork did not return a confirmed destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForkError {
    /// The request was refused before dispatch; no child was started.
    Refused(String),
    /// A child may exist. Never automatically retry this request.
    Unknown(Error),
}

impl fmt::Display for ForkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => formatter.write_str(reason),
            Self::Unknown(error) => write!(formatter, "the fork outcome is unknown: {error}"),
        }
    }
}

impl std::error::Error for ForkError {}
