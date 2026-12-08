//! What orchestration's requests name and answer.

use crate::AgentInfo;
use serde::{Deserialize, Serialize};

/// How long nobody may have typed into a terminal before `Send` or `Keys`
/// delivers into it.
pub const QUIET: std::time::Duration = std::time::Duration::from_secs(1);

/// The most text one `Send` types, in bytes.
pub const MAX_SEND: usize = 1 << 20;

/// The most keys one `Keys` presses.
pub const MAX_KEYS: usize = 256;

/// The most running helpers one terminal may have.
pub const MAX_HELPERS: u32 = 32;

/// The most running helpers one session may have.
pub const MAX_SESSION_HELPERS: u32 = 256;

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
    /// A lower case letter, a digit, or one of `` ` - = [ ] \ ; ' , . / ``.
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
    /// F1 to F12.
    F(u8),
}

impl NamedKey {
    /// It is a key the daemon can press: a character key of the US layout,
    /// or F1 to F12.
    pub fn is_valid(&self) -> bool {
        match *self {
            NamedKey::Char(c) => c.is_ascii_lowercase() || c.is_ascii_digit() || "`-=[]\\;',./".contains(c),
            NamedKey::F(n) => (1..=12).contains(&n),
            _ => true,
        }
    }
}

/// A terminal as an orchestration request names it: its
/// id and its address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub id: u64,
    /// `session/name`, or `session/number`.
    pub address: String,
}

/// A terminal's screen as text (`Read`'s answer): what
/// watching it shows, with no escape sequence or control character,
/// trailing blanks trimmed and soft-wrapped lines joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenText {
    /// The visible screen's lines, top first (trailing blank lines left out).
    pub lines: Vec<String>,
    /// The newest lines of history before them, oldest first (as many as
    /// asked, at most what is kept).
    pub history: Vec<String>,
    /// The cursor's column and row on the visible screen, 0-based.
    pub cursor: (u16, u16),
    pub cols: u16,
    pub rows: u16,
    /// The title its program set, if any.
    pub title: Option<String>,
    /// Its folder, as its listing says.
    pub folder: Option<String>,
    /// A program is on the alternate screen (it has no history there).
    pub alternate: bool,
    /// Its program's own status record, as its listing says it.
    pub agent: Option<AgentInfo>,
}
