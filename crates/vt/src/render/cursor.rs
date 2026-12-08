//! The cursor as the program left it: where it is, its shape and whether it shows.

/// The cursor's shape (DECSCUSR).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    /// A thin vertical bar before the cell.
    Bar,
    /// The whole cell (the default).
    #[default]
    Block,
    /// A line under the cell.
    Underline,
    /// A block drawn as an outline.
    BlockHollow,
}

/// The cursor, as the program left it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    /// `(col, row)` within the viewport; `None` when the viewport is
    /// scrolled away from it.
    pub position: Option<(u16, u16)>,
    /// It sits on the second column of a wide character (draw it over
    /// the character's first column, or across both).
    pub on_wide_tail: bool,
    /// The program shows it (DECTCEM).
    pub visible: bool,
    /// The program asks for it to blink.
    pub blinking: bool,
    /// Its shape.
    pub shape: CursorShape,
    /// The program says it is reading a password.
    pub password_input: bool,
}
