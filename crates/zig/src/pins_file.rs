//! A pins file: `KEY=value` lines that are read, never run, each value
//! checked for its form as it is looked up.

use std::fs;
use std::path::Path;

/// The value a key holds while it is being moved, which counts as missing.
const UNSET: &str = "UNSET";

/// A pins file's text, and where it came from, for messages.
pub struct PinsFile {
    text: String,
    origin: String,
}

impl PinsFile {
    /// Read the pins file at `path`.
    pub fn read(path: &Path) -> Result<PinsFile, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        Ok(PinsFile::parse(text, path.display().to_string()))
    }

    /// The pins in `text`, read from `origin`.
    pub fn parse(text: String, origin: String) -> PinsFile {
        PinsFile { text, origin }
    }

    /// The last `key=value` line's value: a later line wins, as a shell
    /// would have it.
    pub fn value(&self, key: &str) -> Result<&str, String> {
        self.text
            .lines()
            .filter_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .next_back()
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != UNSET)
            .ok_or_else(|| format!("{} pins no {key}", self.origin))
    }

    /// `key`'s value, required to be `digits` lowercase hex digits.
    pub fn hex(&self, key: &str, digits: usize) -> Result<String, String> {
        let found = self.value(key)?;
        if found.len() != digits || !found.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(format!("{}'s {key} is {found}, not {digits} lowercase hex digits", self.origin));
        }
        Ok(found.to_string())
    }
}

#[cfg(test)]
#[path = "tests/pins_file.rs"]
mod tests;
