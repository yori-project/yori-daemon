//! Colours: an RGB value, the colours a render state draws with, and a
//! pane's default colours from its theme.

use crate::ffi;

/// A colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// The colour of red `r`, green `g` and blue `b`.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }
}

impl From<ffi::GhosttyColorRgb> for Rgb {
    fn from(c: ffi::GhosttyColorRgb) -> Self {
        Rgb { r: c.r, g: c.g, b: c.b }
    }
}

impl From<Rgb> for ffi::GhosttyColorRgb {
    fn from(c: Rgb) -> Self {
        ffi::GhosttyColorRgb { r: c.r, g: c.g, b: c.b }
    }
}

/// The colours to draw with: the defaults (the theme's, or what the
/// program set with OSC 10 and 11, swapped while reverse video is on) and
/// the palette as the program left it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    /// The default text colour.
    pub foreground: Rgb,
    /// The default background.
    pub background: Rgb,
    /// `None`: draw the cursor in the text's colour.
    pub cursor: Option<Rgb>,
    /// The 256 numbered colours.
    pub palette: [Rgb; 256],
}

impl Default for Colors {
    fn default() -> Self {
        Colors {
            foreground: Rgb::new(0xff, 0xff, 0xff),
            background: Rgb::default(),
            cursor: None,
            palette: [Rgb::default(); 256],
        }
    }
}

/// The colour half of a look: a pane's default colours and palette, from
/// its theme (product.md, Look). Programs' own changes (OSC 4, 10, 11, 12)
/// still win over these.
///
/// Set `foreground` and `background` together: libghostty-vt's render
/// state reports either only while both are set (its `bg_fg` rule in
/// `render.zig`), so a background alone reads as black in
/// [`RenderState::colors`](super::RenderState::colors).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DefaultColors {
    /// The default text colour; `None`: unset.
    pub foreground: Option<Rgb>,
    /// The default background; `None`: unset.
    pub background: Option<Rgb>,
    /// The cursor's colour; `None`: the text's.
    pub cursor: Option<Rgb>,
    /// `None`: libghostty-vt's built-in palette.
    pub palette: Option<[Rgb; 256]>,
}
