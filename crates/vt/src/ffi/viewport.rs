//! The viewport: a terminal's view scrolled through its scrollback.

use super::GhosttyTerminal;
use std::ffi::c_int;

/// `GhosttyTerminalScrollbar`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GhosttyTerminalScrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

/// `GhosttyTerminalScrollViewportValue`.
#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyTerminalScrollViewportValue {
    pub delta: isize,
    pub row: usize,
    pub delta_prompt: isize,
    pub _padding: [u64; 2],
}

/// `GhosttyTerminalScrollViewport`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyTerminalScrollViewport {
    pub tag: c_int,
    pub value: GhosttyTerminalScrollViewportValue,
}

/// `GhosttyTerminalScrollViewportTag`.
pub const SCROLL_VIEWPORT_TOP: c_int = 0;
pub const SCROLL_VIEWPORT_BOTTOM: c_int = 1;
pub const SCROLL_VIEWPORT_DELTA: c_int = 2;
pub const SCROLL_VIEWPORT_DELTA_PROMPT: c_int = 4;

unsafe extern "C" {
    pub fn ghostty_terminal_scroll_viewport(terminal: GhosttyTerminal, behavior: GhosttyTerminalScrollViewport);
}
