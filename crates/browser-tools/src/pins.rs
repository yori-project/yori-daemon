//! Pinned runtime and tool server versions, archive hashes and manifest ids.

use anyhow::{Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Debug-only environment variable naming a stand-in package's manifest id.
pub const OVERRIDE_ID_ENV: &str = "YORI_BROWSER_TOOLS_ID";

/// Platforms for which a browser tools package is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    MacosAarch64,
    LinuxX86_64,
    LinuxAarch64,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::MacosAarch64, Platform::LinuxX86_64, Platform::LinuxAarch64];

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::MacosAarch64 => "macos-aarch64",
            Platform::LinuxX86_64 => "linux-x86_64",
            Platform::LinuxAarch64 => "linux-aarch64",
        }
    }

    /// Parse `uname -s`/`uname -m` or Rust OS/arch names.
    pub fn parse(os: &str, arch: &str) -> Result<Platform> {
        let arch = match arch {
            "x86_64" | "amd64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            other => bail!("no browser tools package for architecture {other}"),
        };
        match (os, arch) {
            ("Darwin" | "macos", "aarch64") => Ok(Platform::MacosAarch64),
            ("Linux" | "linux", "x86_64") => Ok(Platform::LinuxX86_64),
            ("Linux" | "linux", "aarch64") => Ok(Platform::LinuxAarch64),
            _ => bail!("no browser tools package for {os}/{arch}"),
        }
    }

    pub fn current() -> Option<Platform> {
        Platform::parse(std::env::consts::OS, std::env::consts::ARCH).ok()
    }

    pub fn package_name(self) -> String {
        format!("yori-browser-tools-{}.tar.zst", self.as_str())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pins {
    pub node_version: String,
    pub server_version: String,
    pub server_integrity: String,
    pub platforms: BTreeMap<String, PlatformPin>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlatformPin {
    pub node_sha256: String,
    pub tools_id: String,
}

/// The committed pins compiled into this build.
pub fn committed() -> &'static Pins {
    static PINS: OnceLock<Pins> = OnceLock::new();
    PINS.get_or_init(|| toml::from_str(include_str!("../pins.toml")).expect("committed pins.toml is valid"))
}

impl Pins {
    pub fn for_platform(&self, platform: Platform) -> Option<&PlatformPin> {
        self.platforms.get(platform.as_str())
    }
}

/// The manifest id this `yori` requires for `platform`, honoring
/// `YORI_BROWSER_TOOLS_ID` in debug builds only.
pub fn wanted_id(platform: Platform) -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(override_id) = std::env::var(OVERRIDE_ID_ENV) {
        let trimmed = override_id.trim();
        if is_sha256_hex(trimmed) {
            return Some(trimmed.to_ascii_lowercase());
        }
    }
    committed()
        .for_platform(platform)
        .map(|pin| pin.tools_id.trim())
        .filter(|id| is_sha256_hex(id))
        .map(|id| id.to_ascii_lowercase())
}

pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_pins_are_complete_and_valid() {
        let pins = committed();
        assert!(pins.server_integrity.starts_with("sha512-"), "missing server_integrity");
        for plat in Platform::ALL {
            let entry = pins.for_platform(plat).unwrap_or_else(|| panic!("missing platform {plat:?}"));
            assert!(is_sha256_hex(&entry.node_sha256), "invalid node_sha256 for {plat:?}");
            assert!(is_sha256_hex(&entry.tools_id), "invalid tools_id for {plat:?}");
        }
    }
}
