//! The parts of libghostty-vt's C API that this crate uses, written by hand
//! from Ghostty's `include/ghostty/vt/*.h` at the commit `pins.env` pins.
//! Nothing outside this crate sees these. Every enum in the C API is backed by a C `int`.
//!
//! Layouts and enum values are checked against the library's own type
//! manifest (`ghostty_type_json`) by the `abi` test at the end.

use std::ffi::{c_int, c_void};
use std::marker::{PhantomData, PhantomPinned};

/// `GhosttyResult`.
pub type GhosttyResult = c_int;
pub const SUCCESS: GhosttyResult = 0;
pub const OUT_OF_MEMORY: GhosttyResult = -1;
pub const INVALID_VALUE: GhosttyResult = -2;
pub const OUT_OF_SPACE: GhosttyResult = -3;
pub const NO_VALUE: GhosttyResult = -4;

/// Declares an opaque C handle target.
macro_rules! opaque {
    ($name:ident) => {
        #[repr(C)]
        pub struct $name {
            _data: [u8; 0],
            _marker: PhantomData<(*mut u8, PhantomPinned)>,
        }
    };
}

mod format;
mod snapshot;

// ---- For the app: the render state, selection, the
// ---- viewport, and the key, mouse, paste and focus encoders.
mod clipboard;
mod encode;
mod notify;
mod render_state;
mod reply;
mod selection;
mod status;
mod viewport;

pub use clipboard::*;
pub use encode::*;
pub use format::*;
pub use notify::*;
pub use render_state::*;
pub use reply::*;
pub use selection::*;
pub use snapshot::*;
pub use status::*;
pub use viewport::*;

opaque!(TerminalImpl);
opaque!(AllocatorImpl);

pub type GhosttyTerminal = *mut TerminalImpl;
/// We always pass NULL: the library's default allocator.
pub type GhosttyAllocator = *const AllocatorImpl;

/// `GhosttyString`: borrowed bytes.
#[repr(C)]
pub struct GhosttyString {
    pub ptr: *const u8,
    pub len: usize,
}

/// `GhosttyColorRgb`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GhosttyColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// `GhosttyMode`: the mode number, with bit 15 set for ANSI modes.
pub type GhosttyMode = u16;

pub const fn mode(value: u16, ansi: bool) -> GhosttyMode {
    (value & 0x7fff) | ((ansi as u16) << 15)
}

/// `GhosttyTerminalModeConfig`.
#[repr(C)]
pub struct GhosttyTerminalModeConfig {
    pub mode: GhosttyMode,
    pub value: bool,
}

/// `GhosttyPointCoordinate`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyPointCoordinate {
    pub x: u16,
    pub y: u32,
}

/// `GhosttyPointValue`.
#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyPointValue {
    pub coordinate: GhosttyPointCoordinate,
    pub _padding: [u64; 2],
}

/// `GhosttyPoint`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyPoint {
    pub tag: c_int,
    pub value: GhosttyPointValue,
}

/// `GhosttyPointTag`.
pub const POINT_TAG_ACTIVE: c_int = 0;
pub const POINT_TAG_HISTORY: c_int = 3;

/// `GhosttyGridRef`: an untracked reference to a cell, valid until the
/// terminal next changes. A sized struct: `size` must be set.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyGridRef {
    pub size: usize,
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

impl GhosttyGridRef {
    pub fn sized() -> Self {
        GhosttyGridRef { size: size_of::<Self>(), node: std::ptr::null_mut(), x: 0, y: 0 }
    }
}

/// `GhosttySelection` (sized).
#[repr(C)]
pub struct GhosttySelection {
    pub size: usize,
    pub start: GhosttyGridRef,
    pub end: GhosttyGridRef,
    pub rectangle: bool,
}

/// `GhosttyTerminalOption`.
pub const OPT_USERDATA: c_int = 0;
pub const OPT_BELL: c_int = 2;
pub const OPT_TITLE_CHANGED: c_int = 5;
pub const OPT_PWD_CHANGED: c_int = 25;
pub const OPT_SCROLLBACK_MAX_BYTES: c_int = 27;
pub const OPT_SCROLLBACK_MAX_LINES: c_int = 28;
pub const OPT_CONTINUATION_MAX_BYTES: c_int = 31;
pub const OPT_MODE: c_int = 34;
pub const OPT_CLIPBOARD_READ: c_int = 38;

/// `GhosttyTerminalData`.
pub const DATA_COLS: c_int = 1;
pub const DATA_ROWS: c_int = 2;
pub const DATA_CURSOR_X: c_int = 3;
pub const DATA_CURSOR_Y: c_int = 4;
pub const DATA_CURSOR_PENDING_WRAP: c_int = 5;
pub const DATA_ACTIVE_SCREEN: c_int = 6;
pub const DATA_CURSOR_VISIBLE: c_int = 7;
pub const DATA_KITTY_KEYBOARD_FLAGS: c_int = 8;
pub const DATA_TITLE: c_int = 12;
pub const DATA_PWD: c_int = 13;
pub const DATA_SCROLLBACK_ROWS: c_int = 15;
pub const DATA_COLOR_FOREGROUND: c_int = 18;
pub const DATA_COLOR_BACKGROUND: c_int = 19;
pub const DATA_COLOR_CURSOR: c_int = 20;
pub const DATA_COLOR_PALETTE: c_int = 21;
pub const DATA_COLOR_FOREGROUND_DEFAULT: c_int = 22;
pub const DATA_COLOR_BACKGROUND_DEFAULT: c_int = 23;
pub const DATA_COLOR_CURSOR_DEFAULT: c_int = 24;
pub const DATA_COLOR_PALETTE_DEFAULT: c_int = 25;
pub const DATA_MODE: c_int = 37;
pub const DATA_VT_GROUND: c_int = 38;

/// `GhosttyTerminalScreen`.
pub const SCREEN_ALTERNATE: c_int = 1;

/// `GhosttyTerminalBellFn`, `GhosttyTerminalTitleChangedFn` and
/// `GhosttyTerminalPwdChangedFn` all have this shape.
pub type EffectFn = unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

/// `GhosttyTerminalClipboardReadFn`; the request is left untouched.
pub type ClipboardReadFn = unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, read: *const c_void);

unsafe extern "C" {
    pub fn ghostty_terminal_new(
        allocator: GhosttyAllocator,
        terminal: *mut GhosttyTerminal,
        cols: u16,
        rows: u16,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_free(terminal: GhosttyTerminal);
    pub fn ghostty_terminal_resize(
        terminal: GhosttyTerminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_set(terminal: GhosttyTerminal, option: c_int, value: *const c_void) -> GhosttyResult;
    pub fn ghostty_terminal_vt_write(terminal: GhosttyTerminal, data: *const u8, len: usize);
    pub fn ghostty_terminal_get(terminal: GhosttyTerminal, data: c_int, out: *mut c_void) -> GhosttyResult;
    pub fn ghostty_terminal_grid_ref(
        terminal: GhosttyTerminal,
        point: GhosttyPoint,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_continuation_alloc(
        terminal: GhosttyTerminal,
        allocator: GhosttyAllocator,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub fn ghostty_free(allocator: GhosttyAllocator, ptr: *mut u8, len: usize);

    /// The library's type manifest (JSON), for the layout test.
    #[cfg(test)]
    pub fn ghostty_type_json() -> *const std::ffi::c_char;
}

/// `GhosttyTerminalRenderHoldFn`.
pub type RenderHoldFn = unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, held: bool);

// GhosttyTerminalOption.
pub const OPT_COLOR_FOREGROUND: c_int = 11;
pub const OPT_COLOR_BACKGROUND: c_int = 12;
pub const OPT_COLOR_CURSOR: c_int = 13;
pub const OPT_COLOR_PALETTE: c_int = 14;
pub const OPT_SELECTION: c_int = 21;
pub const OPT_DEFAULT_CURSOR_STYLE: c_int = 22;
pub const OPT_DEFAULT_CURSOR_BLINK: c_int = 23;
pub const OPT_RENDER_HOLD: c_int = 41;

// GhosttyTerminalCursorStyle.
pub const TERMINAL_CURSOR_BAR: c_int = 0;
pub const TERMINAL_CURSOR_BLOCK: c_int = 1;
pub const TERMINAL_CURSOR_UNDERLINE: c_int = 2;
pub const TERMINAL_CURSOR_BLOCK_HOLLOW: c_int = 3;

// GhosttyTerminalData.
pub const DATA_SCROLLBAR: c_int = 9;
pub const DATA_MOUSE_TRACKING: c_int = 11;
#[cfg(test)]
pub const DATA_SELECTION: c_int = 31;
pub const DATA_VIEWPORT_ACTIVE: c_int = 32;

// GhosttyPointTag.
pub const POINT_TAG_VIEWPORT: c_int = 1;

// Modes (modes.h), as `mode` packs them.
pub const MODE_CURSOR_KEYS: GhosttyMode = mode(1, false);
pub const MODE_ALT_SCROLL: GhosttyMode = mode(1007, false);
pub const MODE_FOCUS_EVENT: GhosttyMode = mode(1004, false);
pub const MODE_BRACKETED_PASTE: GhosttyMode = mode(2004, false);
pub const MODE_SYNC_OUTPUT: GhosttyMode = mode(2026, false);
pub const MODE_COLOR_SCHEME_REPORT: GhosttyMode = mode(2031, false);

unsafe extern "C" {
    pub fn ghostty_grid_ref_hyperlink_uri(
        grid_ref: *const GhosttyGridRef,
        buf: *mut u8,
        buf_len: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub fn ghostty_unicode_codepoint_width(cp: u32) -> u8;
}

/// The declarations above must match the library that was linked: its
/// type manifest gives every struct's size and its fields' offsets, sizes
/// and types, and every enum's values. This fails when a submodule update
/// changes the C API.
#[cfg(test)]
pub(crate) mod abi;
