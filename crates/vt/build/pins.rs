//! `pins.env`: the Ghostty source libghostty-vt is built from, as
//! `KEY=value` lines that are read, never run.

use std::path::Path;

use crate::pins_file::PinsFile;

/// The Ghostty pins, each checked for its form as it is read.
pub struct Pins {
    /// Ghostty's commit, in full: 40 hex digits.
    pub ghostty_commit: String,
    /// The SHA-256 of the commit's tree content, in hex.
    pub ghostty_tree_sha256: String,
}

impl Pins {
    /// Read and check the pins in `path`.
    pub fn read(path: &Path) -> Result<Pins, String> {
        Pins::from_file(&PinsFile::read(path)?)
    }

    fn from_file(file: &PinsFile) -> Result<Pins, String> {
        let ghostty_commit = file.hex("GHOSTTY_COMMIT", 40)?;
        let ghostty_tree_sha256 = file.hex("GHOSTTY_TREE_SHA256", 64)?;
        Ok(Pins { ghostty_commit, ghostty_tree_sha256 })
    }
}

#[cfg(test)]
#[path = "tests/pins.rs"]
mod tests;
