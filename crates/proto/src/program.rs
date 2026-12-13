//! A terminal's foreground program, and the text a listing may show.

use serde::{Deserialize, Serialize};

/// A terminal's **foreground program**: the leader of the
/// process group in its PTY's foreground, by name only, so the app can
/// match it to the catalog. Never its arguments: they can hold secrets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Program {
    /// The file name it was started as (`vim`, `sleep`, `zsh`), at most
    /// [`MAX_PROGRAM_NAME`] bytes, with no control characters.
    pub name: String,
    /// When it is an interpreter on a short fixed list (`node`, `python3`,
    /// `bun`, `deno`, `ruby`), the file name of the script it runs, if it
    /// runs one that is a file (not `-c` or `-e` code). Bounded as `name`.
    pub script: Option<String>,
}

/// The longest [`Program`] name or script name, in bytes: a file name's.
pub const MAX_PROGRAM_NAME: usize = 255;

impl Program {
    /// It as it may be listed: each name as [`program_text`] makes it.
    /// `None` if its name is then empty. The holder makes names so, and the
    /// daemon makes them so again: what a holder says is never listed as
    /// it came.
    pub fn cleaned(self) -> Option<Program> {
        Some(Program { name: program_text(&self.name)?, script: self.script.as_deref().and_then(program_text) })
    }
}

/// Unicode's format characters (general category Cf, as of Unicode 16),
/// as ranges: invisible, and some (bidirectional overrides, isolates and
/// marks; tag characters) can make a line read as something else. With the
/// line and paragraph separators (U+2028, U+2029) and the tag block's
/// unassigned U+E0000 besides.
const FORMAT_CHARACTERS: [(char, char); 22] = [
    ('\u{ad}', '\u{ad}'),
    ('\u{600}', '\u{605}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{6dd}', '\u{6dd}'),
    ('\u{70f}', '\u{70f}'),
    ('\u{890}', '\u{891}'),
    ('\u{8e2}', '\u{8e2}'),
    ('\u{180e}', '\u{180e}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{fff9}', '\u{fffb}'),
    ('\u{110bd}', '\u{110bd}'),
    ('\u{110cd}', '\u{110cd}'),
    ('\u{13430}', '\u{1343f}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e007f}'),
    // Not Cf, but as invisible: the Hangul fillers and the variation selectors.
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
];

/// A control character, or a format character ([`FORMAT_CHARACTERS`]).
pub(crate) fn unsafe_char(c: char) -> bool {
    c.is_control() || FORMAT_CHARACTERS.iter().any(|&(from, to)| (from..=to).contains(&c))
}

/// `text` as a [`Program`]'s name may be: every control character and
/// every format character ([`FORMAT_CHARACTERS`]: bidirectional overrides,
/// isolates and marks, tag characters, zero-width ones), which are
/// invisible or can make a line read as something else, as `?`, cut on a
/// character boundary at [`MAX_PROGRAM_NAME`] bytes. `None` if empty.
pub fn program_text(text: &str) -> Option<String> {
    let mut out = String::new();
    for c in text.chars().map(|c| if unsafe_char(c) { '?' } else { c }) {
        if out.len() + c.len_utf8() > MAX_PROGRAM_NAME {
            break;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}
