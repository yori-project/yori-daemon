//! Reading git's patches (`git diff`, with `--full-index`), and making the
//! patch of one hunk again to stage or unstage it.
//! Everything here is pure: the changes view's read hands its bytes in.
//!
//! A patch's text is hostile like any program's output: a bad line is
//! skipped, never a panic, and a file's lines are kept as they came, byte
//! for byte: a line that isn't UTF-8 is shown with U+FFFD in place of
//! what isn't, and its own bytes go back in a hunk's patch.

mod hunk_patch;
mod parse;

pub use hunk_patch::{Direction, hunk_patch, quote};
pub use parse::parse;

/// How a file changed in one diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Its content (or mode) changed.
    Modified,
    /// It is new: everything in it is added.
    New,
    /// It was deleted: everything in it is removed.
    Deleted,
    /// It was renamed (perhaps changed too).
    Renamed,
    /// It was copied from another file.
    Copied,
}

impl Change {
    /// How `state` and the view say it.
    pub fn word(self) -> &'static str {
        match self {
            Change::Modified => "modified",
            Change::New => "new",
            Change::Deleted => "deleted",
            Change::Renamed => "renamed",
            Change::Copied => "copied",
        }
    }
}

/// What kind of line of a hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// The same on both sides.
    Context,
    /// Only in the old side.
    Removed,
    /// Only in the new side.
    Added,
}

/// One line of a hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Which side it's on.
    pub kind: LineKind,
    /// Its text, without the leading mark or the newline, as shown: what
    /// isn't UTF-8 there is U+FFFD.
    pub text: String,
    /// Git said "\ No newline at end of file" after it.
    pub no_newline: bool,
    /// Its bytes as git wrote them, when they aren't UTF-8 (`text` then
    /// isn't them): what a hunk's patch carries.
    pub raw: Option<Vec<u8>>,
}

impl Line {
    /// The line's bytes as git wrote them.
    pub fn bytes(&self) -> &[u8] {
        self.raw.as_deref().unwrap_or(self.text.as_bytes())
    }
}

/// One hunk: `@@ -old_start,old_len +new_start,new_len @@ section`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Its first line in the old side (0 when there are none).
    pub old_start: u32,
    /// How many lines of the old side it covers.
    pub old_len: u32,
    /// Its first line in the new side.
    pub new_start: u32,
    /// How many lines of the new side.
    pub new_len: u32,
    /// What git printed after the second `@@` (the function it's in).
    pub section: String,
    /// Its lines.
    pub lines: Vec<Line>,
}

impl Hunk {
    /// Its header as git prints it, with the board's minus sign for display
    /// left to the view: `@@ -38,9 +38,24 @@ impl SessionStore`.
    pub fn header(&self) -> String {
        let range = |start: u32, len: u32| if len == 1 { format!("{start}") } else { format!("{start},{len}") };
        let mut h = format!("@@ -{} +{} @@", range(self.old_start, self.old_len), range(self.new_start, self.new_len));
        if !self.section.is_empty() {
            h.push(' ');
            h.push_str(&self.section);
        }
        h
    }

    /// Lines added and removed in it.
    pub fn counts(&self) -> (u64, u64) {
        let n = |k: LineKind| self.lines.iter().filter(|l| l.kind == k).count() as u64;
        (n(LineKind::Added), n(LineKind::Removed))
    }
}

/// One file's part of a patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// Its path (the new one for a rename), from the repository's top.
    pub path: String,
    /// Where it was renamed or copied from.
    pub from: Option<String>,
    /// How it changed.
    pub change: Change,
    /// The old side's blob (all zeroes for a new file), as `--full-index` gives it.
    pub old_id: Option<String>,
    /// The new side's: for the work tree, what git would store.
    pub new_id: Option<String>,
    /// Its mode, as git printed it (`100644`), new side first.
    pub mode: Option<String>,
    /// Git said it is binary: no hunks, never drawn.
    pub binary: bool,
    /// Its hunks.
    pub hunks: Vec<Hunk>,
    /// Its patch came whole: false for the one a cut output ended in, and
    /// for a file listed with no content (a new file past those shown).
    pub whole: bool,
}

impl FileDiff {
    /// Lines added and removed in it.
    pub fn counts(&self) -> (u64, u64) {
        self.hunks.iter().map(Hunk::counts).fold((0, 0), |(a, r), (x, y)| (a + x, r + y))
    }
}

#[cfg(test)]
mod tests;
