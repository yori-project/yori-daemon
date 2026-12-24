//! The **system** a build of Yori runs on, as the app's anonymous usage counts
//! name it: one of three words, never its version, distribution or processor.

use std::fmt;

/// A system Yori is built for. Shown as its word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum System {
    MacOs,
    Linux,
    Windows,
}

impl System {
    /// Every system there is a word for.
    pub const ALL: [System; 3] = [System::MacOs, System::Linux, System::Windows];

    /// The one this build is for: `None` on any other.
    pub fn of_this_build() -> Option<System> {
        System::from_word(std::env::consts::OS)
    }

    /// The one `word` names, spelled exactly as [`word`](Self::word) says it.
    pub fn from_word(word: &str) -> Option<System> {
        System::ALL.into_iter().find(|system| system.word() == word)
    }

    /// Its word, on the wire and in a usage report: `macos`, `linux` or
    /// `windows`, as Rust's `std::env::consts::OS` spells them.
    pub fn word(self) -> &'static str {
        match self {
            System::MacOs => "macos",
            System::Linux => "linux",
            System::Windows => "windows",
        }
    }
}

impl fmt::Display for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_is_one_of_three_words_and_any_other_is_none() {
        assert_eq!(System::ALL.map(|system| system.to_string()), ["macos", "linux", "windows"]);
        assert_eq!(System::ALL.map(|system| System::from_word(system.word())), System::ALL.map(Some));
        for other in ["", "Linux", "linux ", "freebsd", "android"] {
            assert_eq!(System::from_word(other), None, "{other:?}");
        }
    }

    #[test]
    fn this_build_is_for_the_system_it_runs_on() {
        assert_eq!(System::of_this_build().map(System::word), Some(std::env::consts::OS));
    }
}
