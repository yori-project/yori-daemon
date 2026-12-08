//! A window smaller than the terminal.
//!
//! When someone drives at a bigger size than the person's window, passing
//! the program's bytes straight through would wrap its lines and break the
//! screen. Instead `yori attach` draws the part of its own copy of the
//! screen (`crates/vt`) that fits, following the cursor ([`follow`],
//! [`Cropper::render`]). Of the program's output, only what isn't about
//! where things are drawn still reaches the window ([`passes`](fn@passes)): the
//! person's look, the modes that change what their keys and mouse send,
//! the bell, and clipboard writes. Not the program's queries: a cropped
//! window is a watcher's, whose terminal's answers would never reach the
//! program anyway. Never a clipboard read.

mod passes;

use super::scan::{Scan, Token};
pub use passes::passes;
use std::fmt::Write as _;
use std::ops::Range;
use yori_vt::Screen;

/// A size in cells: (columns, rows).
pub type Size = (u16, u16);

/// Where a cell is: (column, row).
pub type Cell = (u16, u16);

/// Whether a window of `window` (columns, rows) shows a screen of `screen`
/// whole.
pub fn fits(window: Size, screen: Size) -> bool {
    window.0 >= screen.0 && window.1 >= screen.1
}

/// Which cell of the screen is at a cropped window's top left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Origin {
    pub col: u16,
    pub row: u16,
}

/// Where a cropped window looks next: where it was, if the cursor is still
/// in view; otherwise moved just enough to show the cursor, or back to the
/// start if the cursor is that close to it.
pub fn follow(was: Origin, cursor: Cell, screen: Size, window: Size) -> Origin {
    Origin { col: axis(was.col, cursor.0, window.0, screen.0), row: axis(was.row, cursor.1, window.1, screen.1) }
}

fn axis(was: u16, cursor: u16, view: u16, size: u16) -> u16 {
    if view >= size {
        return 0;
    }
    let at = if cursor >= was && cursor - was < view {
        was
    } else if cursor < view {
        0
    } else if cursor < was {
        cursor
    } else {
        cursor + 1 - view
    };
    at.min(size - view)
}

/// What puts the window's drawing state back to plain before a cropped
/// window is drawn: whatever the program's own bytes left there (margins,
/// origin and insert mode, character sets, autowrap, pen, a link).
pub const DRAWING_RESET: &[u8] = b"\x1b[?6l\x1b[4l\x1b[r\x1b[?69l\x1b[?7h\x1b(B\x1b)B\x0f\x1b]8;;\x1b\\\x1b[0m";

/// Draws the part of a screen that fits a smaller window.
#[derive(Default)]
pub struct Cropper {
    /// A one-row terminal for measuring how wide the text of a row is, the
    /// way the terminal core lays it out: wide characters, combining marks.
    ruler: Option<Screen>,
}

impl Cropper {
    /// Bytes that draw the `window`-sized part of `screen` whose top left is
    /// `at`, over whatever the window showed: every row, the cursor and
    /// whether it shows. Inside synchronized output, so the window never
    /// shows half of it.
    pub fn render(&mut self, screen: &Screen, at: Origin, window: Size) -> Vec<u8> {
        let (cols, rows) = screen.size();
        let (vw, vh) = (window.0.min(cols), window.1.min(rows));
        let (lo, hi) = (at.col, at.col.saturating_add(vw));
        let mut out = Vec::from(&b"\x1b[?2026h\x1b[?25l"[..]);
        let styled = screen.styled();
        let mut pen = Pen::default();
        let mut y = 0u16;
        let mut line = Vec::new();
        let mut tokens = Scan::default().feed(&styled);
        tokens.push(Token::Control(b'\n'));
        for t in tokens {
            match t {
                Token::Control(b'\n') => {
                    if y >= at.row && y < at.row + vh {
                        let _ = write!(Raw(&mut out), "\x1b[{};1H\x1b[0m\x1b[2K", y - at.row + 1);
                        self.row(&line, Row::new(lo, hi, &mut out), cols, &mut pen);
                    } else {
                        // Rows out of view still carry the pen and link on.
                        pen.carry(&line);
                    }
                    line.clear();
                    y += 1;
                }
                Token::Control(_) => {}
                t => line.push(t),
            }
        }
        // The formatter leaves out blank rows at the bottom.
        for y in y.max(at.row)..at.row + vh {
            let _ = write!(Raw(&mut out), "\x1b[{};1H\x1b[0m\x1b[2K", y - at.row + 1);
        }
        if window.1 > vh {
            let _ = write!(Raw(&mut out), "\x1b[{};1H\x1b[0m\x1b[J", vh + 1);
        }
        draw_cursor(&mut out, screen, lo..hi, at.row..at.row + vh);
        out.extend(b"\x1b[?2026l");
        out
    }

    /// One row of the formatter's styled text, the cells `row` draws.
    fn row(&mut self, tokens: &[Token], mut row: Row, cols: u16, pen: &mut Pen) {
        let ascii = tokens.iter().all(|t| !matches!(t, Token::Text(b) if !b.is_ascii()));
        let mut ruler = Ruler::new(if ascii { None } else { self.ruler(cols) });
        for t in tokens {
            row.draw(t, &mut ruler, pen);
        }
        row.end(pen);
    }

    fn ruler(&mut self, cols: u16) -> Option<&mut Screen> {
        // One column more than the screen, so a character ending at its
        // right edge still moves the cursor past it.
        let width = cols.saturating_add(1).min(yori_vt::MAX_COLS);
        if self.ruler.as_ref().is_none_or(|r| r.size().0 != width) {
            self.ruler = Screen::with_scrollback(width, 1, 0).ok();
        }
        let ruler = self.ruler.as_mut()?;
        ruler.feed(b"\r\x1b[2K");
        Some(ruler)
    }
}

/// Where each character of a row starts and ends: one column each for
/// ASCII, otherwise as the terminal core lays them out.
struct Ruler<'a> {
    screen: Option<&'a mut Screen>,
    col: u16,
}

impl<'a> Ruler<'a> {
    fn new(screen: Option<&'a mut Screen>) -> Self {
        Ruler { screen, col: 0 }
    }

    fn char(&mut self, ch: char) -> (u16, u16) {
        let start = self.col;
        match self.screen.as_deref_mut() {
            Some(screen) => {
                let mut buf = [0u8; 4];
                screen.feed(ch.encode_utf8(&mut buf).as_bytes());
                self.col = screen.cursor().0.max(start);
            }
            None => self.col = self.col.saturating_add(1),
        }
        (start, self.col)
    }

    fn forward(&mut self, n: u16) {
        if let Some(screen) = self.screen.as_deref_mut() {
            screen.feed(format!("\x1b[{n}C").as_bytes());
        }
        self.col = self.col.saturating_add(n);
    }
}

/// The SGR and hyperlink in effect, carried from row to row.
#[derive(Default)]
struct Pen {
    sgr: Vec<Vec<u8>>,
    link: Option<Vec<u8>>,
}

impl Pen {
    fn sgr(&mut self, t: &Token) {
        if t.csi_params(0).is_some_and(|p| p.is_empty() || p == [0]) {
            self.sgr.clear();
        }
        self.sgr.push(t.raw().to_vec());
    }

    fn carry(&mut self, tokens: &[Token]) {
        for t in tokens {
            match t {
                Token::Csi { last: b'm', .. } => self.sgr(t),
                Token::Str { kind: b']', .. } if matches!(t.osc(), Some((8, _))) => self.link(t),
                _ => {}
            }
        }
    }

    fn link(&mut self, t: &Token) {
        let uri = t.osc().map(|(_, rest)| rest.rsplit(|&b| b == b';').next().unwrap_or_default());
        self.link = uri.filter(|u| !u.is_empty()).map(|_| t.raw().to_vec());
    }
}

/// One row being drawn: the cells in `lo..hi`, written from column `lo` of
/// the screen on.
struct Row<'o> {
    lo: u16,
    hi: u16,
    /// The screen column the window's cursor is at.
    at: u16,
    /// Whether anything of this row is drawn yet (the pen is set then).
    started: bool,
    /// Whether the last character was drawn, for a combining mark after it.
    shown: bool,
    out: &'o mut Vec<u8>,
}

impl<'o> Row<'o> {
    fn new(lo: u16, hi: u16, out: &'o mut Vec<u8>) -> Self {
        Row { lo, hi, at: lo, started: false, shown: false, out }
    }

    /// One token of the row: its text drawn where the ruler says, its pen
    /// and link changes passed on.
    fn draw(&mut self, t: &Token, ruler: &mut Ruler, pen: &mut Pen) {
        match t {
            Token::Text(bytes) => {
                for ch in String::from_utf8_lossy(bytes).chars() {
                    let (start, end) = ruler.char(ch);
                    self.char(ch, start, end, pen);
                }
            }
            Token::Csi { last: b'm', .. } => {
                pen.sgr(t);
                self.pass(t.raw(), pen);
            }
            Token::Csi { last: b'C', .. } => {
                let n = t.csi_params(0).and_then(|p| p.first().copied()).unwrap_or(1).max(1);
                ruler.forward(n);
            }
            Token::Csi { last: b'X', .. } => {
                let n = t.csi_params(0).and_then(|p| p.first().copied()).unwrap_or(1).max(1);
                self.erase(ruler.col, ruler.col.saturating_add(n), pen);
            }
            Token::Str { kind: b']', .. } if matches!(t.osc(), Some((8, _))) => {
                pen.link(t);
                self.pass(t.raw(), pen);
            }
            _ => {}
        }
    }

    /// The end of the row: its pen and link put back to plain.
    fn end(self, pen: &Pen) {
        if self.started {
            if pen.link.is_some() {
                self.out.extend(b"\x1b]8;;\x1b\\");
            }
            self.out.extend(b"\x1b[0m");
        }
    }

    fn start(&mut self, pen: &Pen) {
        if !self.started {
            self.started = true;
            self.out.extend(b"\x1b[0m");
            for sgr in &pen.sgr {
                self.out.extend(sgr);
            }
            if let Some(link) = &pen.link {
                self.out.extend(link);
            }
        }
    }

    /// A pen or link change, as it comes, once the row has started.
    fn pass(&mut self, raw: &[u8], _pen: &Pen) {
        if self.started {
            self.out.extend(raw);
        }
    }

    fn move_to(&mut self, col: u16) {
        if col > self.at {
            let _ = write!(Raw(self.out), "\x1b[{}C", col - self.at);
            self.at = col;
        }
    }

    fn char(&mut self, ch: char, start: u16, end: u16, pen: &Pen) {
        if end <= start {
            if self.shown {
                let mut buf = [0u8; 4];
                self.out.extend(ch.encode_utf8(&mut buf).as_bytes());
            }
            return;
        }
        self.shown = false;
        if end <= self.lo || start >= self.hi {
            return;
        }
        self.start(pen);
        let (a, b) = (start.max(self.lo), end.min(self.hi));
        self.move_to(a);
        if (a, b) == (start, end) {
            let mut buf = [0u8; 4];
            self.out.extend(ch.encode_utf8(&mut buf).as_bytes());
            self.shown = true;
        } else {
            // A wide character cut by an edge: its visible half is blank.
            self.out.extend(std::iter::repeat_n(b' ', usize::from(b - a)));
        }
        self.at = b;
    }

    /// Cells `from..to` erased with the pen's background.
    fn erase(&mut self, from: u16, to: u16, pen: &Pen) {
        let (a, b) = (from.max(self.lo), to.min(self.hi));
        if a < b {
            self.start(pen);
            self.move_to(a);
            let _ = write!(Raw(self.out), "\x1b[{}X", b - a);
        }
    }
}

/// The cursor where it is in view (in `columns` and `rows` of the screen),
/// and whether it shows.
fn draw_cursor(out: &mut Vec<u8>, screen: &Screen, columns: Range<u16>, rows: Range<u16>) {
    let (x, cy) = screen.cursor();
    if columns.contains(&x) && rows.contains(&cy) {
        let _ = write!(Raw(out), "\x1b[{};{}H", cy - rows.start + 1, x - columns.start + 1);
        if screen.cursor_visible() {
            out.extend(b"\x1b[?25h");
        }
    }
}

/// `fmt::Write` into bytes; it never fails, so `let _ = write!` is safe.
struct Raw<'a>(&'a mut Vec<u8>);

impl std::fmt::Write for Raw<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
