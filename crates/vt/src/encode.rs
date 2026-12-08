//! Input for the program: keys, mouse, paste and focus, encoded by
//! libghostty-vt in the modes the pane's screen is in.
//!
//! The types are our own, not a toolkit's: the app maps its window
//! system's events to them (winit's physical key codes, modifiers with
//! their sides, text and unshifted key; D21),
//! so this crate never depends on a toolkit. The bytes go to the terminal
//! only while the app is driving it.
//!
//! ```
//! use yori_vt::{Key, KeyEncoder, KeyEvent, Mods, Screen};
//!
//! let mut screen = Screen::new(80, 24)?;
//! screen.feed(b"\x1b[?1h"); // the program asks for application cursor keys
//! let mut keys = KeyEncoder::new()?;
//! keys.set_modes_from(&screen);
//! assert_eq!(keys.encode(&KeyEvent::press(Key::ArrowUp))?, b"\x1bOA");
//! let ctrl_c = KeyEvent { mods: Mods::CTRL, text: "c", unshifted: Some('c'), ..KeyEvent::press(Key::C) };
//! assert_eq!(keys.encode(&ctrl_c)?, b"\x03");
//! # anyhow::Ok(())
//! ```

mod key;
mod key_encoder;
mod mods;
mod mouse;
mod mouse_encoder;

pub use key::{Key, KeyAction, KeyEvent};
pub use key_encoder::{KeyEncoder, KeyModes};
pub use mods::{Mods, OptionAsAlt, Side};
pub use mouse::{MouseAction, MouseButton, MouseEvent};
pub use mouse_encoder::{MouseEncoder, MouseFormat, MouseGeometry, MouseTracking};

use crate::Screen;
use crate::ffi;
use crate::raw::check;
use anyhow::Result;

/// Bytes from a library encoder, into a fresh buffer: `encode` writes
/// into `buf` of `cap` bytes and sets the length (or the length needed).
fn encode_with(
    mut encode: impl FnMut(*mut u8, usize, &mut usize) -> ffi::GhosttyResult,
    what: &str,
) -> Result<Vec<u8>> {
    let mut out = vec![0u8; 64];
    for _ in 0..2 {
        let mut len = 0;
        let result = encode(out.as_mut_ptr(), out.len(), &mut len);
        if result == ffi::OUT_OF_SPACE && len > out.len() {
            out.resize(len, 0);
            continue;
        }
        check(result, what)?;
        out.truncate(len.min(out.len()));
        return Ok(out);
    }
    anyhow::bail!("{what}: the library kept asking for more space")
}

/// Whether `text` is safe to paste without asking: no line breaks (each
/// would run a command) and no end of a bracketed paste. Conservative,
/// whatever mode the program is in.
pub fn paste_is_safe(text: &str) -> bool {
    // SAFETY: a valid slice, only read.
    unsafe { ffi::ghostty_paste_is_safe(text.as_ptr(), text.len()) }
}

/// `text` as a paste: unsafe control bytes (ESC, NUL, DEL and the like)
/// replaced with spaces, then wrapped in bracketed-paste markers if
/// `bracketed`, or with each line break (LF or CRLF) turned into one
/// carriage return if not.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // Unbracketed, each line break becomes one CR: a CRLF (Windows line
    // ends) would otherwise send two, an empty line between each.
    let mut data = if bracketed { text.as_bytes().to_vec() } else { text.replace("\r\n", "\n").into_bytes() };
    let result = encode_with(
        // SAFETY: `data` is ours, modified in place as the library says;
        // `buf` has `cap` bytes. A retry re-encodes the already-cleaned
        // bytes, which cleaning leaves as they are.
        |buf, cap, len| unsafe {
            ffi::ghostty_paste_encode(data.as_mut_ptr().cast(), data.len(), bracketed, buf, cap, len)
        },
        "encoding a paste",
    );
    // It only fails for want of space, which `encode_with` gives it.
    result.unwrap_or_default()
}

/// The focus report for gaining (`CSI I`) or losing (`CSI O`) focus.
pub fn encode_focus(gained: bool) -> Vec<u8> {
    let event = if gained { ffi::FOCUS_GAINED } else { ffi::FOCUS_LOST };
    // SAFETY: `buf` has `cap` bytes.
    encode_with(|buf, cap, len| unsafe { ffi::ghostty_focus_encode(event, buf.cast(), cap, len) }, "encoding focus")
        .unwrap_or_default()
}

impl Screen {
    /// `text` as a paste for this screen's program: bracketed if it asked
    /// for that (mode 2004), see [`encode_paste`]. For committed input-method
    /// text, send the text itself instead.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let bracketed = self.raw.as_ref().is_some_and(|raw| raw.mode(ffi::MODE_BRACKETED_PASTE));
        encode_paste(text, bracketed)
    }

    /// The focus report for this screen's program, if it asked for them
    /// (mode 1004).
    pub fn focus_report(&self, gained: bool) -> Option<Vec<u8>> {
        let wants = self.raw.as_ref().is_some_and(|raw| raw.mode(ffi::MODE_FOCUS_EVENT));
        wants.then(|| encode_focus(gained))
    }

    /// Whether the program asked for mouse reports (any tracking mode):
    /// then clicks and drags go to it, and Shift+drag still selects.
    pub fn mouse_tracking(&self) -> bool {
        self.raw.as_ref().and_then(|raw| raw.get_bool(ffi::DATA_MOUSE_TRACKING)).unwrap_or(false)
    }

    /// The wheel as alternate scroll (mode 1007): on the alternate screen,
    /// unless the program asked for mouse reports (then the wheel is
    /// reports) or turned the mode off (it's on by default), a turn of
    /// `rows` (up is negative) is that many cursor-up or cursor-down keys,
    /// at most `max`, in the program's cursor-key mode (DECCKM), so pagers
    /// and manual pages scroll. `None` when the wheel isn't the program's.
    pub fn alternate_scroll(&self, rows: isize, max: usize) -> Option<Vec<u8>> {
        let raw = self.raw.as_ref()?;
        if !self.alternate_screen() || !raw.mode(ffi::MODE_ALT_SCROLL) || self.mouse_tracking() {
            return None;
        }
        let key: &[u8] = match (rows < 0, raw.mode(ffi::MODE_CURSOR_KEYS)) {
            (true, false) => b"\x1b[A",
            (false, false) => b"\x1b[B",
            (true, true) => b"\x1bOA",
            (false, true) => b"\x1bOB",
        };
        Some(key.repeat(rows.unsigned_abs().min(max)))
    }
}
