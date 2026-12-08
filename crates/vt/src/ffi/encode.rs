//! The input encoders: keys, mouse, paste and focus, written as the program
//! expects them.

use super::{GhosttyAllocator, GhosttyResult, GhosttyTerminal};
use std::ffi::{c_int, c_void};
use std::marker::{PhantomData, PhantomPinned};

opaque!(KeyEncoderImpl);
opaque!(KeyEventImpl);
opaque!(MouseEncoderImpl);
opaque!(MouseEventImpl);

pub type GhosttyKeyEncoder = *mut KeyEncoderImpl;
pub type GhosttyKeyEvent = *mut KeyEventImpl;
pub type GhosttyMouseEncoder = *mut MouseEncoderImpl;
pub type GhosttyMouseEvent = *mut MouseEventImpl;

/// `GhosttyMods`: modifier bits (key/event.h).
pub type GhosttyMods = u16;

/// `GhosttyMouseEncoderSize` (sized).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyMouseEncoderSize {
    pub size: usize,
    pub screen_width: u32,
    pub screen_height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding_top: u32,
    pub padding_bottom: u32,
    pub padding_right: u32,
    pub padding_left: u32,
}

/// `GhosttyMousePosition`, in surface pixels.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyMousePosition {
    pub x: f32,
    pub y: f32,
}

// GhosttyKeyAction.
pub const KEY_ACTION_RELEASE: c_int = 0;
pub const KEY_ACTION_PRESS: c_int = 1;
pub const KEY_ACTION_REPEAT: c_int = 2;

// GhosttyMods bits (#defines in key/event.h, not in the manifest).
pub const MODS_SHIFT: GhosttyMods = 1 << 0;
pub const MODS_CTRL: GhosttyMods = 1 << 1;
pub const MODS_ALT: GhosttyMods = 1 << 2;
pub const MODS_SUPER: GhosttyMods = 1 << 3;
pub const MODS_CAPS_LOCK: GhosttyMods = 1 << 4;
pub const MODS_NUM_LOCK: GhosttyMods = 1 << 5;
pub const MODS_SHIFT_SIDE: GhosttyMods = 1 << 6;
pub const MODS_CTRL_SIDE: GhosttyMods = 1 << 7;
pub const MODS_ALT_SIDE: GhosttyMods = 1 << 8;
pub const MODS_SUPER_SIDE: GhosttyMods = 1 << 9;

// GhosttyOptionAsAlt.
pub const OPTION_AS_ALT_FALSE: c_int = 0;
pub const OPTION_AS_ALT_TRUE: c_int = 1;
pub const OPTION_AS_ALT_LEFT: c_int = 2;
pub const OPTION_AS_ALT_RIGHT: c_int = 3;

// GhosttyKeyEncoderOption.
pub const KEY_OPT_CURSOR_KEY_APPLICATION: c_int = 0;
pub const KEY_OPT_KEYPAD_KEY_APPLICATION: c_int = 1;
pub const KEY_OPT_IGNORE_KEYPAD_WITH_NUMLOCK: c_int = 2;
pub const KEY_OPT_ALT_ESC_PREFIX: c_int = 3;
pub const KEY_OPT_MODIFY_OTHER_KEYS_STATE_2: c_int = 4;
pub const KEY_OPT_KITTY_FLAGS: c_int = 5;
pub const KEY_OPT_MACOS_OPTION_AS_ALT: c_int = 6;
pub const KEY_OPT_BACKARROW_KEY_MODE: c_int = 7;

// GhosttyMouseAction.
pub const MOUSE_ACTION_PRESS: c_int = 0;
pub const MOUSE_ACTION_RELEASE: c_int = 1;
pub const MOUSE_ACTION_MOTION: c_int = 2;

// GhosttyMouseTrackingMode.
pub const MOUSE_TRACKING_NONE: c_int = 0;
pub const MOUSE_TRACKING_X10: c_int = 1;
pub const MOUSE_TRACKING_NORMAL: c_int = 2;
pub const MOUSE_TRACKING_BUTTON: c_int = 3;
pub const MOUSE_TRACKING_ANY: c_int = 4;

// GhosttyMouseFormat.
pub const MOUSE_FORMAT_X10: c_int = 0;
pub const MOUSE_FORMAT_UTF8: c_int = 1;
pub const MOUSE_FORMAT_SGR: c_int = 2;
pub const MOUSE_FORMAT_URXVT: c_int = 3;
pub const MOUSE_FORMAT_SGR_PIXELS: c_int = 4;

// GhosttyMouseEncoderOption.
pub const MOUSE_OPT_EVENT: c_int = 0;
pub const MOUSE_OPT_FORMAT: c_int = 1;
pub const MOUSE_OPT_SIZE: c_int = 2;
pub const MOUSE_OPT_ANY_BUTTON_PRESSED: c_int = 3;
pub const MOUSE_OPT_TRACK_LAST_CELL: c_int = 4;

// GhosttyFocusEvent.
pub const FOCUS_GAINED: c_int = 0;
pub const FOCUS_LOST: c_int = 1;

unsafe extern "C" {
    pub fn ghostty_key_encoder_new(allocator: GhosttyAllocator, out: *mut GhosttyKeyEncoder) -> GhosttyResult;
    pub fn ghostty_key_encoder_free(encoder: GhosttyKeyEncoder);
    pub fn ghostty_key_encoder_setopt(encoder: GhosttyKeyEncoder, option: c_int, value: *const c_void);
    pub fn ghostty_key_encoder_setopt_from_terminal(encoder: GhosttyKeyEncoder, terminal: GhosttyTerminal);
    pub fn ghostty_key_encoder_encode(
        encoder: GhosttyKeyEncoder,
        event: GhosttyKeyEvent,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_key_event_new(allocator: GhosttyAllocator, out: *mut GhosttyKeyEvent) -> GhosttyResult;
    pub fn ghostty_key_event_free(event: GhosttyKeyEvent);
    pub fn ghostty_key_event_set_action(event: GhosttyKeyEvent, action: c_int);
    pub fn ghostty_key_event_set_key(event: GhosttyKeyEvent, key: c_int);
    pub fn ghostty_key_event_set_mods(event: GhosttyKeyEvent, mods: GhosttyMods);
    pub fn ghostty_key_event_set_consumed_mods(event: GhosttyKeyEvent, mods: GhosttyMods);
    pub fn ghostty_key_event_set_composing(event: GhosttyKeyEvent, composing: bool);
    pub fn ghostty_key_event_set_utf8(event: GhosttyKeyEvent, utf8: *const u8, len: usize);
    pub fn ghostty_key_event_set_unshifted_codepoint(event: GhosttyKeyEvent, codepoint: u32);

    pub fn ghostty_mouse_encoder_new(allocator: GhosttyAllocator, out: *mut GhosttyMouseEncoder) -> GhosttyResult;
    pub fn ghostty_mouse_encoder_free(encoder: GhosttyMouseEncoder);
    pub fn ghostty_mouse_encoder_setopt(encoder: GhosttyMouseEncoder, option: c_int, value: *const c_void);
    pub fn ghostty_mouse_encoder_setopt_from_terminal(encoder: GhosttyMouseEncoder, terminal: GhosttyTerminal);
    pub fn ghostty_mouse_encoder_reset(encoder: GhosttyMouseEncoder);
    pub fn ghostty_mouse_encoder_encode(
        encoder: GhosttyMouseEncoder,
        event: GhosttyMouseEvent,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_event_new(allocator: GhosttyAllocator, out: *mut GhosttyMouseEvent) -> GhosttyResult;
    pub fn ghostty_mouse_event_free(event: GhosttyMouseEvent);
    pub fn ghostty_mouse_event_set_action(event: GhosttyMouseEvent, action: c_int);
    pub fn ghostty_mouse_event_set_button(event: GhosttyMouseEvent, button: c_int);
    pub fn ghostty_mouse_event_clear_button(event: GhosttyMouseEvent);
    pub fn ghostty_mouse_event_set_mods(event: GhosttyMouseEvent, mods: GhosttyMods);
    pub fn ghostty_mouse_event_set_position(event: GhosttyMouseEvent, position: GhosttyMousePosition);

    pub fn ghostty_paste_is_safe(data: *const u8, len: usize) -> bool;
    pub fn ghostty_paste_encode(
        data: *mut u8,
        data_len: usize,
        bracketed: bool,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;

    pub fn ghostty_focus_encode(event: c_int, buf: *mut u8, buf_len: usize, out_written: *mut usize) -> GhosttyResult;
}
