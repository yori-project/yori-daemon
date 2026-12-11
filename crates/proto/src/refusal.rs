//! Why a request was refused, as a value.

use crate::{ORCHESTRATE_SINCE, Person, TELLS_SINCE};
use serde::{Deserialize, Serialize};

/// Why a request was refused, as a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// `by` said "Not now" to this person's ask of this terminal lately:
    /// they may ask again in `seconds`.
    NotNow { by: Person, seconds: u32 },

    // Version 25, only ever answering its requests.
    /// No terminal by that address that this connection may see (one of a
    /// session it can't see is refused just so).
    NotFound,
    /// This connection's person may not do it there (a Viewer typing).
    NotAllowed,
    /// `by` drives the terminal: nothing was typed.
    DrivenBy { by: Person },
    /// Someone kept typing into the terminal for `quiet_most` ([`timers`](crate::timers), 30 s): nothing
    /// was typed.
    Busy,
    /// Its program has ended (exited or lost), or its holder isn't
    /// answering: nothing was typed.
    Ended,
    /// Its input is refused for now (too much waits for its program to
    /// read): nothing was typed.
    InputStopped,
    /// `Run` from a connection made outside every terminal: a helper
    /// belongs to the terminal it is started from.
    NotInTerminal,
    /// The parent has [`MAX_HELPERS`](crate::MAX_HELPERS) running helpers already, or its
    /// session [`MAX_SESSION_HELPERS`](crate::MAX_SESSION_HELPERS): `most` is the bound reached.
    TooManyHelpers { most: u32 },
    /// Nothing is at the path a `ListFolder` or `ReadFile` named: the
    /// system found no file or folder at `path` (absolute, a relative one
    /// joined to home). Not [`Refusal::NotFound`], which is no terminal or
    /// session by a name. Major 1's alone, to a client whose hello listed
    /// `not-there`: legacy can't say it.
    #[serde(skip_serializing)]
    NotThere { path: String },
}

impl Refusal {
    /// The version that added it ([`ServerMsg::since`](crate::ServerMsg::since)).
    pub fn since(&self) -> u32 {
        match self {
            Refusal::NotNow { .. } => TELLS_SINCE,
            _ => ORCHESTRATE_SINCE,
        }
    }
}
