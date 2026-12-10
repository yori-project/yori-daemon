//! An agent's **conversation**: its record of its work,
//! under an id the agent keeps on that machine, which it can resume. The
//! app makes the id and puts it in the agent's command; `Create` and
//! `Start` also say it as a value of its own, so the daemon keeps it with
//! the terminal while its program runs ([`crate::TerminalInfo::conversation`]),
//! refuses a second terminal of the same conversation on the machine, and
//! records it with the folder on the history's `TerminalStarted`.

use serde::{Deserialize, Serialize};

/// An agent's conversation: which catalog agent keeps it, and its id there.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Conversation {
    /// The agent's catalog id (`program`'s shape: lower-case letters,
    /// digits and `-`, at most [`MAX_CONVERSATION_PROGRAM`]).
    pub program: String,
    /// The id the agent keeps it under: printable ASCII without spaces, at
    /// most [`MAX_CONVERSATION_ID`], and one whole argument of the
    /// terminal's command.
    pub id: String,
}

/// The longest conversation id a daemon takes.
pub const MAX_CONVERSATION_ID: usize = 64;

/// The longest catalog id a conversation's `program` may be.
pub const MAX_CONVERSATION_PROGRAM: usize = 32;

#[cfg(test)]
mod tests {
    use crate::{CAPABILITIES, CONVERSATION_SINCE, PROTOCOL_VERSION, WORKTREE_SIZES_SINCE, daemon_version};

    #[test]
    fn a_daemon_of_the_conversation_speaks_its_version_and_one_without_it_the_version_built_on() {
        assert!(CAPABILITIES.contains(&"conversation") && PROTOCOL_VERSION >= CONVERSATION_SINCE);
        // A daemon of 37 says everything that came up to it.
        let of_37: Vec<String> = CAPABILITIES.iter().take_while(|c| **c != "relay").map(|c| c.to_string()).collect();
        assert_eq!(of_37.last().map(String::as_str), Some("conversation"));
        assert_eq!(daemon_version(PROTOCOL_VERSION, &of_37), CONVERSATION_SINCE);
        let before: Vec<String> = of_37.iter().filter(|c| *c != "conversation").cloned().collect();
        assert_eq!(daemon_version(PROTOCOL_VERSION, &before), WORKTREE_SIZES_SINCE, "the version it is built on");
    }
}
