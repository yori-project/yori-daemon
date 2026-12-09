//! Why a kept file isn't read: a feature it requires that this release
//! lacks, or a body that doesn't decode.

use std::fmt;

/// Why a file's body isn't read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRead {
    /// It requires features this release lacks: leave the file alone, say
    /// so, and never write it.
    NeedsFeatures(NeedsFeatures),
    /// It isn't a body of its kind of file: why it doesn't decode, in
    /// words.
    Malformed(String),
}

/// The features a file requires that this release doesn't know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsFeatures {
    pub lacking: Vec<String>,
}

impl NeedsFeatures {
    /// Refuses a file whose `required` features aren't all among those
    /// this release `knows`, naming each it lacks.
    pub(super) fn check(required: &[String], knows: &[&str]) -> Result<(), NeedsFeatures> {
        let lacking: Vec<String> =
            required.iter().filter(|feature| !knows.contains(&feature.as_str())).cloned().collect();
        if lacking.is_empty() {
            return Ok(());
        }
        Err(NeedsFeatures { lacking })
    }
}

impl fmt::Display for NeedsFeatures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it needs features this release lacks: {}", self.lacking.join(", "))
    }
}

impl fmt::Display for NotRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotRead::NeedsFeatures(needs) => needs.fmt(f),
            NotRead::Malformed(why) => write!(f, "it doesn't decode: {why}"),
        }
    }
}

impl std::error::Error for NotRead {}
