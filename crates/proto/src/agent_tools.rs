//! Live requests for a viewer or Changes view. Only the daemon says who asked.

/// The app decides where to open when no preference was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenPlacement {
    #[default]
    Unspecified,
    Split,
    Tab,
}

/// A viewer position is one-based, including both ends of a range.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenFile {
    pub path: String,
    pub line: Option<u32>,
    pub end_line: Option<u32>,
    pub column: Option<u32>,
    pub placement: OpenPlacement,
    pub focus: Option<bool>,
}

/// The selected file can have been deleted from the working tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenChanges {
    pub folder: String,
    pub file: Option<String>,
    pub placement: OpenPlacement,
    pub focus: Option<bool>,
}

/// A request carries no assertion about its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenInApp {
    File(OpenFile),
    Changes(OpenChanges),
}

/// What one listening Owner receives, with the originating terminal when known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAsked {
    pub terminal_id: Option<u64>,
    pub target: OpenInApp,
}
