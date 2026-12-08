#![warn(missing_docs)]
//! Yori's terminal core: a safe wrapper over libghostty-vt (decision D14).
//!
//! A [`Screen`] is the model of what a terminal shows (product.md): the
//! program itself runs elsewhere, in a PTY. Feed it the program's output and
//! read back what a person would see: the visible rows, the scrollback, the
//! cursor, the title and the working directory the program reported. It
//! reflows on resize, and [`Screen::redraw`] produces a redraw: escape
//! sequences that recreate the screen on another terminal, for someone
//! joining late. [`Screen::snapshot`] and [`Screen::from_snapshot`] save
//! and restore the whole screen, scrollback included, through
//! libghostty-vt's snapshot format (a planned daemon restart, D17).
//!
//! This crate owns the bindings (hand-written, in the private `ffi`
//! module) and the build of libghostty-vt from Ghostty's source at the
//! commit `pins.env` pins (its README says how). It doesn't own PTYs, sessions
//! or rendering: the daemon, the scenario harness and later the app build those on top.
//!
//! For the app: a [`RenderState`] is what a pane draws
//! from its screen, and [`KeyEncoder`], [`MouseEncoder`],
//! [`Screen::encode_paste`] and [`Screen::focus_report`] turn input into
//! the bytes the program expects, in the modes its screen is in.

pub mod clipboard;
mod cwd;
mod ffi;
mod history;
mod raw;
mod read;
mod redraw;
mod sink;
mod snapshot;
#[cfg(test)]
mod tests;

// For the app.
mod encode;
mod notify;
mod osc52;
mod render;
mod reply;
mod select;
mod status;

pub use history::History;
pub use osc52::MAX_CLIPBOARD_WRITE;
pub use reply::{Answers, ColorScheme, MAX_PENDING_REPLIES};
pub use status::{BlockedKind, Report, ReportState};

pub use encode::{
    Key, KeyAction, KeyEncoder, KeyEvent, KeyModes, Mods, MouseAction, MouseButton, MouseEncoder, MouseEvent,
    MouseFormat, MouseGeometry, MouseTracking, OptionAsAlt, Side, encode_focus, encode_paste, paste_is_safe,
};
pub use read::Plain;
pub use render::{
    Cell, Cells, Color, Colors, Cursor, CursorShape, DefaultColors, Dirty, RenderState, Rgb, Row, RowId, Rows, Scroll,
    Scrollbar, Style, Underline, Width,
};
pub use snapshot::{GHOSTTY_COMMIT, MAX_SNAPSHOT, snapshot_format, snapshot_size};

use anyhow::{Context as _, Result, bail};
use cwd::trim_nuls;
use raw::Raw;
use sink::{Sink, sink};
use std::ptr::NonNull;

/// Lines of scrollback a screen keeps by default (sessions.md, Screens).
pub const DEFAULT_SCROLLBACK: usize = 10_000;

/// The widest screen there can be. Provisional: a size the library can always
/// allocate for, far above any real window.
pub const MAX_COLS: u16 = 1000;

/// The tallest screen there can be. Provisional, like [`MAX_COLS`].
pub const MAX_ROWS: u16 = 500;

/// At most this many [`Event`]s wait to be taken; older ones are dropped
/// first, so a program can't grow the queue without bound.
pub const MAX_PENDING_EVENTS: usize = 1024;

/// Why a size is refused, or `Ok` for one a screen can have: at least
/// 1 × 1, at most [`MAX_COLS`] × [`MAX_ROWS`].
pub fn check_size(cols: u16, rows: u16) -> Result<()> {
    if cols == 0 || rows == 0 {
        bail!("a terminal needs at least one column and one row (asked for {cols}x{rows})");
    }
    if cols > MAX_COLS {
        bail!("a terminal can't be wider than {MAX_COLS} columns (asked for {cols})");
    }
    if rows > MAX_ROWS {
        bail!("a terminal can't be taller than {MAX_ROWS} rows (asked for {rows})");
    }
    Ok(())
}

/// Something the program told the terminal, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The program set the window title (OSC 0 or 2). Empty means cleared.
    Title(String),
    /// The program reported its working directory (OSC 7 and friends), as
    /// [`Screen::cwd`] returns it.
    Cwd(String),
    /// The program rang the bell.
    Bell,
    /// The program wrote text to the clipboard (OSC 52 and the like),
    /// only while [`Screen::set_clipboard_writes`] allows it. Reads are
    /// never answered: a screen has no way to.
    ClipboardWrite(String),
    /// The program reported its status (`OSC 7501`), only while
    /// [`Screen::set_status_reports`] takes them.
    Status(Report),
    /// The program asked for a notification (`OSC 9 ; <body>`, no title;
    /// `OSC 777 ; notify ; <title> ; <body>`), only while
    /// [`Screen::set_notifications`] takes them; never for a progress
    /// report (`OSC 9 ; 4`). The text is as the program sent it.
    Notify {
        /// Its title, empty when the program gave none (OSC 9).
        title: String,
        /// Its text.
        body: String,
    },
}

/// The model of one terminal's screen.
///
/// `Send` but not `Sync`: libghostty-vt has no locks, so a screen is used
/// from one thread at a time (the daemon keeps it behind its session lock).
/// Nothing here panics on any input, and every library call's result is
/// checked.
///
/// If the library fails part-way through a change (a resize it can't
/// allocate for), its terminal may be left half-changed, and touching it
/// again can crash. That terminal is never used again: the screen is
/// rebuilt from a redraw taken just before (losing its scrollback), or, if
/// even that fails, becomes unusable: it then reads as blank, ignores
/// output, and refuses to resize.
pub struct Screen {
    /// `None` once unusable (see above).
    raw: Option<Raw>,
    /// Owned by this screen (from `Box::leak`) and registered as the
    /// library's userdata; the callbacks below write to it during `feed`.
    sink: NonNull<Sink>,
    /// The size callers asked for. Programs can't change it (see `feed`).
    size: (u16, u16),
    scrollback: usize,
}

// SAFETY: a libghostty-vt terminal has no thread affinity; it only needs
// calls on it to be serialized. `Screen` isn't `Sync` (its pointers make it
// `!Sync`), so `&self` and `&mut self` calls never overlap across threads.
// The sink is only touched from calls on this screen.
unsafe impl Send for Screen {}

const UNUSABLE: &str = "this screen was lost after the terminal library failed";

impl Screen {
    /// A screen of `cols` × `rows` cells, keeping [`DEFAULT_SCROLLBACK`] lines.
    pub fn new(cols: u16, rows: u16) -> Result<Self> {
        Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK)
    }

    /// A screen keeping at least `lines` lines of scrollback (0 keeps none).
    ///
    /// libghostty-vt drops scrollback in whole pages (a page holds about
    /// 46,000 cells), so the screen keeps between `lines` and `lines` plus
    /// two pages' worth of rows at the current width. There's no byte limit:
    /// memory follows the line count and the width.
    pub fn with_scrollback(cols: u16, rows: u16, lines: usize) -> Result<Self> {
        check_size(cols, rows)?;
        let raw = Raw::new(cols, rows)?;
        let sink = NonNull::from(Box::leak(Box::new(Sink::default())));
        // From here on `Drop` frees the sink, and `raw` frees itself.
        let mut screen = Screen { raw: None, sink, size: (cols, rows), scrollback: lines };
        screen.configure(&raw)?;
        screen.raw = Some(raw);
        Ok(screen)
    }

    /// Register our callbacks and limits on a terminal.
    fn configure(&self, raw: &Raw) -> Result<()> {
        raw.set_ptr(ffi::OPT_USERDATA, self.sink.as_ptr().cast(), "registering the event sink")?;
        self.configure_modules(raw)?;
        sink::register_callbacks(self, raw)?;
        // Keep the bytes of an unfinished escape sequence, so a redraw (and
        // a snapshot) taken mid-sequence carries them.
        raw.set_usize(ffi::OPT_CONTINUATION_MAX_BYTES, Some(redraw::MAX_CONTINUATION), "tracking sequences")?;
        self.apply_scrollback_limit(raw)
    }

    /// Let each module that answers or reports for the screen register its
    /// own callbacks and settings on a terminal.
    fn configure_modules(&self, raw: &Raw) -> Result<()> {
        render::configure(self, raw)?;
        osc52::configure(raw)?;
        reply::configure(raw)?;
        status::configure(self, raw)?;
        notify::configure(self, raw)
    }

    /// Process program output. Escape sequences and UTF-8 may be split
    /// across calls anywhere.
    ///
    /// The size never changes here: a program switching to 80 or 132
    /// columns (DECCOLM) is put back to the size it was given, so the screen
    /// always matches the PTY.
    pub fn feed(&mut self, bytes: &[u8]) {
        render::note_output(self, bytes);
        let Some(raw) = self.raw.as_mut() else { return };
        if bytes.is_empty() {
            return;
        }
        raw.write(bytes);
        if raw.size() != self.size {
            let (cols, rows) = self.size;
            // Nothing to report to: a failure here already left the screen
            // rebuilt at the right size, or unusable (see `set_size`).
            let _ = self.set_size(cols, rows);
        }
    }

    /// Change the size, within [`check_size`]. The primary screen reflows
    /// (soft-wrapped lines rewrap); the alternate screen doesn't.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        check_size(cols, rows)?;
        self.set_size(cols, rows)?;
        self.size = (cols, rows);
        Ok(())
    }

    /// Resize the library's terminal, and if that fails, replace it (see
    /// the type's docs). `self.size` is the size it is rebuilt at.
    fn set_size(&mut self, cols: u16, rows: u16) -> Result<()> {
        let cell_pixels = self.cell_pixels();
        let raw = self.raw.as_mut().context(UNUSABLE)?;
        // Taken first, while the terminal is known to be whole. Without the
        // primary screen behind an alternate one: that takes a full copy,
        // too slow to do on every resize.
        let before = redraw::redraw(raw, false).ok();
        match raw.resize(cols, rows, cell_pixels) {
            Ok(()) => {
                // Only the width changes it; and it can't fail (a known
                // option, a valid value), but a failure would only mean
                // keeping a different amount of scrollback.
                let raw = self.raw.as_ref().context(UNUSABLE)?;
                let _ = self.apply_scrollback_limit(raw);
                Ok(())
            }
            Err(e) => {
                self.rebuild(before.as_deref());
                Err(e)
            }
        }
    }

    /// Drop the current terminal without touching it, and start a fresh one
    /// at `self.size` showing `redraw`.
    fn rebuild(&mut self, redraw: Option<&[u8]>) {
        if let Some(poisoned) = self.raw.take() {
            poisoned.abandon();
        }
        let (cols, rows) = self.size;
        let Ok(mut fresh) = Raw::new(cols, rows) else { return };
        if let Some(redraw) = redraw {
            // Before the callbacks are registered, so the title and directory
            // it sets aren't reported again as events.
            fresh.write(redraw);
        }
        if self.configure(&fresh).is_ok() {
            self.raw = Some(fresh);
        }
    }

    /// Whether the screen still works (see the type's docs).
    pub fn is_usable(&self) -> bool {
        self.raw.is_some()
    }

    /// `(cols, rows)`.
    pub fn size(&self) -> (u16, u16) {
        self.raw.as_ref().map_or(self.size, Raw::size)
    }

    /// A redraw: escape sequences that recreate this screen on a receiving
    /// terminal, whatever it showed before. See `redraw.rs` and
    /// docs/sessions.md (Screens) for exactly what is carried.
    ///
    /// If the library fails to write the screen out (it ran out of memory),
    /// this is a plainer redraw: the reset, then the visible text without
    /// styles, then the cursor. An unusable screen redraws as blank.
    pub fn redraw(&self) -> Vec<u8> {
        match self.raw.as_ref() {
            Some(raw) => redraw::redraw(raw, true).unwrap_or_else(|_| redraw::plain(&self.rows(), self.cursor())),
            None => redraw::plain(&[], (0, 0)),
        }
    }

    /// The newest `lines` rows of this screen's history (the scrollback of
    /// its primary screen, also while a program is on the alternate one),
    /// at most `max_bytes` long, the oldest left out when they don't fit:
    /// for a receiver made fresh at this size, which feeds them before the
    /// redraw and then calls [`Screen::end_history`]. Empty
    /// without scrollback; an error on an unusable screen, or if the library
    /// fails to write it out.
    pub fn history(&self, lines: usize, max_bytes: usize) -> Result<History> {
        history::history(self.raw.as_ref().context(UNUSABLE)?, lines, max_bytes)
    }

    /// After feeding a fresh screen [`Screen::history`]'s bytes: every row
    /// they left on the visible screen goes into the scrollback, and the
    /// visible screen is blank with the cursor home and the default pen, as
    /// a redraw expects. Nothing changes if nothing was fed.
    pub fn end_history(&mut self) {
        let (x, y) = self.cursor();
        if (x, y) == (0, 0) {
            return;
        }
        let end = history::end(self.size.1, (x, y));
        self.feed(&end);
    }

    /// [`Screen::redraw`], at most `max_bytes` long, for a message with a
    /// size limit. A program on the alternate screen loses the primary
    /// screen behind it first; if the visible screen alone is still too
    /// big, or the library fails, this is an error.
    pub fn redraw_within(&self, max_bytes: usize) -> Result<Vec<u8>> {
        let raw = self.raw.as_ref().context(UNUSABLE)?;
        let full = redraw::redraw(raw, true)?;
        if full.len() <= max_bytes {
            return Ok(full);
        }
        let visible = if self.alternate_screen() { redraw::redraw(raw, false)? } else { full };
        if visible.len() <= max_bytes {
            return Ok(visible);
        }
        bail!("the screen is too big to send ({} bytes, at most {max_bytes})", visible.len())
    }

    /// The bytes of the escape sequence (or UTF-8 character) the output
    /// stopped in the middle of, as a redraw ends with them; `None` at
    /// ground, or if it is longer than is kept (64 KiB), and on an unusable
    /// screen.
    pub fn continuation(&self) -> Option<Vec<u8>> {
        self.raw.as_ref()?.continuation().filter(|c| !c.is_empty())
    }

    fn apply_scrollback_limit(&self, raw: &Raw) -> Result<()> {
        if self.scrollback == 0 {
            return raw.set_usize(ffi::OPT_SCROLLBACK_MAX_BYTES, Some(0), "turning scrollback off");
        }
        // Whole pages are dropped, so allow two pages' rows above the limit.
        let (cols, _) = self.size;
        let page_rows = PAGE_CELLS.div_ceil(usize::from(cols.max(1)));
        let lines = self.scrollback.saturating_add(2 * page_rows);
        raw.set_usize(ffi::OPT_SCROLLBACK_MAX_BYTES, None, "lifting the scrollback byte limit")?;
        raw.set_usize(ffi::OPT_SCROLLBACK_MAX_LINES, Some(lines), "setting the scrollback limit")
    }

    /// Make the next resize fail as if the library had run out of memory.
    #[cfg(test)]
    fn fail_next_resize(&mut self) {
        if let Some(raw) = self.raw.as_mut() {
            raw.fail_next_resize();
        }
    }
}

/// Cells in one standard libghostty-vt page (215 × 215, `std_capacity` in
/// its `page.zig`): history is dropped a page at a time.
pub(crate) const PAGE_CELLS: usize = 215 * 215;

impl Drop for Screen {
    fn drop(&mut self) {
        // Free the terminal first, so nothing can call back into the sink.
        drop(self.raw.take());
        // SAFETY: the sink came from `Box::leak` in `with_scrollback` and is
        // freed only here. The terminal is gone, and an abandoned one is
        // never called again, so no callback can reach the sink.
        drop(unsafe { Box::from_raw(self.sink.as_ptr()) });
    }
}
