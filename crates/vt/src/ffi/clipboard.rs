//! Clipboard writes: a program's request, and the reply to it.

use super::{GhosttyString, GhosttyTerminal};
use std::ffi::{c_int, c_void};

/// `GhosttyClipboardContent`: one MIME representation of a clipboard write.
#[repr(C)]
pub struct GhosttyClipboardContent {
    pub mime: GhosttyString,
    pub data: GhosttyString,
}

/// `GhosttyClipboardWriteReply`.
#[repr(C)]
pub struct GhosttyClipboardWriteReply {
    pub size: usize,
    pub result: c_int,
    pub remember: bool,
}

/// `GhosttyClipboardWriteReplyFn`.
pub type ClipboardWriteReplyFn =
    unsafe extern "C" fn(write: *const GhosttyClipboardWrite, reply: *const GhosttyClipboardWriteReply);

/// `GhosttyClipboardWrite`: a program's request to write the clipboard,
/// borrowed for the callback only.
#[repr(C)]
pub struct GhosttyClipboardWrite {
    pub size: usize,
    pub location: c_int,
    pub contents: *const GhosttyClipboardContent,
    pub contents_len: usize,
    pub name: GhosttyString,
    pub granted: bool,
    pub can_remember: bool,
    pub ctx: *const c_void,
    pub reply: Option<ClipboardWriteReplyFn>,
}

/// `GhosttyTerminalClipboardWriteFn`.
pub type ClipboardWriteFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, write: *const GhosttyClipboardWrite);

// GhosttyTerminalOption: clipboard writes.
pub const OPT_CLIPBOARD_WRITE: c_int = 26;
// GhosttyClipboardLocation.
pub const CLIPBOARD_LOCATION_STANDARD: c_int = 0;
// GhosttyClipboardWriteResult.
pub const CLIPBOARD_WRITE_SUCCESS: c_int = 0;
pub const CLIPBOARD_WRITE_DENIED: c_int = 1;
pub const CLIPBOARD_WRITE_UNSUPPORTED: c_int = 2;
