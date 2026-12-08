//! `zig.env`: the Zig that libghostty-vt is built with, and the SHA-256 of
//! its tarball for each system it is pinned for.

use std::path::Path;

use crate::pins_file::PinsFile;

/// The Zig pins, the version checked for as it is read.
pub struct ZigPins {
    /// The Zig to use, as `zig version` says it.
    pub version: String,
    /// The whole file, for the per-system keys, looked up when needed.
    file: PinsFile,
}

impl ZigPins {
    /// Read and check the Zig pins in `path`.
    pub fn read(path: &Path) -> Result<ZigPins, String> {
        ZigPins::from_file(PinsFile::read(path)?)
    }

    fn from_file(file: PinsFile) -> Result<ZigPins, String> {
        let version = file.value("ZIG_VERSION")?.to_string();
        Ok(ZigPins { version, file })
    }

    /// The pinned SHA-256 of Zig's tarball under `key`
    /// (`ZIG_SHA256_<ARCH>_<OS>`).
    pub fn sha256(&self, key: &str) -> Result<String, String> {
        self.file.hex(key, 64)
    }
}

#[cfg(test)]
#[path = "tests/zig_pins.rs"]
mod tests;
