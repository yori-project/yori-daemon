//! News about one connection on one terminal, and the words a client matches for it.

use crate::Person;
use serde::{Deserialize, Serialize};

/// How a terminal's notice (an `Error` without an id on its channel) that
/// its driver's input is delivered again ends, after a refusal: news that
/// refuses and loses nothing. No other notice ends so.
pub const INPUT_TAKEN_AGAIN: &str = "your input is delivered again";

/// That notice, whole, for the terminal at `address` (as `Attached` named
/// it): what a client matches exactly to tell it from a refusal. A proper
/// message of its own waits for the protocol's reset to version 1.
pub fn input_taken_again(address: &str) -> String {
    format!("{address} takes input again: {INPUT_TAKEN_AGAIN}")
}

/// The notice, whole, that the terminal at `address` takes no more input
/// for now (too much waits for its program to read): the daemon's words to
/// a client before version 20, and a client's for `Notice::InputStopped`.
pub fn input_stopped(address: &str) -> String {
    format!(
        "{address} isn't taking more input for now: this input wasn't delivered, and none will be until it does \
         again (you'll be told)"
    )
}

/// The notice, whole, that one input to the terminal at `address` wasn't
/// delivered while nothing stays refused (too much waits for other
/// programs of its holder, none of it this one's): only that input is
/// lost, and no notice of input taken again follows. A client matches it
/// whole, and shows it until keys go again.
pub fn input_refused_once(address: &str) -> String {
    format!(
        "{address}: this input wasn't delivered: too much input is waiting on this machine; smaller input still gets through"
    )
}

/// News about one connection on one terminal, told only
/// to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    /// Its keys went nowhere: someone else drives (`driver`), or nobody
    /// does and it may not start driving now. Once per streak: told again
    /// only after control moves or its keys reach the program.
    KeysGoNowhere { driver: Option<Person> },
    /// The terminal takes no more input for now (too much waits for its
    /// program): this input wasn't delivered, and none will be until
    /// `InputTakenAgain`.
    InputStopped,
    /// Its input is delivered again.
    InputTakenAgain,
    /// One input wasn't delivered (too much waits on this machine), and
    /// nothing stays refused.
    InputRefusedOnce,
}
