//! Who drives a terminal: people, how control moved, and how an ask to drive ended.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Fingerprint;
use serde::{Deserialize, Serialize};

/// How an ask to drive ended, told to the asker
/// (`ServerMsg::AskEnded`) and to the driver whose card it was
/// (`ServerMsg::AskWithdrawn`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AskOutcome {
    Handed,
    TurnedDown { by: Option<Person> },
    Cancelled,
    Moved { to: u64 },
    Unanswered,
    Ended,
}

/// Someone as control news names them: a person, as
/// driving counts people (D26), by the name and fingerprint of the
/// connection that acted, and whether they are the receiving
/// connection's own person, as the daemon decides it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub you: bool,
}

/// How control of a terminal moved: from whom to whom,
/// and how. The same values a session's history records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMove {
    pub from: Option<Person>,
    pub to: Option<Person>,
    pub how: ControlHow,
}

/// What moved control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlHow {
    Took,
    Handed { by: Person },
    HandedBack,
    FirstKey,
    Attached,
    Released,
    DriverLeft,
    Lowered { by: Option<Person>, owner: bool },
    Ended,
    TakenPrivate { by: Person },
}
