//! Why a request was refused, as a value.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Person;
use serde::{Deserialize, Serialize};

/// Why a request was refused, as a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    NotNow { by: Person, seconds: u32 },
    NotFound,
    NotAllowed,
    DrivenBy { by: Person },
    Busy,
    Ended,
    InputStopped,
    NotInTerminal,
    TooManyHelpers { most: u32 },
}
