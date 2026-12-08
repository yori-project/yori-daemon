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
    use super::*;
    use crate::{
        CAPABILITIES, CONVERSATION_SINCE, ClientMsg, Happened, HistoryEntry, PROTOCOL_VERSION, ServerMsg,
        WORKTREE_SIZES_SINCE, daemon_version, decode_client_on, decode_server_on, encode_client_on, encode_server_on,
    };

    fn an_agents() -> Conversation {
        Conversation { program: "a".into(), id: "c".into() }
    }

    fn create(conversation: Option<Conversation>) -> ClientMsg {
        ClientMsg::Create { id: 2, name: None, command: None, cwd: None, cols: 80, rows: 24, keep: None, conversation }
    }

    #[test]
    fn a_create_is_sent_to_an_older_daemon_as_it_always_was_and_read_from_an_older_client_without_one() {
        // Channel 0, `Create` (1), id 2, no name, command or folder, 80 ×
        // 24, no keep: what every version before this one sent.
        let older = [0, 1, 2, 0, 0, 0, 80, 24, 0];
        assert_eq!(encode_client_on(0, &create(None), CONVERSATION_SINCE - 1).unwrap(), older);
        assert_eq!(encode_client_on(0, &create(Some(an_agents())), WORKTREE_SIZES_SINCE).unwrap(), older);
        assert_eq!(decode_client_on(&older, WORKTREE_SIZES_SINCE).unwrap(), (0, create(None)));
        // From this version on: then its conversation, Some("a", "c").
        let with = [&older[..], &[1, 1, b'a', 1, b'c']].concat();
        assert_eq!(encode_client_on(0, &create(Some(an_agents())), CONVERSATION_SINCE).unwrap(), with);
        assert_eq!(decode_client_on(&with, CONVERSATION_SINCE).unwrap(), (0, create(Some(an_agents()))));
        // An older client's bytes don't read as this version's.
        assert!(decode_client_on(&older, CONVERSATION_SINCE).is_err());
    }

    #[test]
    fn a_terminal_started_has_its_conversation_and_folder_only_for_a_peer_of_this_version() {
        let started = |conversation, folder| Happened::TerminalStarted {
            terminal: 5,
            address: "a/1".into(),
            by: None,
            command: "x".into(),
            conversation,
            folder,
        };
        let msg = |what| ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what } };
        let full = msg(started(Some(an_agents()), Some("/w".into())));
        let older = encode_server_on(0, &full, CONVERSATION_SINCE - 1).unwrap();
        assert_eq!(decode_server_on(&older, CONVERSATION_SINCE - 1).unwrap(), (0, msg(started(None, None))));
        let new = encode_server_on(0, &full, CONVERSATION_SINCE).unwrap();
        assert_eq!(new, [&older[..], &[1, 1, b'a', 1, b'c', 1, 2, b'/', b'w']].concat());
        assert_eq!(decode_server_on(&new, CONVERSATION_SINCE).unwrap(), (0, full));
    }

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
