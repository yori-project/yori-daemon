//! The render state: a frame-ready copy of a terminal's viewport, its rows,
//! cells and their styles.

use super::{GhosttyAllocator, GhosttyColorRgb, GhosttyResult, GhosttyTerminal};
use std::ffi::{c_int, c_void};
use std::marker::{PhantomData, PhantomPinned};

opaque!(RenderStateImpl);
opaque!(RowIteratorImpl);
opaque!(RowCellsImpl);

pub type GhosttyRenderState = *mut RenderStateImpl;
pub type GhosttyRenderStateRowIterator = *mut RowIteratorImpl;
pub type GhosttyRenderStateRowCells = *mut RowCellsImpl;

/// `GhosttyCell`: a packed cell value, read with `ghostty_cell_get`.
pub type GhosttyCell = u64;
/// `GhosttyRow`: an opaque row value, read with `ghostty_row_get`.
pub type GhosttyRow = u64;

/// `GhosttyBuffer`: a caller-provided byte buffer.
#[repr(C)]
pub struct GhosttyBuffer {
    pub ptr: *mut u8,
    pub cap: usize,
    pub len: usize,
}

/// `GhosttyRenderStateRowId`: compare both words.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct GhosttyRenderStateRowId {
    pub bits: [u64; 2],
}

/// `GhosttyRenderStateRowSelection` (sized).
#[repr(C)]
pub struct GhosttyRenderStateRowSelection {
    pub size: usize,
    pub start_x: u16,
    pub end_x: u16,
}

/// `GhosttyRenderStateCursor` (sized). The viewport fields are only
/// meaningful when `viewport_has_value` is set.
#[repr(C)]
pub struct GhosttyRenderStateCursor {
    pub size: usize,
    pub viewport_has_value: bool,
    pub viewport_x: u16,
    pub viewport_y: u16,
    pub wide_tail: bool,
    pub visible: bool,
    pub blinking: bool,
    pub password_input: bool,
    pub visual_style: c_int,
}

/// `GhosttyRenderStateColors` (sized). `cursor` only when `cursor_has_value`.
#[repr(C)]
pub struct GhosttyRenderStateColors {
    pub size: usize,
    pub background: GhosttyColorRgb,
    pub foreground: GhosttyColorRgb,
    pub cursor: GhosttyColorRgb,
    pub cursor_has_value: bool,
    pub palette: [GhosttyColorRgb; 256],
}

/// `GhosttyStyleColorValue`: which arm is live is the tag's.
#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyStyleColorValue {
    pub palette: u8,
    pub rgb: GhosttyColorRgb,
    pub _padding: u64,
}

/// `GhosttyStyleColor`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyStyleColor {
    pub tag: c_int,
    pub value: GhosttyStyleColorValue,
}

/// `GhosttyStyle` (sized).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyStyle {
    pub size: usize,
    pub fg_color: GhosttyStyleColor,
    pub bg_color: GhosttyStyleColor,
    pub underline_color: GhosttyStyleColor,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub blink: bool,
    pub inverse: bool,
    pub invisible: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: c_int,
}

impl GhosttyStyle {
    pub fn sized() -> Self {
        let none = GhosttyStyleColor { tag: STYLE_COLOR_NONE, value: GhosttyStyleColorValue { _padding: 0 } };
        GhosttyStyle {
            size: size_of::<Self>(),
            fg_color: none,
            bg_color: none,
            underline_color: none,
            bold: false,
            italic: false,
            faint: false,
            blink: false,
            inverse: false,
            invisible: false,
            strikethrough: false,
            overline: false,
            underline: 0,
        }
    }
}

/// `GhosttyRenderStateData`.
pub const RENDER_DATA_CURSOR_VISUAL_STYLE: c_int = 10;
pub const RENDER_DATA_CURSOR_BLINKING: c_int = 12;

/// `GhosttyRenderStateCursorVisualStyle`.
pub const CURSOR_BAR: c_int = 0;
pub const CURSOR_BLOCK: c_int = 1;
pub const CURSOR_UNDERLINE: c_int = 2;
pub const CURSOR_BLOCK_HOLLOW: c_int = 3;

// GhosttyRenderStateDirty.
pub const RENDER_DIRTY_FALSE: c_int = 0;
pub const RENDER_DIRTY_PARTIAL: c_int = 1;
pub const RENDER_DIRTY_FULL: c_int = 2;

// GhosttyRenderStateData.
pub const RENDER_DATA_COLS: c_int = 1;
pub const RENDER_DATA_ROWS: c_int = 2;
pub const RENDER_DATA_DIRTY: c_int = 3;
pub const RENDER_DATA_ROW_ITERATOR: c_int = 4;
pub const RENDER_DATA_CURSOR: c_int = 18;
pub const RENDER_DATA_COLORS: c_int = 19;

// GhosttyRenderStateOption.
#[cfg(test)]
pub const RENDER_OPTION_DIRTY: c_int = 0;

// GhosttyRenderStateRowData.
pub const ROW_DATA_DIRTY: c_int = 1;
pub const ROW_DATA_RAW: c_int = 2;
pub const ROW_DATA_CELLS: c_int = 3;
pub const ROW_DATA_SELECTION: c_int = 4;
pub const ROW_DATA_ID: c_int = 7;

// GhosttyRenderStateRowCellsData.
pub const CELLS_DATA_RAW: c_int = 1;
pub const CELLS_DATA_STYLE: c_int = 2;
pub const CELLS_DATA_BG_COLOR: c_int = 5;
pub const CELLS_DATA_FG_COLOR: c_int = 6;
pub const CELLS_DATA_SELECTED: c_int = 7;
pub const CELLS_DATA_HAS_STYLING: c_int = 8;
pub const CELLS_DATA_GRAPHEMES_UTF8: c_int = 9;

// GhosttyCellData.
pub const CELL_DATA_CONTENT_TAG: c_int = 2;
pub const CELL_DATA_WIDE: c_int = 3;
pub const CELL_DATA_HAS_HYPERLINK: c_int = 7;

// GhosttyCellContentTag.
pub const CELL_CONTENT_BG_COLOR_PALETTE: c_int = 2;
pub const CELL_CONTENT_BG_COLOR_RGB: c_int = 3;

// GhosttyCellWide.
#[cfg(test)]
pub const CELL_WIDE_NARROW: c_int = 0;
pub const CELL_WIDE_WIDE: c_int = 1;
pub const CELL_WIDE_SPACER_TAIL: c_int = 2;
pub const CELL_WIDE_SPACER_HEAD: c_int = 3;

// GhosttyRowData.
pub const ROW_WRAP: c_int = 1;

// GhosttyStyleColorTag.
pub const STYLE_COLOR_NONE: c_int = 0;
pub const STYLE_COLOR_PALETTE: c_int = 1;
pub const STYLE_COLOR_RGB: c_int = 2;

// GhosttySgrUnderline.
#[cfg(test)]
pub const UNDERLINE_NONE: c_int = 0;
pub const UNDERLINE_SINGLE: c_int = 1;
pub const UNDERLINE_DOUBLE: c_int = 2;
pub const UNDERLINE_CURLY: c_int = 3;
pub const UNDERLINE_DOTTED: c_int = 4;
pub const UNDERLINE_DASHED: c_int = 5;

unsafe extern "C" {
    pub fn ghostty_render_state_new(allocator: GhosttyAllocator, state: *mut GhosttyRenderState) -> GhosttyResult;
    pub fn ghostty_render_state_update(state: GhosttyRenderState, terminal: GhosttyTerminal) -> GhosttyResult;
    pub fn ghostty_render_state_get(state: GhosttyRenderState, data: c_int, out: *mut c_void) -> GhosttyResult;
    pub fn ghostty_render_state_free(state: GhosttyRenderState);

    pub fn ghostty_render_state_clean(state: GhosttyRenderState) -> GhosttyResult;
    pub fn ghostty_render_state_row_iterator_new(
        allocator: GhosttyAllocator,
        out: *mut GhosttyRenderStateRowIterator,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_iterator_free(iterator: GhosttyRenderStateRowIterator);
    pub fn ghostty_render_state_row_iterator_next(iterator: GhosttyRenderStateRowIterator) -> bool;
    pub fn ghostty_render_state_row_get(
        iterator: GhosttyRenderStateRowIterator,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_get_multi(
        iterator: GhosttyRenderStateRowIterator,
        count: usize,
        keys: *const c_int,
        values: *mut *mut c_void,
        out_written: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_cells_new(
        allocator: GhosttyAllocator,
        out: *mut GhosttyRenderStateRowCells,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_cells_free(cells: GhosttyRenderStateRowCells);
    pub fn ghostty_render_state_row_cells_next(cells: GhosttyRenderStateRowCells) -> bool;
    pub fn ghostty_render_state_row_cells_get(
        cells: GhosttyRenderStateRowCells,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_cells_get_multi(
        cells: GhosttyRenderStateRowCells,
        count: usize,
        keys: *const c_int,
        values: *mut *mut c_void,
        out_written: *mut usize,
    ) -> GhosttyResult;

    pub fn ghostty_cell_get(cell: GhosttyCell, data: c_int, out: *mut c_void) -> GhosttyResult;
    pub fn ghostty_row_get(row: GhosttyRow, data: c_int, out: *mut c_void) -> GhosttyResult;
}
