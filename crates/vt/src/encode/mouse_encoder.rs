//! Turning mouse events into the reports a program asked for, in the
//! tracking mode and format its screen is in.

use super::encode_with;
use super::mouse::{MouseAction, MouseEvent};
use crate::Screen;
use crate::ffi;
use crate::raw::check;
use anyhow::{Context as _, Result};
use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

/// A pane's size in pixels, so the encoder can turn a pointer position
/// into a cell (or report pixels, in SGR-pixels mode). A zero cell size
/// is taken as 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MouseGeometry {
    /// The whole pane's width, padding included.
    pub width: u32,
    /// The whole pane's height, padding included.
    pub height: u32,
    /// One cell's width.
    pub cell_width: u32,
    /// One cell's height.
    pub cell_height: u32,
    /// Space above the cells.
    pub padding_top: u32,
    /// Space below the cells.
    pub padding_bottom: u32,
    /// Space left of the cells.
    pub padding_left: u32,
    /// Space right of the cells.
    pub padding_right: u32,
}

/// Which mouse events a program asked for (modes 9, 1000, 1002, 1003).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseTracking {
    /// None: the mouse is the app's (scrolling, selecting).
    #[default]
    Off,
    /// Presses only (mode 9).
    X10,
    /// Presses and releases (mode 1000).
    Normal,
    /// And motion while a button is held (mode 1002).
    Button,
    /// And all motion (mode 1003).
    Any,
}

/// How mouse reports are written (modes 1005, 1006, 1015, 1016).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseFormat {
    /// Bytes of 32 plus the value (the default).
    #[default]
    X10,
    /// The same, UTF-8 encoded (mode 1005).
    Utf8,
    /// `CSI < b;x;y M` (mode 1006).
    Sgr,
    /// `CSI b;x;y M` (mode 1015).
    Urxvt,
    /// SGR with pixels instead of cells (mode 1016).
    SgrPixels,
}

/// Turns [`MouseEvent`]s into the reports a program asked for, in the
/// tracking mode and format its screen is in; nothing when it asked for
/// none.
///
/// `Send` but not `Sync`. Nothing here panics on any event.
pub struct MouseEncoder {
    encoder: NonNull<ffi::MouseEncoderImpl>,
    event: NonNull<ffi::MouseEventImpl>,
}

// SAFETY: as for `KeyEncoder`.
unsafe impl Send for MouseEncoder {}

impl MouseEncoder {
    /// An encoder that reports nothing until its modes are set, for a
    /// pane of one 1×1-pixel cell until [`MouseEncoder::set_geometry`].
    pub fn new() -> Result<Self> {
        let mut encoder = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        check(unsafe { ffi::ghostty_mouse_encoder_new(ptr::null(), &mut encoder) }, "creating a mouse encoder")?;
        let encoder = NonNull::new(encoder).context("libghostty-vt returned no mouse encoder")?;
        let mut event = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        let made = check(unsafe { ffi::ghostty_mouse_event_new(ptr::null(), &mut event) }, "creating a mouse event")
            .and_then(|()| NonNull::new(event).context("libghostty-vt returned no mouse event"));
        let event = match made {
            Ok(event) => event,
            Err(e) => {
                // SAFETY: created above, freed once.
                unsafe { ffi::ghostty_mouse_encoder_free(encoder.as_ptr()) };
                return Err(e);
            }
        };
        let mut this = MouseEncoder { encoder, event };
        this.set_geometry(MouseGeometry { width: 1, height: 1, cell_width: 1, cell_height: 1, ..Default::default() });
        Ok(this)
    }

    fn setopt(&mut self, option: c_int, value: *const c_void) {
        // SAFETY: our live encoder; callers pass the option's value type,
        // alive for the call.
        unsafe { ffi::ghostty_mouse_encoder_setopt(self.encoder.as_ptr(), option, value) }
    }

    /// Set the tracking mode and format from the pane's screen. An
    /// unusable screen leaves them as they were.
    pub fn set_modes_from(&mut self, screen: &Screen) {
        let Some(raw) = screen.raw.as_ref() else { return };
        // SAFETY: both handles live; the encoder only reads the terminal.
        unsafe { ffi::ghostty_mouse_encoder_setopt_from_terminal(self.encoder.as_ptr(), raw.ptr()) };
    }

    /// Set the tracking mode by hand (tests).
    pub fn set_tracking(&mut self, tracking: MouseTracking) {
        let value: c_int = match tracking {
            MouseTracking::Off => ffi::MOUSE_TRACKING_NONE,
            MouseTracking::X10 => ffi::MOUSE_TRACKING_X10,
            MouseTracking::Normal => ffi::MOUSE_TRACKING_NORMAL,
            MouseTracking::Button => ffi::MOUSE_TRACKING_BUTTON,
            MouseTracking::Any => ffi::MOUSE_TRACKING_ANY,
        };
        self.setopt(ffi::MOUSE_OPT_EVENT, (&raw const value).cast());
    }

    /// Set the format by hand (tests).
    pub fn set_format(&mut self, format: MouseFormat) {
        let value: c_int = match format {
            MouseFormat::X10 => ffi::MOUSE_FORMAT_X10,
            MouseFormat::Utf8 => ffi::MOUSE_FORMAT_UTF8,
            MouseFormat::Sgr => ffi::MOUSE_FORMAT_SGR,
            MouseFormat::Urxvt => ffi::MOUSE_FORMAT_URXVT,
            MouseFormat::SgrPixels => ffi::MOUSE_FORMAT_SGR_PIXELS,
        };
        self.setopt(ffi::MOUSE_OPT_FORMAT, (&raw const value).cast());
    }

    /// The pane's size in pixels; set it on every resize.
    pub fn set_geometry(&mut self, g: MouseGeometry) {
        let size = ffi::GhosttyMouseEncoderSize {
            size: size_of::<ffi::GhosttyMouseEncoderSize>(),
            screen_width: g.width,
            screen_height: g.height,
            cell_width: g.cell_width.max(1),
            cell_height: g.cell_height.max(1),
            padding_top: g.padding_top,
            padding_bottom: g.padding_bottom,
            padding_right: g.padding_right,
            padding_left: g.padding_left,
        };
        self.setopt(ffi::MOUSE_OPT_SIZE, (&raw const size).cast());
    }

    /// Whether a button is held, for motion reports in button-event mode.
    pub fn set_any_button_pressed(&mut self, pressed: bool) {
        self.setopt(ffi::MOUSE_OPT_ANY_BUTTON_PRESSED, (&raw const pressed).cast());
    }

    /// Report motion only when it reaches another cell (on by default in
    /// the library's cell formats).
    pub fn set_track_last_cell(&mut self, on: bool) {
        self.setopt(ffi::MOUSE_OPT_TRACK_LAST_CELL, (&raw const on).cast());
    }

    /// Forget the last cell motion was reported in.
    pub fn reset(&mut self) {
        // SAFETY: our live encoder.
        unsafe { ffi::ghostty_mouse_encoder_reset(self.encoder.as_ptr()) }
    }

    /// The report for `event`; empty when the program asked for none.
    pub fn encode(&mut self, event: &MouseEvent) -> Result<Vec<u8>> {
        let e = self.event.as_ptr();
        let action = match event.action {
            MouseAction::Press => ffi::MOUSE_ACTION_PRESS,
            MouseAction::Release => ffi::MOUSE_ACTION_RELEASE,
            MouseAction::Motion => ffi::MOUSE_ACTION_MOTION,
        };
        let finite = |v: f32| if v.is_finite() { v.clamp(-1e7, 1e7) } else { 0.0 };
        let position = ffi::GhosttyMousePosition { x: finite(event.x), y: finite(event.y) };
        // SAFETY: our live event; the button is a value of the C enum (ours
        // has exactly its values, 1 to 11).
        unsafe {
            ffi::ghostty_mouse_event_set_action(e, action);
            match event.button {
                Some(button) => ffi::ghostty_mouse_event_set_button(e, button as c_int),
                None => ffi::ghostty_mouse_event_clear_button(e),
            }
            ffi::ghostty_mouse_event_set_mods(e, event.mods.bits());
            ffi::ghostty_mouse_event_set_position(e, position);
        }
        let encoder = self.encoder.as_ptr();
        encode_with(
            // SAFETY: our live encoder and event; `buf` has `cap` bytes.
            |buf, cap, len| unsafe { ffi::ghostty_mouse_encoder_encode(encoder, e, buf, cap, len) },
            "encoding a mouse event",
        )
    }
}

impl Drop for MouseEncoder {
    fn drop(&mut self) {
        // SAFETY: ours, freed once.
        unsafe {
            ffi::ghostty_mouse_event_free(self.event.as_ptr());
            ffi::ghostty_mouse_encoder_free(self.encoder.as_ptr());
        }
    }
}
