//! Reading a screen back as a person would see it: its visible text, scrollback,
//! cursor, title and working directory.

use crate::cwd::cwd_from_report;
use crate::ffi;
use crate::raw::Raw;
use crate::{Screen, UNUSABLE};
use anyhow::{Context as _, Result};

/// A screen as plain text ([`Screen::plain`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plain {
    /// The newest lines of its scrollback, oldest first.
    pub history: Vec<String>,
    /// Its visible lines, top first.
    pub lines: Vec<String>,
}

/// `line` with every control character left out.
fn without_controls(line: &str) -> String {
    line.chars().filter(|c| !c.is_control()).collect()
}

impl Screen {
    /// The visible rows as text, trailing blanks trimmed. Always `rows` entries.
    pub fn rows(&self) -> Vec<String> {
        let (_, rows) = self.size();
        let mut lines = self.raw.as_ref().and_then(|raw| raw.active_text().ok()).unwrap_or_default();
        lines.resize(usize::from(rows), String::new());
        lines
    }

    /// The visible screen as text, rows joined by `'\n'`.
    pub fn text(&self) -> String {
        self.rows().join("\n")
    }

    /// The lines above the visible screen, oldest first, trailing blanks
    /// trimmed. Empty while a program is on the alternate screen, which has
    /// no scrollback.
    pub fn scrollback(&self) -> Vec<String> {
        self.raw.as_ref().and_then(|raw| raw.history_text().ok()).unwrap_or_default()
    }

    /// `(col, row)` of the cursor, 0-based, within the visible screen.
    pub fn cursor(&self) -> (u16, u16) {
        let get = |key| self.raw.as_ref().and_then(|raw| raw.get_u16(key)).unwrap_or(0);
        (get(ffi::DATA_CURSOR_X), get(ffi::DATA_CURSOR_Y))
    }

    /// Whether the program shows the cursor (DECTCEM).
    pub fn cursor_visible(&self) -> bool {
        self.raw.as_ref().and_then(|raw| raw.get_bool(ffi::DATA_CURSOR_VISIBLE)).unwrap_or(true)
    }

    /// Whether a program is using the alternate screen (full-screen
    /// programs such as editors do).
    pub fn alternate_screen(&self) -> bool {
        self.raw.as_ref().and_then(Raw::active_screen) == Some(ffi::SCREEN_ALTERNATE)
    }

    /// The screen as plain text (`yori read`): its visible
    /// lines, and the newest `history` rows of its scrollback before them
    /// (as many as it keeps; none on the alternate screen, which has no
    /// scrollback), as libghostty-vt's plain formatter writes them, with
    /// soft-wrapped rows joined into the line the program wrote, trailing
    /// blanks trimmed, the visible screen's trailing blank lines left out,
    /// and no escape sequence or control character. An error on an
    /// unusable screen, or if the library fails to write it out.
    pub fn plain(&self, history: usize) -> Result<Plain> {
        let raw = self.raw.as_ref().context(UNUSABLE)?;
        let mut lines: Vec<String> = raw.active_unwrapped()?.iter().map(|l| without_controls(l)).collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let kept = history.min(raw.scrollback_rows());
        let history = raw.last_history_unwrapped(kept)?.iter().map(|l| without_controls(l)).collect();
        Ok(Plain { history, lines })
    }

    /// The window title the program set, if any.
    pub fn title(&self) -> Option<String> {
        let title = self.raw.as_ref()?.get_string(ffi::DATA_TITLE)?;
        Some(String::from_utf8_lossy(&title).into_owned()).filter(|t| !t.is_empty())
    }

    /// The working directory the program last reported (OSC 7), if any. A
    /// `file://host/path` URL is returned as its decoded path; anything
    /// else as the program sent it.
    pub fn cwd(&self) -> Option<String> {
        let pwd = self.raw.as_ref()?.get_string(ffi::DATA_PWD)?;
        Some(cwd_from_report(&pwd)).filter(|p| !p.is_empty())
    }

    /// The visible screen as text with SGR colours and attributes, rows
    /// separated by CRLF: for failure reports. Nothing else
    /// (no cursor, modes or title).
    pub fn styled(&self) -> Vec<u8> {
        self.raw.as_ref().and_then(|raw| raw.active_styled().ok()).unwrap_or_default()
    }
}
