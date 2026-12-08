//! A key event: the physical key, whether it was pressed, repeated or
//! released, and what it typed.

use super::mods::Mods;

/// Defines [`Key`] in libghostty-vt's order (its values are the C enum's,
/// counted from 0), with the C name of each for the layout test.
macro_rules! keys {
    ($($key:ident = $name:literal,)+) => {
        /// A physical key, by its place on the keyboard rather than what it
        /// types (the W3C UI Events `code` values): the key labelled A on a
        /// US keyboard is [`Key::A`] on every layout. What it types comes
        /// separately, as [`KeyEvent::text`].
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        #[repr(i32)]
        pub enum Key {
            #[default]
            $(#[doc = concat!("The key whose W3C `code` is `", stringify!($key), "`.")] $key,)+
        }

        impl Key {
            /// Every key, with its name in libghostty-vt's C API.
            #[cfg(test)]
            pub(crate) const ALL: &[(Key, &str)] = &[$((Key::$key, $name)),+];
        }
    };
}

keys! {
    Unidentified = "UNIDENTIFIED",
    Backquote = "BACKQUOTE",
    Backslash = "BACKSLASH",
    BracketLeft = "BRACKET_LEFT",
    BracketRight = "BRACKET_RIGHT",
    Comma = "COMMA",
    Digit0 = "DIGIT_0",
    Digit1 = "DIGIT_1",
    Digit2 = "DIGIT_2",
    Digit3 = "DIGIT_3",
    Digit4 = "DIGIT_4",
    Digit5 = "DIGIT_5",
    Digit6 = "DIGIT_6",
    Digit7 = "DIGIT_7",
    Digit8 = "DIGIT_8",
    Digit9 = "DIGIT_9",
    Equal = "EQUAL",
    IntlBackslash = "INTL_BACKSLASH",
    IntlRo = "INTL_RO",
    IntlYen = "INTL_YEN",
    A = "A",
    B = "B",
    C = "C",
    D = "D",
    E = "E",
    F = "F",
    G = "G",
    H = "H",
    I = "I",
    J = "J",
    K = "K",
    L = "L",
    M = "M",
    N = "N",
    O = "O",
    P = "P",
    Q = "Q",
    R = "R",
    S = "S",
    T = "T",
    U = "U",
    V = "V",
    W = "W",
    X = "X",
    Y = "Y",
    Z = "Z",
    Minus = "MINUS",
    Period = "PERIOD",
    Quote = "QUOTE",
    Semicolon = "SEMICOLON",
    Slash = "SLASH",
    AltLeft = "ALT_LEFT",
    AltRight = "ALT_RIGHT",
    Backspace = "BACKSPACE",
    CapsLock = "CAPS_LOCK",
    ContextMenu = "CONTEXT_MENU",
    ControlLeft = "CONTROL_LEFT",
    ControlRight = "CONTROL_RIGHT",
    Enter = "ENTER",
    MetaLeft = "META_LEFT",
    MetaRight = "META_RIGHT",
    ShiftLeft = "SHIFT_LEFT",
    ShiftRight = "SHIFT_RIGHT",
    Space = "SPACE",
    Tab = "TAB",
    Convert = "CONVERT",
    KanaMode = "KANA_MODE",
    NonConvert = "NON_CONVERT",
    Delete = "DELETE",
    End = "END",
    Help = "HELP",
    Home = "HOME",
    Insert = "INSERT",
    PageDown = "PAGE_DOWN",
    PageUp = "PAGE_UP",
    ArrowDown = "ARROW_DOWN",
    ArrowLeft = "ARROW_LEFT",
    ArrowRight = "ARROW_RIGHT",
    ArrowUp = "ARROW_UP",
    NumLock = "NUM_LOCK",
    Numpad0 = "NUMPAD_0",
    Numpad1 = "NUMPAD_1",
    Numpad2 = "NUMPAD_2",
    Numpad3 = "NUMPAD_3",
    Numpad4 = "NUMPAD_4",
    Numpad5 = "NUMPAD_5",
    Numpad6 = "NUMPAD_6",
    Numpad7 = "NUMPAD_7",
    Numpad8 = "NUMPAD_8",
    Numpad9 = "NUMPAD_9",
    NumpadAdd = "NUMPAD_ADD",
    NumpadBackspace = "NUMPAD_BACKSPACE",
    NumpadClear = "NUMPAD_CLEAR",
    NumpadClearEntry = "NUMPAD_CLEAR_ENTRY",
    NumpadComma = "NUMPAD_COMMA",
    NumpadDecimal = "NUMPAD_DECIMAL",
    NumpadDivide = "NUMPAD_DIVIDE",
    NumpadEnter = "NUMPAD_ENTER",
    NumpadEqual = "NUMPAD_EQUAL",
    NumpadMemoryAdd = "NUMPAD_MEMORY_ADD",
    NumpadMemoryClear = "NUMPAD_MEMORY_CLEAR",
    NumpadMemoryRecall = "NUMPAD_MEMORY_RECALL",
    NumpadMemoryStore = "NUMPAD_MEMORY_STORE",
    NumpadMemorySubtract = "NUMPAD_MEMORY_SUBTRACT",
    NumpadMultiply = "NUMPAD_MULTIPLY",
    NumpadParenLeft = "NUMPAD_PAREN_LEFT",
    NumpadParenRight = "NUMPAD_PAREN_RIGHT",
    NumpadSubtract = "NUMPAD_SUBTRACT",
    NumpadSeparator = "NUMPAD_SEPARATOR",
    NumpadUp = "NUMPAD_UP",
    NumpadDown = "NUMPAD_DOWN",
    NumpadRight = "NUMPAD_RIGHT",
    NumpadLeft = "NUMPAD_LEFT",
    NumpadBegin = "NUMPAD_BEGIN",
    NumpadHome = "NUMPAD_HOME",
    NumpadEnd = "NUMPAD_END",
    NumpadInsert = "NUMPAD_INSERT",
    NumpadDelete = "NUMPAD_DELETE",
    NumpadPageUp = "NUMPAD_PAGE_UP",
    NumpadPageDown = "NUMPAD_PAGE_DOWN",
    Escape = "ESCAPE",
    F1 = "F1",
    F2 = "F2",
    F3 = "F3",
    F4 = "F4",
    F5 = "F5",
    F6 = "F6",
    F7 = "F7",
    F8 = "F8",
    F9 = "F9",
    F10 = "F10",
    F11 = "F11",
    F12 = "F12",
    F13 = "F13",
    F14 = "F14",
    F15 = "F15",
    F16 = "F16",
    F17 = "F17",
    F18 = "F18",
    F19 = "F19",
    F20 = "F20",
    F21 = "F21",
    F22 = "F22",
    F23 = "F23",
    F24 = "F24",
    F25 = "F25",
    Fn = "FN",
    FnLock = "FN_LOCK",
    PrintScreen = "PRINT_SCREEN",
    ScrollLock = "SCROLL_LOCK",
    Pause = "PAUSE",
    BrowserBack = "BROWSER_BACK",
    BrowserFavorites = "BROWSER_FAVORITES",
    BrowserForward = "BROWSER_FORWARD",
    BrowserHome = "BROWSER_HOME",
    BrowserRefresh = "BROWSER_REFRESH",
    BrowserSearch = "BROWSER_SEARCH",
    BrowserStop = "BROWSER_STOP",
    Eject = "EJECT",
    LaunchApp1 = "LAUNCH_APP_1",
    LaunchApp2 = "LAUNCH_APP_2",
    LaunchMail = "LAUNCH_MAIL",
    MediaPlayPause = "MEDIA_PLAY_PAUSE",
    MediaSelect = "MEDIA_SELECT",
    MediaStop = "MEDIA_STOP",
    MediaTrackNext = "MEDIA_TRACK_NEXT",
    MediaTrackPrevious = "MEDIA_TRACK_PREVIOUS",
    Power = "POWER",
    Sleep = "SLEEP",
    AudioVolumeDown = "AUDIO_VOLUME_DOWN",
    AudioVolumeMute = "AUDIO_VOLUME_MUTE",
    AudioVolumeUp = "AUDIO_VOLUME_UP",
    WakeUp = "WAKE_UP",
    Copy = "COPY",
    Cut = "CUT",
    Paste = "PASTE",
}

/// Press, repeat (held down) or release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyAction {
    /// The key went down.
    #[default]
    Press,
    /// The key is held and repeats.
    Repeat,
    /// The key came up (sent only with the progressive protocol).
    Release,
}

/// One key event, as the window system reported it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    /// Press, repeat or release.
    pub action: KeyAction,
    /// The physical key.
    pub key: Key,
    /// The modifiers held.
    pub mods: Mods,
    /// The modifiers the layout used up to produce [`KeyEvent::text`]
    /// (Shift for `A`, Option for `#` on a UK Mac, AltGr's Alt): the
    /// encoder doesn't report them again. Sides don't matter here.
    pub consumed: Mods,
    /// What the key typed on the current layout, before Ctrl or Alt
    /// changed it (`"c"` for Ctrl+C); empty for keys that type nothing.
    /// Control characters and the Mac's private function-key characters
    /// are ignored, as the encoder wants: it works those out from the key.
    pub text: &'a str,
    /// The character the key types with no modifiers on this layout.
    pub unshifted: Option<char>,
    /// The key is part of an input method's composition (a dead key's
    /// accent, kana being typed): the encoder sends nothing for it, except
    /// a modifier key alone when the program asked the progressive
    /// protocol to report every key.
    pub composing: bool,
}

impl KeyEvent<'_> {
    /// A press of `key` with nothing else.
    pub fn press(key: Key) -> KeyEvent<'static> {
        KeyEvent { key, ..KeyEvent::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::abi::{check_enum, manifest};
    use std::ffi::c_int;
    /// Every physical key has libghostty-vt's value for its name, and the
    /// library has no key we lack.
    #[test]
    fn every_key_matches_the_linked_library() {
        let m = manifest();
        let values: Vec<(&str, c_int)> = Key::ALL.iter().map(|&(key, name)| (name, key as c_int)).collect();
        check_enum(&m, "GhosttyKey", &values);
        let theirs = m["types"]["GhosttyKey"]["values"].as_object().expect("an enum");
        let named = theirs.keys().filter(|k| k.as_str() != "MAX_VALUE").count();
        assert_eq!(named, Key::ALL.len(), "keys the library has: {theirs:?}");
        for (i, &(key, _)) in Key::ALL.iter().enumerate() {
            assert_eq!(key as usize, i, "{key:?} is in the library's order");
        }
    }
}
