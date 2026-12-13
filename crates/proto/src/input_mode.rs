//! How a terminal's PTY line discipline handles typed input, reported as a
//! fact by the holder (`termios` `ICANON` and `ECHO`).

use serde::{Deserialize, Serialize};

/// How the terminal's PTY line discipline handles typed input.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputMode {
    /// Non-canonical (`!ICANON`): the program reads raw keys and decides what
    /// to echo (modern line-editing shells, full-screen editors, TUIs).
    #[default]
    Raw,
    /// Canonical with echo (`ICANON && ECHO`): the line discipline itself
    /// echoes each printable character at the cursor.
    LineEcho,
    /// Canonical without echo (`ICANON && !ECHO`): silent line input such as
    /// password prompts (`sudo`, `passwd`, `read -s`).
    NoEcho,
}
