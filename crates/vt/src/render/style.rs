//! A cell's attributes (SGR) as the program set them: its colours, its
//! underline and the rest.

use super::colors::Rgb;
use crate::ffi;

/// A colour as a program asked for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    /// None: the default foreground or background.
    #[default]
    Default,
    /// An entry of the palette.
    Palette(u8),
    /// A colour of its own.
    Rgb(Rgb),
}

/// An underline style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    /// No underline.
    #[default]
    None,
    /// One straight line (SGR 4).
    Single,
    /// Two lines (SGR 21, 4:2).
    Double,
    /// A wavy line (4:3).
    Curly,
    /// Dots (4:4).
    Dotted,
    /// Dashes (4:5).
    Dashed,
}

/// A cell's attributes (SGR).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    /// The text's colour as the program set it.
    pub fg: Color,
    /// The background as the program set it.
    pub bg: Color,
    /// The underline's colour; [`Color::Default`] means the text's.
    pub underline_color: Color,
    /// Bold (SGR 1).
    pub bold: bool,
    /// Italic (SGR 3).
    pub italic: bool,
    /// Faint (SGR 2).
    pub faint: bool,
    /// Blinking text (SGR 5).
    pub blink: bool,
    /// Foreground and background swapped (SGR 7).
    pub inverse: bool,
    /// Not drawn (SGR 8).
    pub invisible: bool,
    /// Struck through (SGR 9).
    pub strikethrough: bool,
    /// A line above (SGR 53).
    pub overline: bool,
    /// The underline style.
    pub underline: Underline,
}

fn color(c: &ffi::GhosttyStyleColor) -> Color {
    match c.tag {
        // SAFETY: the tag says which arm is live.
        ffi::STYLE_COLOR_PALETTE => Color::Palette(unsafe { c.value.palette }),
        // SAFETY: as above.
        ffi::STYLE_COLOR_RGB => Color::Rgb(unsafe { c.value.rgb }.into()),
        _ => Color::Default,
    }
}

impl From<&ffi::GhosttyStyle> for Style {
    fn from(s: &ffi::GhosttyStyle) -> Self {
        Style {
            fg: color(&s.fg_color),
            bg: color(&s.bg_color),
            underline_color: color(&s.underline_color),
            bold: s.bold,
            italic: s.italic,
            faint: s.faint,
            blink: s.blink,
            inverse: s.inverse,
            invisible: s.invisible,
            strikethrough: s.strikethrough,
            overline: s.overline,
            underline: match s.underline {
                ffi::UNDERLINE_SINGLE => Underline::Single,
                ffi::UNDERLINE_DOUBLE => Underline::Double,
                ffi::UNDERLINE_CURLY => Underline::Curly,
                ffi::UNDERLINE_DOTTED => Underline::Dotted,
                ffi::UNDERLINE_DASHED => Underline::Dashed,
                _ => Underline::None,
            },
        }
    }
}
