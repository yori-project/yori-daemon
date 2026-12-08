//! Answers to programs' queries: what the terminal writes back, and the
//! facts it asks the screen for.

use super::{GhosttyResult, GhosttyString, GhosttyTerminal};
use std::ffi::{c_int, c_void};

// Answers to programs' queries (`reply.rs`).
/// `GhosttyTerminalWritePtyFn`.
pub type WritePtyFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, data: *const u8, len: usize);
/// `GhosttyTerminalSizeFn`.
pub type SizeFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, out: *mut GhosttySizeReportSize) -> bool;
/// `GhosttyTerminalColorSchemeFn`.
pub type ColorSchemeFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, out: *mut c_int) -> bool;
/// `GhosttyTerminalXtversionFn`.
pub type XtversionFn = unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void) -> GhosttyString;

/// `GhosttySizeReportSize`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GhosttySizeReportSize {
    pub rows: u16,
    pub columns: u16,
    pub cell_width: u32,
    pub cell_height: u32,
}

// GhosttyTerminalOption: answers.
pub const OPT_WRITE_PTY: c_int = 1;
pub const OPT_XTVERSION: c_int = 4;
pub const OPT_SIZE: c_int = 6;
pub const OPT_COLOR_SCHEME: c_int = 7;
pub const OPT_GLYPH_PROTOCOL: c_int = 24;
// GhosttyColorScheme.
pub const COLOR_SCHEME_LIGHT: c_int = 0;
pub const COLOR_SCHEME_DARK: c_int = 1;

unsafe extern "C" {
    pub fn ghostty_color_scheme_report_encode(
        scheme: c_int,
        buf: *mut std::ffi::c_char,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;
}
