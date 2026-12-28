//! Platform compatibility checks before downloading and after unpacking.

use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::process::{Command, Stdio};

/// Minimum macOS version required by official Node.js 24 builds.
const MIN_MACOS: (u32, u32) = (13, 5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compat {
    Ok,
    Unsupported(String),
}

/// Fast pre-download check: macOS >= 13.5, or glibc dynamic loader present on
/// Linux (rejecting musl/Alpine before fetching ~35 MB).
pub fn check_platform() -> Compat {
    #[cfg(target_os = "macos")]
    {
        if let Some((major, minor)) = macos_version()
            && (major, minor) < MIN_MACOS
        {
            return Compat::Unsupported(format!(
                "macOS {major}.{minor} is older than {}.{}, which the browser tools need",
                MIN_MACOS.0, MIN_MACOS.1
            ));
        }
        Compat::Ok
    }
    #[cfg(target_os = "linux")]
    {
        let loader = if cfg!(target_arch = "x86_64") {
            "/lib64/ld-linux-x86-64.so.2"
        } else if cfg!(target_arch = "aarch64") {
            "/lib/ld-linux-aarch64.so.1"
        } else {
            return Compat::Unsupported(format!("unsupported Linux architecture {}", std::env::consts::ARCH));
        };
        if !Path::new(loader).exists() {
            return Compat::Unsupported(
                "the browser tools need glibc 2.28 or later (Alpine and musl systems aren't supported)".into(),
            );
        }
        Compat::Ok
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Compat::Unsupported(format!("browser tools aren't built for {}", std::env::consts::OS))
    }
}

/// Verify the unpacked `node` executable actually starts on this machine
/// (catching glibc older than 2.28 on Linux).
pub fn verify_runtime_runs(dir: &Path) -> Result<()> {
    let node = dir.join("node");
    let out = Command::new(&node)
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("running {}", node.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("the unpacked browser tools runtime failed to start ({}): {}", out.status, stderr.trim());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_version() -> Option<(u32, u32)> {
    let out = Command::new("sw_vers").arg("-productVersion").stdin(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(any(target_os = "macos", test))]
fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macos_versions() {
        assert_eq!(parse_version("13.5\n"), Some((13, 5)));
        assert_eq!(parse_version("15.2.1"), Some((15, 2)));
        assert_eq!(parse_version("14"), Some((14, 0)));
        assert_eq!(parse_version("bad"), None);
    }
}
