//! The cells of a render state's row, left to right: each one's text,
//! width, style, resolved colours, selection and hyperlink.

use super::colors::Rgb;
use super::style::Style;
use crate::ffi;
use std::ffi::{c_int, c_void};
use std::ptr;

/// How wide a cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Width {
    /// One column.
    Narrow,
    /// The first of a wide character's two columns: draw the glyph across
    /// this cell and the next.
    Wide,
    /// The second column of a wide character: draw nothing.
    SpacerTail,
    /// The last column of a row whose wide character didn't fit and
    /// wrapped to the next row: draw nothing.
    SpacerHead,
}

/// One cell of a [`Row`](super::Row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell<'a> {
    /// Its column, from 0 on the left.
    pub col: u16,
    /// Its grapheme cluster (the base character and any combining marks),
    /// or empty for a blank cell.
    pub text: &'a str,
    /// How many columns it takes, or that it is the rest of a wide one.
    pub width: Width,
    /// Its attributes as the program set them.
    pub style: Style,
    /// The text's colour with the palette applied; `None`: the default
    /// foreground. Bold-as-bright is the renderer's choice.
    pub fg: Option<Rgb>,
    /// The cell's background with the palette applied (from its style, or
    /// from an erase in a colour); `None`: the default background.
    pub bg: Option<Rgb>,
    /// It is in the selection.
    pub selected: bool,
    /// It is part of a hyperlink (OSC 8): [`Screen::hyperlink_at`](crate::Screen::hyperlink_at) gives
    /// the link.
    pub hyperlink: bool,
}

/// The cells of a [`Row`](super::Row), left to right.
pub struct Cells<'a> {
    pub(super) cells: ffi::GhosttyRenderStateRowCells,
    pub(super) utf8: &'a mut Vec<u8>,
    pub(super) text: &'a mut String,
    pub(super) ready: bool,
    pub(super) col: u16,
}

impl Cells<'_> {
    /// The next cell right, or `None` after the last column.
    #[allow(clippy::should_implement_trait)] // a lending iterator
    pub fn next(&mut self) -> Option<Cell<'_>> {
        // SAFETY: our cells, filled for the current row.
        if !self.ready || !unsafe { ffi::ghostty_render_state_row_cells_next(self.cells) } {
            self.ready = false;
            return None;
        }
        let col = self.col;
        self.col = self.col.saturating_add(1);
        let cells = self.cells;
        // SAFETY: our cells, just moved onto a cell.
        let CellFlags { raw, styled, selected } = unsafe { read_flags(cells) };
        let width = width(raw);
        let hyperlink = has_hyperlink(raw);
        let bg_only = colours_only_its_background(raw);
        let Paint { style, fg, bg } = if styled || bg_only {
            // SAFETY: our cells, still on the same cell.
            unsafe { read_paint(cells) }
        } else {
            Paint::default()
        };
        self.read_text(cells);
        Some(Cell { col, text: self.text.as_str(), width, style, fg, bg, selected, hyperlink })
    }

    /// The current cell's grapheme cluster into `self.text`.
    fn read_text(&mut self, cells: ffi::GhosttyRenderStateRowCells) {
        self.text.clear();
        for _ in 0..2 {
            let cap = self.utf8.capacity();
            let mut buf = ffi::GhosttyBuffer { ptr: self.utf8.as_mut_ptr(), cap, len: 0 };
            // SAFETY: the cells are on a cell; GRAPHEMES_UTF8 writes at most
            // `cap` bytes into our buffer, or reports the size it needs.
            let result = unsafe {
                ffi::ghostty_render_state_row_cells_get(cells, ffi::CELLS_DATA_GRAPHEMES_UTF8, (&raw mut buf).cast())
            };
            match result {
                ffi::SUCCESS if buf.len <= cap => {
                    // SAFETY: the library wrote `len` bytes, within capacity.
                    unsafe { self.utf8.set_len(buf.len) };
                    self.text.push_str(&String::from_utf8_lossy(&self.utf8[..]));
                    // SAFETY: shrinking to nothing; the bytes are copied.
                    unsafe { self.utf8.set_len(0) };
                    return;
                }
                ffi::OUT_OF_SPACE => self.utf8.reserve(buf.len.saturating_sub(self.utf8.len())),
                _ => return,
            }
        }
    }
}

/// What the cells say of the cell they are on before its looks: its value,
/// whether it has a style of its own, and whether it is selected.
struct CellFlags {
    raw: ffi::GhosttyCell,
    styled: bool,
    selected: bool,
}

/// The current cell's [`CellFlags`], in one call. That call stops at the
/// first failure, so if it fails each is read on its own, a blank cell's
/// where one fails.
///
/// # Safety
///
/// `cells` must be a live row's cells, moved onto a cell.
unsafe fn read_flags(cells: ffi::GhosttyRenderStateRowCells) -> CellFlags {
    let mut raw: ffi::GhosttyCell = 0;
    let mut styled = false;
    let mut selected = false;
    let keys = [ffi::CELLS_DATA_RAW, ffi::CELLS_DATA_HAS_STYLING, ffi::CELLS_DATA_SELECTED];
    let mut values: [*mut c_void; 3] = [(&raw mut raw).cast(), (&raw mut styled).cast(), (&raw mut selected).cast()];
    // SAFETY: the cells are on a cell; each value points at the type its
    // key documents: RAW (GhosttyCell), HAS_STYLING and SELECTED (bool).
    let read = unsafe {
        ffi::ghostty_render_state_row_cells_get_multi(
            cells,
            keys.len(),
            keys.as_ptr(),
            values.as_mut_ptr(),
            ptr::null_mut(),
        )
    };
    if read != ffi::SUCCESS {
        // SAFETY: the cells are on a cell; RAW is a GhosttyCell.
        if !unsafe { cells_get(cells, ffi::CELLS_DATA_RAW, &mut raw) } {
            raw = 0;
        }
        // SAFETY: the cells are on a cell; HAS_STYLING is a bool.
        if !unsafe { cells_get(cells, ffi::CELLS_DATA_HAS_STYLING, &mut styled) } {
            styled = false;
        }
        // SAFETY: the cells are on a cell; SELECTED is a bool.
        if !unsafe { cells_get(cells, ffi::CELLS_DATA_SELECTED, &mut selected) } {
            selected = false;
        }
    }
    CellFlags { raw, styled, selected }
}

/// Read the current cell's value of `data` into `out`, whether it could.
///
/// # Safety
///
/// `cells` must be a live row's cells, moved onto a cell, and `T` must be
/// the C output type `data` documents.
unsafe fn cells_get<T>(cells: ffi::GhosttyRenderStateRowCells, data: c_int, out: &mut T) -> bool {
    // SAFETY: the caller's contract: the cells are on a cell and `out` is
    // the type `data` documents.
    unsafe { ffi::ghostty_render_state_row_cells_get(cells, data, ptr::from_mut(out).cast()) == ffi::SUCCESS }
}

/// A C int enum of the cell value `raw` (WIDE, CONTENT_TAG).
fn cell_enum(raw: ffi::GhosttyCell, data: c_int) -> Option<c_int> {
    let mut out: c_int = 0;
    // SAFETY: a cell value; WIDE and CONTENT_TAG are C int enums.
    (unsafe { ffi::ghostty_cell_get(raw, data, (&raw mut out).cast()) } == ffi::SUCCESS).then_some(out)
}

/// How wide the cell `raw` is; narrow when the library can't say.
fn width(raw: ffi::GhosttyCell) -> Width {
    match cell_enum(raw, ffi::CELL_DATA_WIDE) {
        Some(ffi::CELL_WIDE_WIDE) => Width::Wide,
        Some(ffi::CELL_WIDE_SPACER_TAIL) => Width::SpacerTail,
        Some(ffi::CELL_WIDE_SPACER_HEAD) => Width::SpacerHead,
        _ => Width::Narrow,
    }
}

/// Whether the cell `raw` is part of a hyperlink; not when the library
/// can't say.
fn has_hyperlink(raw: ffi::GhosttyCell) -> bool {
    let mut hyperlink = false;
    // SAFETY: a cell value; HAS_HYPERLINK is bool.
    if unsafe { ffi::ghostty_cell_get(raw, ffi::CELL_DATA_HAS_HYPERLINK, (&raw mut hyperlink).cast()) } != ffi::SUCCESS
    {
        hyperlink = false;
    }
    hyperlink
}

/// Whether the cell `raw` holds only a background colour (from an erase in
/// a colour): its colours are read although it has no style of its own.
fn colours_only_its_background(raw: ffi::GhosttyCell) -> bool {
    matches!(
        cell_enum(raw, ffi::CELL_DATA_CONTENT_TAG),
        Some(ffi::CELL_CONTENT_BG_COLOR_PALETTE | ffi::CELL_CONTENT_BG_COLOR_RGB)
    )
}

/// How a cell is painted: its style and its colours with the palette
/// applied. The default is a plain cell's.
#[derive(Default)]
struct Paint {
    style: Style,
    fg: Option<Rgb>,
    bg: Option<Rgb>,
}

/// The current cell's [`Paint`]; what can't be read stays the default.
///
/// # Safety
///
/// `cells` must be a live row's cells, moved onto a cell.
unsafe fn read_paint(cells: ffi::GhosttyRenderStateRowCells) -> Paint {
    let mut paint = Paint::default();
    let mut s = ffi::GhosttyStyle::sized();
    // SAFETY: the cells are on a cell; STYLE is a GhosttyStyle.
    if unsafe { cells_get(cells, ffi::CELLS_DATA_STYLE, &mut s) } {
        paint.style = Style::from(&s);
    }
    let mut c = ffi::GhosttyColorRgb::default();
    // SAFETY: the cells are on a cell; FG_COLOR is a GhosttyColorRgb.
    if unsafe { cells_get(cells, ffi::CELLS_DATA_FG_COLOR, &mut c) } {
        paint.fg = Some(c.into());
    }
    // SAFETY: the cells are on a cell; BG_COLOR is a GhosttyColorRgb.
    if unsafe { cells_get(cells, ffi::CELLS_DATA_BG_COLOR, &mut c) } {
        paint.bg = Some(c.into());
    }
    paint
}
