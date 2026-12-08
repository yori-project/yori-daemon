//! The modifiers held with a key or mouse event, each with its side, and
//! whether the Mac's Option key is Alt.

use crate::ffi;

/// Which of a pair of modifier keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Side {
    /// The left one (also when the window system doesn't say).
    #[default]
    Left,
    /// The right one.
    Right,
}

/// The modifiers held, with the side of each where the window system says
/// (the app keeps its own record from the modifier keys' own presses), and the
/// lock keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    /// Shift, and which.
    pub shift: Option<Side>,
    /// Ctrl, and which.
    pub ctrl: Option<Side>,
    /// Alt, or Option on the Mac (see [`OptionAsAlt`]).
    pub alt: Option<Side>,
    /// ⌘, or the Windows key. The app keeps ⌘ keys for itself, so a key event
    /// with it never reaches an encoder.
    pub super_: Option<Side>,
    /// Caps Lock is on.
    pub caps_lock: bool,
    /// Num Lock is on.
    pub num_lock: bool,
}

impl Mods {
    /// Nothing held.
    pub const NONE: Mods = Mods { shift: None, ctrl: None, alt: None, super_: None, caps_lock: false, num_lock: false };
    /// The left Shift.
    pub const SHIFT: Mods = Mods { shift: Some(Side::Left), ..Mods::NONE };
    /// The left Ctrl.
    pub const CTRL: Mods = Mods { ctrl: Some(Side::Left), ..Mods::NONE };
    /// The left Alt (Option).
    pub const ALT: Mods = Mods { alt: Some(Side::Left), ..Mods::NONE };
    /// The left ⌘ (Super).
    pub const SUPER: Mods = Mods { super_: Some(Side::Left), ..Mods::NONE };

    /// Shift, Ctrl, Alt and Super as `(shift, ctrl, alt, super)`, sides
    /// and locks left out.
    pub(super) fn held(self) -> (bool, bool, bool, bool) {
        (self.shift.is_some(), self.ctrl.is_some(), self.alt.is_some(), self.super_.is_some())
    }

    /// Both sets held.
    pub const fn and(self, other: Mods) -> Mods {
        const fn either(a: Option<Side>, b: Option<Side>) -> Option<Side> {
            match a {
                Some(side) => Some(side),
                None => b,
            }
        }
        Mods {
            shift: either(self.shift, other.shift),
            ctrl: either(self.ctrl, other.ctrl),
            alt: either(self.alt, other.alt),
            super_: either(self.super_, other.super_),
            caps_lock: self.caps_lock || other.caps_lock,
            num_lock: self.num_lock || other.num_lock,
        }
    }

    pub(super) fn bits(self) -> ffi::GhosttyMods {
        let side = |held: Option<Side>, bit, right| match held {
            None => 0,
            Some(Side::Left) => bit,
            Some(Side::Right) => bit | right,
        };
        side(self.shift, ffi::MODS_SHIFT, ffi::MODS_SHIFT_SIDE)
            | side(self.ctrl, ffi::MODS_CTRL, ffi::MODS_CTRL_SIDE)
            | side(self.alt, ffi::MODS_ALT, ffi::MODS_ALT_SIDE)
            | side(self.super_, ffi::MODS_SUPER, ffi::MODS_SUPER_SIDE)
            | if self.caps_lock { ffi::MODS_CAPS_LOCK } else { 0 }
            | if self.num_lock { ffi::MODS_NUM_LOCK } else { 0 }
    }
}

/// Whether the Mac's Option key is Alt (sending ESC-prefixed keys) or
/// types characters (setting `option_as_alt`). Elsewhere
/// libghostty-vt ignores it: Alt is always Alt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OptionAsAlt {
    /// Option types characters (the default: every layout types every
    /// character).
    #[default]
    Off,
    /// The left Option is Alt; the right one types characters.
    Left,
    /// The right Option is Alt; the left one types characters.
    Right,
    /// Both are Alt.
    Both,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mods_carry_their_sides() {
        let right_alt = Mods { alt: Some(Side::Right), ..Mods::NONE };
        assert_eq!(right_alt.bits(), ffi::MODS_ALT | ffi::MODS_ALT_SIDE);
        assert_eq!(Mods::ALT.bits(), ffi::MODS_ALT);
        let all =
            Mods::SHIFT.and(Mods::CTRL).and(Mods::SUPER).and(Mods { caps_lock: true, num_lock: true, ..Mods::NONE });
        assert_eq!(
            all.bits(),
            ffi::MODS_SHIFT | ffi::MODS_CTRL | ffi::MODS_SUPER | ffi::MODS_CAPS_LOCK | ffi::MODS_NUM_LOCK
        );
    }
}
