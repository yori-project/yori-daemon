//! A mouse event over a pane: its button, what happened, the modifiers
//! held and where the pointer is.

use super::mods::Mods;

/// A mouse button. Scrolling is buttons 4 (up) and 5 (down), 6 (left)
/// and 7 (right), one event per line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The primary button.
    Left = 1,
    /// The secondary button.
    Right = 2,
    /// The wheel's button.
    Middle = 3,
    /// Wheel up.
    Four = 4,
    /// Wheel down.
    Five = 5,
    /// Wheel left.
    Six = 6,
    /// Wheel right.
    Seven = 7,
    /// Back, on most mice.
    Eight = 8,
    /// Forward, on most mice.
    Nine = 9,
    /// A tenth button.
    Ten = 10,
    /// An eleventh button.
    Eleven = 11,
}

impl MouseButton {
    /// One line of scrolling up.
    pub const WHEEL_UP: MouseButton = MouseButton::Four;
    /// One line of scrolling down.
    pub const WHEEL_DOWN: MouseButton = MouseButton::Five;
    /// One column of scrolling left.
    pub const WHEEL_LEFT: MouseButton = MouseButton::Six;
    /// One column of scrolling right.
    pub const WHEEL_RIGHT: MouseButton = MouseButton::Seven;

    /// Every button, with its name in libghostty-vt's C API.
    #[cfg(test)]
    pub(crate) const ALL: &[(MouseButton, &str)] = &[
        (MouseButton::Left, "LEFT"),
        (MouseButton::Right, "RIGHT"),
        (MouseButton::Middle, "MIDDLE"),
        (MouseButton::Four, "FOUR"),
        (MouseButton::Five, "FIVE"),
        (MouseButton::Six, "SIX"),
        (MouseButton::Seven, "SEVEN"),
        (MouseButton::Eight, "EIGHT"),
        (MouseButton::Nine, "NINE"),
        (MouseButton::Ten, "TEN"),
        (MouseButton::Eleven, "ELEVEN"),
    ];
}

/// What a mouse event is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseAction {
    /// A button went down (or the wheel turned).
    #[default]
    Press,
    /// A button came up.
    Release,
    /// The pointer moved.
    Motion,
}

/// One mouse event over a pane.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouseEvent {
    /// Press, release or motion.
    pub action: MouseAction,
    /// `None` for motion with no button held.
    pub button: Option<MouseButton>,
    /// The modifiers held.
    pub mods: Mods,
    /// Pixels from the pane's left edge (where [`MouseGeometry`](super::MouseGeometry)'s
    /// padding starts).
    pub x: f32,
    /// Pixels from the pane's top edge.
    pub y: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::abi::{check_enum, manifest};
    use std::ffi::c_int;
    /// Every mouse button has libghostty-vt's value, and the library has
    /// none we lack (but its "unknown").
    #[test]
    fn every_mouse_button_matches_the_linked_library() {
        let m = manifest();
        let values: Vec<(&str, c_int)> =
            MouseButton::ALL.iter().map(|&(button, name)| (name, button as c_int)).collect();
        check_enum(&m, "GhosttyMouseButton", &values);
        let theirs = m["types"]["GhosttyMouseButton"]["values"].as_object().expect("an enum");
        let named = theirs.keys().filter(|k| !matches!(k.as_str(), "MAX_VALUE" | "UNKNOWN")).count();
        assert_eq!(named, MouseButton::ALL.len(), "buttons the library has: {theirs:?}");
    }
}
