//! What orchestration's requests name and answer.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::AgentInfo;
use serde::{Deserialize, Serialize};

/// One key `Keys` presses: a key by its name in `keys.toml`'s
/// spelling, which the client crate reads, and the modifiers held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    pub key: NamedKey,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A key `Keys` presses: a character key of a US keyboard by what it types
/// unshifted (`a`, `1`, `[`), or a named one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NamedKey {
    Char(char),
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    F(u8),
}

/// A terminal as an orchestration request names it: its
/// id and its address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub id: u64,
    pub address: String,
}

/// A terminal's screen as text (`Read`'s answer): what
/// watching it shows, with no escape sequence or control character,
/// trailing blanks trimmed and soft-wrapped lines joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenText {
    pub lines: Vec<String>,
    pub history: Vec<String>,
    pub cursor: (u16, u16),
    pub cols: u16,
    pub rows: u16,
    pub title: Option<String>,
    pub folder: Option<String>,
    pub alternate: bool,
    pub agent: Option<AgentInfo>,
}
