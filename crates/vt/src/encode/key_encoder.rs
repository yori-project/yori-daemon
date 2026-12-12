//! Turning key events into what the program reads, in the keyboard modes
//! its screen is in.

use super::encode_with;
use super::key::{Key, KeyAction, KeyEvent};
use super::mods::{Mods, OptionAsAlt, Side};
use crate::Screen;
use crate::ffi;
use crate::raw::check;
use anyhow::{Context as _, Result};
use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

/// The keyboard modes a program sets, which change what keys send. The
/// app sets them from the pane's screen ([`KeyEncoder::set_modes_from`]);
/// set by hand only in tests. The default is a fresh screen's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyModes {
    /// DECCKM (mode 1): arrows send `ESC O A`, not `ESC [ A`.
    pub cursor_keys_application: bool,
    /// DECKPAM / mode 66: the keypad sends its own sequences.
    pub keypad_application: bool,
    /// Mode 1035: the keypad types its digits even in application mode
    /// (libghostty-vt's reading of it: whatever the lock, since a keypad
    /// key with Num Lock off is given as its other key, `NumpadEnd` and
    /// the like).
    pub ignore_keypad_with_num_lock: bool,
    /// Mode 1036: Alt sends ESC before the key.
    pub alt_esc_prefix: bool,
    /// modifyOtherKeys level 2 (`CSI > 4 ; 2 m`).
    pub modify_other_keys_2: bool,
    /// The progressive keyboard protocol's flags (`CSI = flags u`): 1
    /// disambiguate, 2 report releases, 4 alternate keys, 8 every key as
    /// an escape code, 16 associated text. 0: the protocol is off.
    pub progressive_flags: u8,
    /// DECBKM (mode 67): Backspace sends BS instead of DEL.
    pub backarrow_sends_bs: bool,
}

impl Default for KeyModes {
    /// A fresh screen's modes: 1035 and 1036 on, the rest off.
    fn default() -> Self {
        KeyModes {
            cursor_keys_application: false,
            keypad_application: false,
            ignore_keypad_with_num_lock: true,
            alt_esc_prefix: true,
            modify_other_keys_2: false,
            progressive_flags: 0,
            backarrow_sends_bs: false,
        }
    }
}

/// Turns [`KeyEvent`]s into what the program expects to read, in the
/// modes its screen is in: legacy sequences, application cursor and keypad
/// keys, the progressive keyboard protocol, Option as Alt per side, and
/// the backspace mode.
///
/// **Traditional bytes unless asked**:
/// unless the program turned on the progressive protocol or
/// modifyOtherKeys 2, a few keys libghostty-vt would write as escape codes
/// get what classic terminals send: Ctrl+[ is ESC, Ctrl+I TAB, Ctrl+M CR,
/// Ctrl+Shift+letter that letter's control byte, Ctrl+@ (Ctrl+Shift+2 on
/// a US layout) NUL, Ctrl+Enter and Shift+Enter CR, and Ctrl+Tab TAB.
/// With Alt held too, or ⌘, the library's encoding stands. On macOS,
/// Option+Left, Option+Right and Option+Delete send `ESC b`, `ESC f` and
/// `ESC d` so shells jump and delete by word out of the box (as
/// Option+Backspace already sends `ESC DEL`); when a program turns on the
/// progressive protocol or modifyOtherKeys 2, it gets the protocol's
/// sequences instead.
///
/// And Ctrl with a key that typed one non-ASCII character (Ctrl+ä, or
/// Ctrl+ü on a German layout's `[` key) sends that character as typed,
/// as classic terminals do, where the
/// library would write an escape code (`CSI 228;5u`) or the control byte
/// of the key's place on a US keyboard (Ctrl+ü would be ESC). On a letter
/// key it stays that letter's control byte: Ctrl+с on a Russian layout is
/// Ctrl+C, as every terminal sends it.
///
/// **The lock keys** ([`Mods::caps_lock`], [`Mods::num_lock`]) are the
/// progressive protocol's lock bits, as its specification says: set on
/// every key that isn't text from the first flag on (Num Lock on, Up is
/// `CSI 1;129A` and Escape `CSI 27;129u` under flag 1, as libghostty-vt
/// writes them), and on text keys too only with flag 8 (every key as an
/// escape code). A program that asks for the protocol masks them; legacy
/// keys never carry them.
///
/// The keypad follows mode 1035 and the key given: with 1035 on (the
/// default) it types its digits whether or not the program asked for
/// application keypad keys (DECKPAM), so with Num Lock on a digit is a
/// digit; with Num Lock off the window system reports its other keys,
/// and the app gives them as [`Key::NumpadEnd`] and the like, which send
/// End and the rest. A program that turns 1035 off gets application
/// keypad sequences in DECKPAM for the digits and signs (`ESC O q`),
/// Num Lock or not; the keypad's other keys still send what End and the
/// rest send, in the cursor-key mode (`CSI F`, `ESC O F` under DECCKM).
///
/// `Send` but not `Sync`. Nothing here panics on any event.
pub struct KeyEncoder {
    encoder: NonNull<ffi::KeyEncoderImpl>,
    event: NonNull<ffi::KeyEventImpl>,
    option_as_alt: OptionAsAlt,
    /// Neither the progressive protocol nor modifyOtherKeys 2 is on.
    traditional: bool,
}

// SAFETY: the encoder and event have no thread affinity; `!Sync` (from
// the pointers) and `&mut self` serialize every call on them.
unsafe impl Send for KeyEncoder {}

impl KeyEncoder {
    /// An encoder in the modes of a fresh screen, with Option not Alt.
    pub fn new() -> Result<Self> {
        let mut encoder = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        check(unsafe { ffi::ghostty_key_encoder_new(ptr::null(), &mut encoder) }, "creating a key encoder")?;
        let encoder = NonNull::new(encoder).context("libghostty-vt returned no key encoder")?;
        let mut event = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        let made = check(unsafe { ffi::ghostty_key_event_new(ptr::null(), &mut event) }, "creating a key event")
            .and_then(|()| NonNull::new(event).context("libghostty-vt returned no key event"));
        match made {
            Ok(event) => {
                let mut this = KeyEncoder { encoder, event, option_as_alt: OptionAsAlt::Off, traditional: true };
                // The library's own defaults aren't a fresh screen's (Alt
                // would send no ESC).
                this.set_modes(KeyModes::default());
                Ok(this)
            }
            Err(e) => {
                // SAFETY: created above, freed once.
                unsafe { ffi::ghostty_key_encoder_free(encoder.as_ptr()) };
                Err(e)
            }
        }
    }

    /// Set every keyboard mode from the pane's screen, which holds the
    /// modes its program set. Call it before encoding, whenever the
    /// screen has had output since. An unusable screen leaves them as
    /// they were.
    pub fn set_modes_from(&mut self, screen: &Screen) {
        let Some(raw) = screen.raw.as_ref() else { return };
        // SAFETY: both handles live; the encoder only reads the terminal.
        unsafe { ffi::ghostty_key_encoder_setopt_from_terminal(self.encoder.as_ptr(), raw.ptr()) };
        // The library resets it: a screen can't know it.
        self.set_option_as_alt(self.option_as_alt);
        // The C API can't say whether modifyOtherKeys 2 is on, but the
        // encoder now knows: only with it (or the protocol) does Ctrl+A
        // stop being ^A.
        let progressive = raw.kitty_keyboard_flags().unwrap_or(0) != 0;
        let probe = KeyEvent { mods: Mods::CTRL, text: "a", unshifted: Some('a'), ..KeyEvent::press(Key::A) };
        self.traditional = !progressive && self.library_encode(&probe).is_ok_and(|b| b == b"\x01");
    }

    /// Set the keyboard modes by hand.
    pub fn set_modes(&mut self, modes: KeyModes) {
        self.traditional = modes.progressive_flags == 0 && !modes.modify_other_keys_2;
        let flags = [
            (ffi::KEY_OPT_CURSOR_KEY_APPLICATION, modes.cursor_keys_application),
            (ffi::KEY_OPT_KEYPAD_KEY_APPLICATION, modes.keypad_application),
            (ffi::KEY_OPT_IGNORE_KEYPAD_WITH_NUMLOCK, modes.ignore_keypad_with_num_lock),
            (ffi::KEY_OPT_ALT_ESC_PREFIX, modes.alt_esc_prefix),
            (ffi::KEY_OPT_MODIFY_OTHER_KEYS_STATE_2, modes.modify_other_keys_2),
            (ffi::KEY_OPT_BACKARROW_KEY_MODE, modes.backarrow_sends_bs),
        ];
        for (option, value) in flags {
            self.setopt(option, (&raw const value).cast());
        }
        self.setopt(ffi::KEY_OPT_KITTY_FLAGS, (&raw const modes.progressive_flags).cast());
    }

    /// Whether Option is Alt, from the `option_as_alt` setting (the Mac's
    /// only; [`KeyEncoder::set_modes_from`] keeps it).
    pub fn set_option_as_alt(&mut self, option_as_alt: OptionAsAlt) {
        self.option_as_alt = option_as_alt;
        let value: c_int = match option_as_alt {
            OptionAsAlt::Off => ffi::OPTION_AS_ALT_FALSE,
            OptionAsAlt::Left => ffi::OPTION_AS_ALT_LEFT,
            OptionAsAlt::Right => ffi::OPTION_AS_ALT_RIGHT,
            OptionAsAlt::Both => ffi::OPTION_AS_ALT_TRUE,
        };
        self.setopt(ffi::KEY_OPT_MACOS_OPTION_AS_ALT, (&raw const value).cast());
    }

    fn setopt(&mut self, option: c_int, value: *const c_void) {
        // SAFETY: our live encoder; callers pass the option's value type
        // (bool, uint8_t flags or a C int enum), alive for the call.
        unsafe { ffi::ghostty_key_encoder_setopt(self.encoder.as_ptr(), option, value) }
    }

    /// The bytes for `event`; empty when it sends nothing (a modifier
    /// alone, a release outside the progressive protocol, a key during a
    /// composition).
    pub fn encode(&mut self, event: &KeyEvent) -> Result<Vec<u8>> {
        if self.traditional {
            if let Some(byte) = traditional_byte(event) {
                return Ok(vec![byte]);
            }
            if cfg!(target_os = "macos")
                && let Some(seq) = macos_option_word_sequence(event)
            {
                return Ok(seq.to_vec());
            }
            if let Some(typed) = ctrl_typed_character(event) {
                return Ok(typed.as_bytes().to_vec());
            }
        }
        self.library_encode(event)
    }

    /// The modifiers `event`'s text used up, for libghostty-vt, which
    /// leaves a used-up modifier out of the sequence. On the Mac, an
    /// Option that is Alt is never used up, even when the event says the
    /// layout turned it into a character (Option+B's `∫`): the key is then
    /// ESC and the key's own character.
    fn consumed(&self, event: &KeyEvent) -> Mods {
        let mut consumed = event.consumed;
        let option_is_alt = |side| match self.option_as_alt {
            OptionAsAlt::Off => false,
            OptionAsAlt::Left => side == Side::Left,
            OptionAsAlt::Right => side == Side::Right,
            OptionAsAlt::Both => true,
        };
        if cfg!(target_os = "macos") && event.mods.alt.is_some_and(option_is_alt) {
            consumed.alt = None;
        }
        consumed
    }

    /// The bytes libghostty-vt gives `event`.
    fn library_encode(&mut self, event: &KeyEvent) -> Result<Vec<u8>> {
        let e = self.event.as_ptr();
        let action = match event.action {
            KeyAction::Press => ffi::KEY_ACTION_PRESS,
            KeyAction::Repeat => ffi::KEY_ACTION_REPEAT,
            KeyAction::Release => ffi::KEY_ACTION_RELEASE,
        };
        let text = usable_text(event.text);
        // SAFETY: our live event. The key is a value of the C enum (ours
        // has exactly its values); the text pointer is only read during
        // `encode` below, while `event` (and so `text`) is borrowed.
        unsafe {
            ffi::ghostty_key_event_set_action(e, action);
            ffi::ghostty_key_event_set_key(e, event.key as c_int);
            ffi::ghostty_key_event_set_mods(e, event.mods.bits());
            ffi::ghostty_key_event_set_consumed_mods(e, self.consumed(event).bits());
            ffi::ghostty_key_event_set_composing(e, event.composing);
            match text {
                Some(t) => ffi::ghostty_key_event_set_utf8(e, t.as_ptr(), t.len()),
                None => ffi::ghostty_key_event_set_utf8(e, ptr::null(), 0),
            }
            ffi::ghostty_key_event_set_unshifted_codepoint(e, event.unshifted.map_or(0, u32::from));
        }
        let encoder = self.encoder.as_ptr();
        let bytes = encode_with(
            // SAFETY: our live encoder and event; `buf` has `cap` bytes.
            |buf, cap, len| unsafe { ffi::ghostty_key_encoder_encode(encoder, e, buf, cap, len) },
            "encoding a key",
        );
        // Don't keep a pointer to the caller's text.
        // SAFETY: our live event.
        unsafe { ffi::ghostty_key_event_set_utf8(e, ptr::null(), 0) };
        bytes
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        // SAFETY: ours, freed once.
        unsafe {
            ffi::ghostty_key_event_free(self.event.as_ptr());
            ffi::ghostty_key_encoder_free(self.encoder.as_ptr());
        }
    }
}

/// The byte a classic terminal sends for `event`, for the keys where
/// libghostty-vt sends an escape code instead outside the progressive
/// protocol (see [`KeyEncoder`]); `None` for every other key.
fn traditional_byte(event: &KeyEvent) -> Option<u8> {
    if event.composing || event.action == KeyAction::Release {
        return None;
    }
    let (shift, ctrl, alt, super_) = event.mods.held();
    if alt || super_ {
        return None;
    }
    if let Some(byte) = enter_or_tab_byte(event.key, shift, ctrl) {
        return Some(byte);
    }
    if !ctrl {
        return None;
    }
    control_byte(typed_ascii(event)?, shift)
}

/// What a classic terminal sends for Enter with Ctrl or Shift (CR) and for
/// Ctrl+Tab (TAB), with no Alt or ⌘; `None` for any other key.
fn enter_or_tab_byte(key: Key, shift: bool, ctrl: bool) -> Option<u8> {
    match key {
        Key::Enter | Key::NumpadEnter if ctrl || shift => Some(b'\r'),
        Key::Tab if ctrl && !shift => Some(b'\t'),
        _ => None,
    }
}

/// The ASCII character `event`'s key types: its text if one ASCII
/// character, else the unshifted character, else the letter on the
/// physical key.
fn typed_ascii(event: &KeyEvent) -> Option<char> {
    let ascii = |s: &str| {
        let mut chars = s.chars();
        chars.next().filter(|c| c.is_ascii() && chars.next().is_none())
    };
    let letter =
        (event.key as i32 - Key::A as i32).try_into().ok().filter(|n: &u8| *n < 26).map(|n| char::from(b'a' + n));
    ascii(event.text).or(event.unshifted.filter(char::is_ascii)).or(letter)
}

/// The byte a classic terminal sends for Ctrl (and `shift`) with a key
/// that types `c`, where libghostty-vt sends an escape code instead.
fn control_byte(c: char, shift: bool) -> Option<u8> {
    match c {
        // Ctrl+I and Ctrl+M are TAB and CR; Ctrl+Shift+letter the same as
        // Ctrl+letter (the library sends both as escape codes).
        'i' | 'm' | 'I' | 'M' => Some(c.to_ascii_lowercase() as u8 & 0x1f),
        'a'..='z' | 'A'..='Z' if shift => Some(c.to_ascii_lowercase() as u8 & 0x1f),
        '[' if !shift => Some(0x1b),
        '@' => Some(0),
        _ => None,
    }
}

/// Ctrl (without Alt or ⌘) with a key that typed one non-ASCII character,
/// not on a letter key: that character as typed, outside the protocol
/// (see [`KeyEncoder`]); `None` for every other key.
fn ctrl_typed_character<'a>(event: &KeyEvent<'a>) -> Option<&'a str> {
    if event.composing || event.action == KeyAction::Release {
        return None;
    }
    let (_, ctrl, alt, super_) = event.mods.held();
    if !ctrl || alt || super_ {
        return None;
    }
    let mut chars = event.text.chars();
    let c = chars.next()?;
    let letter_key = (Key::A as i32..=Key::Z as i32).contains(&(event.key as i32));
    (chars.next().is_none() && !c.is_ascii() && !c.is_control() && !letter_key).then_some(event.text)
}

/// The macOS word-editing sequence for `event` outside the progressive
/// protocol: Option+Left/Right jump by word (`ESC b` / `ESC f`) and
/// Option+Delete deletes the next word (`ESC d`), where default macOS
/// shells don't bind CSI 1;3D/C or CSI 3;3~.
fn macos_option_word_sequence(event: &KeyEvent) -> Option<&'static [u8]> {
    if event.composing || event.action == KeyAction::Release {
        return None;
    }
    let (shift, ctrl, alt, super_) = event.mods.held();
    if !alt || shift || ctrl || super_ {
        return None;
    }
    match event.key {
        Key::ArrowLeft => Some(b"\x1bb"),
        Key::ArrowRight => Some(b"\x1bf"),
        Key::Delete => Some(b"\x1bd"),
        _ => None,
    }
}

/// The text to give the encoder: none if it has a control character or
/// one of the Mac's function-key characters (key/event.h says not to pass
/// them).
fn usable_text(text: &str) -> Option<&str> {
    let unusable =
        |c: char| c.is_control() && (c <= '\u{1f}' || c == '\u{7f}') || ('\u{f700}'..='\u{f8ff}').contains(&c);
    (!text.is_empty() && !text.chars().any(unusable)).then_some(text)
}

#[cfg(test)]
mod tests;
