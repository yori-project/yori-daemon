//! The formatter: a terminal's rows written out as plain text or escape sequences.

use super::{GhosttyAllocator, GhosttyResult, GhosttySelection, GhosttyTerminal};
use std::ffi::c_int;
use std::marker::{PhantomData, PhantomPinned};

opaque!(FormatterImpl);
pub type GhosttyFormatter = *mut FormatterImpl;

/// `GhosttyFormatterFormat`.
pub const FORMAT_PLAIN: c_int = 0;
pub const FORMAT_VT: c_int = 1;

/// `GhosttyFormatterScreenExtra` (sized).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyFormatterScreenExtra {
    pub size: usize,
    pub cursor: bool,
    pub style: bool,
    pub hyperlink: bool,
    pub protection: bool,
    pub kitty_keyboard: bool,
    pub charsets: bool,
}

/// `GhosttyFormatterTerminalExtra` (sized).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyFormatterTerminalExtra {
    pub size: usize,
    pub palette: bool,
    pub modes: bool,
    pub scrolling_region: bool,
    pub tabstops: bool,
    pub pwd: bool,
    pub keyboard: bool,
    pub screen: GhosttyFormatterScreenExtra,
}

/// `GhosttyFormatterTerminalOptions` (sized).
#[repr(C)]
pub struct GhosttyFormatterTerminalOptions {
    pub size: usize,
    pub emit: c_int,
    pub unwrap: bool,
    pub trim: bool,
    pub extra: GhosttyFormatterTerminalExtra,
    pub selection: *const GhosttySelection,
}

unsafe extern "C" {
    pub fn ghostty_formatter_terminal_new(
        allocator: GhosttyAllocator,
        formatter: *mut GhosttyFormatter,
        terminal: GhosttyTerminal,
        options: GhosttyFormatterTerminalOptions,
    ) -> GhosttyResult;
    pub fn ghostty_formatter_format_alloc(
        formatter: GhosttyFormatter,
        allocator: GhosttyAllocator,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_formatter_free(formatter: GhosttyFormatter);
}
