//! Programs' clipboard writes (OSC 52, and the other protocols
//! libghostty-vt reads them from), for the app: allowed
//! unless the `clipboard_writes` setting is off, and reads never. A screen
//! answers no read at all, whatever the setting: only a
//! [`Screen::counting_clipboard_reads`] screen installs a read callback,
//! and it only counts.
//!
//! Only plain text for the standard clipboard becomes an
//! [`Event::ClipboardWrite`]; other destinations and types are refused as
//! unsupported, and anything over [`MAX_CLIPBOARD_WRITE`] is dropped.

use crate::raw::Raw;
use crate::{Event, Screen, ffi, sink};
use anyhow::Result;
use std::ffi::c_void;

/// The most text one clipboard write may carry.
pub const MAX_CLIPBOARD_WRITE: usize = 1 << 20;

pub(crate) fn configure(raw: &Raw) -> Result<()> {
    let callback: ffi::ClipboardWriteFn = on_clipboard_write;
    raw.set_ptr(ffi::OPT_CLIPBOARD_WRITE, callback as *const c_void, "registering clipboard writes")
}

impl Screen {
    /// Whether programs may write the clipboard: each write then becomes
    /// an [`Event::ClipboardWrite`]. Off for a new screen, so the daemon's
    /// screens never pass writes on.
    pub fn set_clipboard_writes(&mut self, allowed: bool) {
        // SAFETY: the sink is ours and alive until drop; `&mut self` means
        // no library call (and so no callback) is running.
        unsafe { &mut *self.sink.as_ptr() }.clipboard_writes = allowed;
    }
}

/// Borrowed bytes as a slice.
///
/// # Safety
/// `s` points at `s.len` bytes (or is NULL) that outlive the slice.
unsafe fn bytes<'a>(s: &ffi::GhosttyString) -> &'a [u8] {
    if s.ptr.is_null() {
        return &[];
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts(s.ptr, s.len) }
}

/// The text of a write: its first plain-text representation, for the
/// standard clipboard only.
///
/// # Safety
/// `write` is the library's live request (valid for this callback).
unsafe fn plain_text(write: &ffi::GhosttyClipboardWrite) -> Option<Vec<u8>> {
    if write.location != ffi::CLIPBOARD_LOCATION_STANDARD || write.contents.is_null() {
        return None;
    }
    // SAFETY: the library passes `contents_len` contents, borrowed for the call.
    let contents = unsafe { std::slice::from_raw_parts(write.contents, write.contents_len) };
    contents.iter().find_map(|c| {
        // SAFETY: borrowed strings of the given lengths, for the call.
        let (mime, data) = unsafe { (bytes(&c.mime), bytes(&c.data)) };
        let plain = mime == b"text/plain" || mime.starts_with(b"text/plain;");
        plain.then(|| data.to_vec())
    })
}

unsafe extern "C" fn on_clipboard_write(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    write: *const ffi::GhosttyClipboardWrite,
) {
    // SAFETY: called by the library with the userdata we registered.
    let sink = unsafe { sink(userdata) };
    // SAFETY: the library's request, valid for this callback.
    let Some(write) = (unsafe { write.as_ref() }) else { return };
    let result = if !sink.clipboard_writes {
        ffi::CLIPBOARD_WRITE_DENIED
    } else {
        // SAFETY: as above.
        match unsafe { plain_text(write) } {
            Some(text) if text.len() <= MAX_CLIPBOARD_WRITE => {
                sink.push(Event::ClipboardWrite(String::from_utf8_lossy(&text).into_owned()));
                ffi::CLIPBOARD_WRITE_SUCCESS
            }
            _ => ffi::CLIPBOARD_WRITE_UNSUPPORTED,
        }
    };
    let reply =
        ffi::GhosttyClipboardWriteReply { size: size_of::<ffi::GhosttyClipboardWriteReply>(), result, remember: false };
    if let Some(answer) = write.reply {
        // SAFETY: the library's own reply function, called with its request
        // during the callback, as terminal.h asks.
        unsafe { answer(write, &reply) };
    }
}
