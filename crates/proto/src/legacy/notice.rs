//! News about one connection on one terminal, and the words a client matches for it.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Person;
use serde::{Deserialize, Serialize};

/// News about one connection on one terminal, told only
/// to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    KeysGoNowhere { driver: Option<Person> },
    InputStopped,
    InputTakenAgain,
    InputRefusedOnce,
}
