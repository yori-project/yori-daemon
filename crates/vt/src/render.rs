//! What the app draws for a pane: libghostty-vt's render state, synchronized
//! output, the pane's own scroll position and default colours.
//!
//! A [`RenderState`] is a frame-ready copy of a [`Screen`]'s viewport.
//! Update it from the screen, which only needs the screen for the call
//! itself, then read rows, cells, the cursor and colours from it without
//! the screen, draw, and call [`RenderState::frame_done`]:
//!
//! ```
//! use yori_vt::{RenderState, Screen};
//!
//! let mut screen = Screen::new(80, 24)?;
//! let mut state = RenderState::new()?;
//! screen.feed(b"hello \x1b[1mworld\x1b[m");
//! state.update(&mut screen)?;
//! let mut rows = state.rows();
//! while let Some(mut row) = rows.next() {
//!     if !row.is_dirty() {
//!         continue; // the app reuses its shaped row, cached by `row.id()`
//!     }
//!     let mut cells = row.cells();
//!     while let Some(cell) = cells.next() {
//!         let _ = (cell.col, cell.text, cell.style.bold, cell.fg);
//!     }
//! }
//! state.frame_done();
//! # anyhow::Ok(())
//! ```
//!
//! Dirty marks live in the terminal and an update consumes them, so a
//! render state can only tell what changed if it made the terminal's
//! previous update. Anything else that updates a render state from the
//! same screen (a second `RenderState`, or [`Screen::redraw`], which reads
//! the cursor shape through one) is counted, and the next
//! [`RenderState::update`] then starts afresh and reports every row dirty.
//! Use one `RenderState` per screen.
//!
//! Rows, cells and their text borrow the render state, so the compiler
//! rejects keeping any of them across an update, holding two rows or two
//! cells at once, or keeping a row while asking for the rows again (the
//! library reuses one iterator for each):
//!
//! ```compile_fail,E0499
//! # let mut screen = yori_vt::Screen::new(10, 2).unwrap();
//! # let mut state = yori_vt::RenderState::new().unwrap();
//! let mut rows = state.rows();
//! let mut row = rows.next().unwrap();
//! let mut cells = row.cells();
//! let text = cells.next().unwrap().text;
//! state.update(&mut screen).unwrap(); // text kept across an update
//! println!("{text}");
//! ```
//!
//! ```compile_fail,E0499
//! # let mut state = yori_vt::RenderState::new().unwrap();
//! let mut rows = state.rows();
//! let first = rows.next().unwrap();
//! let second = rows.next().unwrap(); // two rows at once
//! println!("{} {}", first.y(), second.y());
//! ```
//!
//! ```compile_fail,E0499
//! # let mut state = yori_vt::RenderState::new().unwrap();
//! let mut rows = state.rows();
//! let mut row = rows.next().unwrap();
//! let mut cells = row.cells();
//! let a = cells.next().unwrap();
//! let b = cells.next().unwrap(); // two cells at once
//! println!("{} {}", a.col, b.col);
//! ```
//!
//! ```compile_fail,E0499
//! # let mut state = yori_vt::RenderState::new().unwrap();
//! let mut rows = state.rows();
//! let row = rows.next().unwrap();
//! let again = state.rows(); // a row kept across `rows()`
//! println!("{}", row.y());
//! ```
//!
//! # Gaps in libghostty-vt (Ghostty 1.4.0)
//!
//! - With grapheme clustering (mode 2027) off, a zero-width character that
//!   joins an existing cell doesn't mark its row dirty. The wrapper
//!   rebuilds in full after any write with one (see `note_output`); remove
//!   that when the submodule moves to a Ghostty that marks the row.
//! - When a wide character's spacer head (the blank left at the end of a
//!   row whose wide character wrapped) is cleared from the row above, that
//!   row isn't marked dirty either. Harmless today: a spacer head draws
//!   nothing whatever it holds, and the row's text and styles are
//!   unchanged; only its [`Width`] reads stale.

mod app;
mod cells;
mod colors;
mod cursor;
mod handle;
mod rows;
mod style;
mod viewport;

pub(crate) use app::{App, configure, note_output};
pub use cells::{Cell, Cells, Width};
pub use colors::{Colors, DefaultColors, Rgb};
pub use cursor::{Cursor, CursorShape};
pub use rows::{Row, Rows};
pub use style::{Color, Style, Underline};
pub use viewport::{Scroll, Scrollbar};

use crate::Screen;
use crate::ffi;
use crate::raw::{Raw, check};
use anyhow::{Context as _, Result};
use handle::Handle;
use std::ffi::c_int;
use std::ptr::{self, NonNull};

/// How much of the frame changed since the last [`RenderState::frame_done`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dirty {
    /// Nothing: the frame can be skipped.
    Clean,
    /// Some rows: [`Row::is_dirty`] says which.
    Partial,
    /// Everything (a resize, a palette change, a fresh start): every row
    /// reports dirty.
    Full,
}

/// A row's identity across updates: it stays with the row as the screen
/// scrolls (output or the viewport), so a renderer can key its cache of
/// shaped rows by it. Ids are never reused; a row a program changes in
/// place may get a new one. Reuse a cached row only when its id is
/// present and the row isn't dirty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowId([u64; 2]);

/// A frame-ready copy of a [`Screen`]'s viewport: rows with
/// ids that survive scrolling, which rows changed since the last frame,
/// cells with their text, width, style and resolved colours, the cursor,
/// the colours, and the selection.
///
/// `Send` but not `Sync`: update it with the screen at hand (under the
/// pane's lock), then read it on any one thread without the screen.
/// Nothing here panics on any screen contents.
pub struct RenderState {
    state: Handle,
    rows: NonNull<ffi::RowIteratorImpl>,
    cells: NonNull<ffi::RowCellsImpl>,
    /// `(terminal serial, render updates)` after this state's last update
    /// of that terminal; `None` before the first, or when its contents
    /// can't be followed on from (a captured hold frame).
    seen: Option<(u64, u64)>,
    /// The state has never been updated: its first update is a full one.
    fresh: bool,
    /// Scratch for a cell's text.
    utf8: Vec<u8>,
    text: String,
}

// SAFETY: render states and their iterators have no thread affinity; they
// need calls on them serialized, which `!Sync` (from the pointers) and
// `&mut self` give.
unsafe impl Send for RenderState {}

impl RenderState {
    /// An empty render state; its first update is a full one.
    pub fn new() -> Result<Self> {
        let state = Handle::new()?;
        let mut rows = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        check(
            unsafe { ffi::ghostty_render_state_row_iterator_new(ptr::null(), &mut rows) },
            "creating a row iterator",
        )?;
        let rows = NonNull::new(rows).context("libghostty-vt returned no row iterator")?;
        let mut cells = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        let made =
            check(unsafe { ffi::ghostty_render_state_row_cells_new(ptr::null(), &mut cells) }, "creating row cells")
                .and_then(|()| NonNull::new(cells).context("libghostty-vt returned no row cells"));
        let cells = match made {
            Ok(cells) => cells,
            Err(e) => {
                // SAFETY: created above, freed once.
                unsafe { ffi::ghostty_render_state_row_iterator_free(rows.as_ptr()) };
                return Err(e);
            }
        };
        Ok(RenderState {
            state,
            rows,
            cells,
            seen: None,
            fresh: true,
            utf8: Vec::with_capacity(16),
            text: String::new(),
        })
    }

    /// Bring the state up to date with `screen`'s viewport. Marks what
    /// changed since the last update, adding to marks not yet cleared by
    /// [`RenderState::frame_done`].
    ///
    /// While the program holds the frame (synchronized output, with
    /// [`Screen::set_render_holds`] on), this keeps the frame from when the
    /// hold began, and reports [`Dirty::Clean`] once it is drawn; when the
    /// hold ends the next update reports [`Dirty::Full`].
    ///
    /// An unusable screen is an error, and the state keeps its last frame.
    pub fn update(&mut self, screen: &mut Screen) -> Result<()> {
        screen.app_mut().rendered = true;
        let held = screen.render_hold().is_some();
        let frame = screen.app_mut().frame.take();
        if held {
            if let Some(frame) = frame {
                self.state = frame;
                self.fresh = false;
                self.seen = None;
            }
            return Ok(());
        }
        let unmarked = std::mem::take(&mut screen.app_mut().unmarked_join);
        let raw = screen.raw.as_ref().context(crate::UNUSABLE)?;
        let epoch = |raw: &Raw, app: &App| (raw.serial(), raw.render_updates().wrapping_add(app.captures));
        if !self.fresh && (unmarked || self.seen != Some(epoch(raw, screen.app()))) {
            // Another update consumed the dirty marks, or a row changed
            // without one: this update can't tell what changed, so it
            // starts from nothing (a full rebuild).
            self.state = Handle::new()?;
            self.fresh = true;
        }
        // SAFETY: our live state; `&mut self` means nothing is reading it.
        let result = unsafe { raw.update_render_state(self.state.ptr()) };
        // A failed update may have consumed marks for rows it didn't
        // rebuild: the next one starts afresh.
        self.seen = result.is_ok().then(|| epoch(raw, screen.app()));
        self.fresh = false;
        result
    }

    /// The frame is drawn: clear every dirty mark.
    pub fn frame_done(&mut self) {
        // SAFETY: our live state. Only fails for NULL.
        let _ = unsafe { ffi::ghostty_render_state_clean(self.state.ptr()) };
    }

    /// Read a value whose C output type is `T`.
    ///
    /// # Safety
    /// `T` must be exactly the documented output type of `data`.
    unsafe fn get<T>(&self, data: c_int, out: &mut T) -> bool {
        // SAFETY: our live state; the caller guarantees the type.
        unsafe { ffi::ghostty_render_state_get(self.state.ptr(), data, ptr::from_mut(out).cast()) == ffi::SUCCESS }
    }

    /// `(cols, rows)` of the viewport; `(0, 0)` before the first update.
    pub fn size(&self) -> (u16, u16) {
        let (mut cols, mut rows) = (0u16, 0u16);
        // SAFETY: COLS and ROWS are uint16_t.
        let ok = unsafe { self.get(ffi::RENDER_DATA_COLS, &mut cols) && self.get(ffi::RENDER_DATA_ROWS, &mut rows) };
        if ok { (cols, rows) } else { (0, 0) }
    }

    /// What changed since the last [`RenderState::frame_done`].
    pub fn dirty(&self) -> Dirty {
        let mut dirty: c_int = ffi::RENDER_DIRTY_FULL;
        // SAFETY: DIRTY is `GhosttyRenderStateDirty`, a C int enum.
        if !unsafe { self.get(ffi::RENDER_DATA_DIRTY, &mut dirty) } {
            return Dirty::Full;
        }
        match dirty {
            ffi::RENDER_DIRTY_FALSE => Dirty::Clean,
            ffi::RENDER_DIRTY_PARTIAL => Dirty::Partial,
            _ => Dirty::Full,
        }
    }

    /// The rows of the viewport that changed since the last
    /// [`RenderState::frame_done`], top to bottom.
    pub fn dirty_rows(&mut self) -> Vec<u16> {
        let mut out = Vec::new();
        let mut rows = self.rows();
        while let Some(row) = rows.next() {
            if row.is_dirty() {
                out.push(row.y());
            }
        }
        out
    }

    /// The cursor as of the last update.
    pub fn cursor(&self) -> Cursor {
        let mut c = ffi::GhosttyRenderStateCursor {
            size: size_of::<ffi::GhosttyRenderStateCursor>(),
            viewport_has_value: false,
            viewport_x: 0,
            viewport_y: 0,
            wide_tail: false,
            visible: true,
            blinking: false,
            password_input: false,
            visual_style: ffi::CURSOR_BLOCK,
        };
        // SAFETY: CURSOR fills a sized `GhosttyRenderStateCursor`.
        if !unsafe { self.get(ffi::RENDER_DATA_CURSOR, &mut c) } {
            return Cursor::default();
        }
        Cursor {
            position: c.viewport_has_value.then_some((c.viewport_x, c.viewport_y)),
            on_wide_tail: c.viewport_has_value && c.wide_tail,
            visible: c.visible,
            blinking: c.blinking,
            shape: match c.visual_style {
                ffi::CURSOR_BAR => CursorShape::Bar,
                ffi::CURSOR_UNDERLINE => CursorShape::Underline,
                ffi::CURSOR_BLOCK_HOLLOW => CursorShape::BlockHollow,
                _ => CursorShape::Block,
            },
            password_input: c.password_input,
        }
    }

    /// The colours as of the last update. The default colours and the
    /// cursor's are copied on every update, but a change to them alone
    /// (OSC 10, 11, 12) marks nothing dirty: a renderer compares them
    /// itself. A palette change (OSC 4) makes the update a full one.
    pub fn colors(&self) -> Colors {
        let mut c = ffi::GhosttyRenderStateColors {
            size: size_of::<ffi::GhosttyRenderStateColors>(),
            background: ffi::GhosttyColorRgb::default(),
            foreground: ffi::GhosttyColorRgb::default(),
            cursor: ffi::GhosttyColorRgb::default(),
            cursor_has_value: false,
            palette: [ffi::GhosttyColorRgb::default(); 256],
        };
        // SAFETY: COLORS fills a sized `GhosttyRenderStateColors`.
        if !unsafe { self.get(ffi::RENDER_DATA_COLORS, &mut c) } {
            return Colors::default();
        }
        Colors {
            foreground: c.foreground.into(),
            background: c.background.into(),
            cursor: c.cursor_has_value.then(|| c.cursor.into()),
            palette: c.palette.map(Rgb::from),
        }
    }

    /// The viewport's rows, top to bottom; a lending iterator:
    /// `while let Some(row) = rows.next()`.
    pub fn rows(&mut self) -> Rows<'_> {
        let full = self.dirty() == Dirty::Full;
        let mut it = self.rows.as_ptr();
        // SAFETY: ROW_ITERATOR fills our pre-allocated iterator, passed by
        // pointer; it reads our state until the next update, which the
        // borrow below rules out.
        let ready = unsafe { self.get(ffi::RENDER_DATA_ROW_ITERATOR, &mut it) };
        Rows { state: self, ready, full, y: 0 }
    }

    /// Each row's text, trailing blanks trimmed, as [`Screen::rows`] gives
    /// it for the live screen.
    pub fn text(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        let mut rows = self.rows();
        while let Some(mut row) = rows.next() {
            out.push(row.text());
        }
        out
    }
}

impl Drop for RenderState {
    fn drop(&mut self) {
        // SAFETY: ours, freed once; the state is freed by its own drop.
        unsafe {
            ffi::ghostty_render_state_row_cells_free(self.cells.as_ptr());
            ffi::ghostty_render_state_row_iterator_free(self.rows.as_ptr());
        }
    }
}
