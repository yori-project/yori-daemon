//! Programs' notifications (`OSC 9`, `OSC 777`).

use super::{GhosttyString, GhosttyTerminal};
use std::ffi::{c_int, c_void};

// Programs' notifications (`OSC 9`, `OSC 777`; `notify.rs`).
pub const OPT_DESKTOP_NOTIFICATION: c_int = 29;

/// `GhosttyTerminalDesktopNotification`: one request, borrowed for the callback.
#[repr(C)]
pub struct GhosttyTerminalDesktopNotification {
    pub size: usize,
    pub title: GhosttyString,
    pub body: GhosttyString,
}

/// `GhosttyTerminalDesktopNotificationFn`.
pub type DesktopNotificationFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const GhosttyTerminalDesktopNotification,
);
