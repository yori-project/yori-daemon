//! The rows of a render state, top to bottom: each one's identity, dirty
//! mark, soft wrap, selection, cells and text.

use super::cells::{Cells, Width};
use super::{RenderState, RowId};
use crate::ffi;
use std::ffi::c_void;
use std::ptr;

/// The rows of a [`RenderState`], top to bottom.
pub struct Rows<'a> {
    pub(super) state: &'a mut RenderState,
    pub(super) ready: bool,
    pub(super) full: bool,
    pub(super) y: u16,
}

impl Rows<'_> {
    /// The next row down, or `None` after the last.
    #[allow(clippy::should_implement_trait)] // a lending iterator
    pub fn next(&mut self) -> Option<Row<'_>> {
        let it = self.state.rows.as_ptr();
        // SAFETY: our iterator, filled from our state in `rows()`.
        if !self.ready || !unsafe { ffi::ghostty_render_state_row_iterator_next(it) } {
            self.ready = false;
            return None;
        }
        let y = self.y;
        self.y = self.y.saturating_add(1);
        let mut dirty = true;
        let mut raw: ffi::GhosttyRow = 0;
        let mut id = ffi::GhosttyRenderStateRowId::default();
        let keys = [ffi::ROW_DATA_DIRTY, ffi::ROW_DATA_RAW, ffi::ROW_DATA_ID];
        let mut values: [*mut c_void; 3] = [(&raw mut dirty).cast(), (&raw mut raw).cast(), (&raw mut id).cast()];
        // SAFETY: the iterator is on a row; each value points at the type
        // its key documents (bool, GhosttyRow, GhosttyRenderStateRowId).
        let read = unsafe {
            ffi::ghostty_render_state_row_get_multi(it, keys.len(), keys.as_ptr(), values.as_mut_ptr(), ptr::null_mut())
        };
        if read != ffi::SUCCESS {
            dirty = true;
        }
        let mut wraps = false;
        // SAFETY: a row value from the iterator; WRAP is bool.
        if unsafe { ffi::ghostty_row_get(raw, ffi::ROW_WRAP, (&raw mut wraps).cast()) } != ffi::SUCCESS {
            wraps = false;
        }
        let state = &mut *self.state;
        Some(Row {
            it,
            cells: state.cells.as_ptr(),
            utf8: &mut state.utf8,
            text: &mut state.text,
            y,
            id: RowId(id.bits),
            dirty: self.full || dirty,
            wraps,
        })
    }
}

/// One row of a [`RenderState`].
pub struct Row<'a> {
    it: ffi::GhosttyRenderStateRowIterator,
    cells: ffi::GhosttyRenderStateRowCells,
    utf8: &'a mut Vec<u8>,
    text: &'a mut String,
    y: u16,
    id: RowId,
    dirty: bool,
    wraps: bool,
}

impl Row<'_> {
    /// Its row in the viewport, from 0 at the top.
    pub fn y(&self) -> u16 {
        self.y
    }

    /// Its identity, to cache its shaped text by.
    pub fn id(&self) -> RowId {
        self.id
    }

    /// It changed since the last [`RenderState::frame_done`] (always, after
    /// a [`Dirty::Full`](super::Dirty::Full) update). Conservative: a row may be dirty with the
    /// same contents (every row is, after the screen scrolls).
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Its text continues on the next row (a soft wrap).
    pub fn wraps(&self) -> bool {
        self.wraps
    }

    /// The selected columns of this row, first and last inclusive.
    pub fn selection(&self) -> Option<(u16, u16)> {
        let mut sel = ffi::GhosttyRenderStateRowSelection {
            size: size_of::<ffi::GhosttyRenderStateRowSelection>(),
            start_x: 0,
            end_x: 0,
        };
        // SAFETY: the iterator is on this row; SELECTION fills a sized
        // `GhosttyRenderStateRowSelection` (NO_VALUE: none).
        let result =
            unsafe { ffi::ghostty_render_state_row_get(self.it, ffi::ROW_DATA_SELECTION, (&raw mut sel).cast()) };
        (result == ffi::SUCCESS).then_some((sel.start_x, sel.end_x))
    }

    /// The row's cells, left to right, one per column; a lending iterator:
    /// `while let Some(cell) = cells.next()`.
    pub fn cells(&mut self) -> Cells<'_> {
        let mut cells = self.cells;
        // SAFETY: the iterator is on this row; CELLS fills our pre-allocated
        // cells, passed by pointer.
        let ready = unsafe { ffi::ghostty_render_state_row_get(self.it, ffi::ROW_DATA_CELLS, (&raw mut cells).cast()) }
            == ffi::SUCCESS;
        Cells { cells: self.cells, utf8: self.utf8, text: self.text, ready, col: 0 }
    }

    /// The row's text, trailing blanks trimmed: what [`Screen::rows`](crate::Screen::rows)
    /// gives for the same row of the live screen, which leaves out a
    /// combining mark on a space (the cell's [`Cell::text`](super::Cell::text) has it).
    pub fn text(&mut self) -> String {
        let mut line = String::new();
        let mut cells = self.cells();
        while let Some(cell) = cells.next() {
            match cell.width {
                Width::SpacerTail | Width::SpacerHead => {}
                _ if cell.text.is_empty() || cell.text.starts_with(' ') => line.push(' '),
                _ => line.push_str(cell.text),
            }
        }
        line.truncate(line.trim_end_matches(' ').len());
        line
    }
}
