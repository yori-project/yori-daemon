//! Which Yori build a server gets, and where the static Linux builds are
//! kept on this machine.

use anyhow::{Context as _, Result};

/// Which build a server gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Build {
    /// The static Linux build for this architecture, from the servers folder.
    Linux(&'static str),
    /// This machine's own binary: a macOS server of this Mac's architecture.
    ThisOne,
}

/// The build for a server that says `os` and `arch` (`uname -sm`), from a
/// machine running `here_os` on `here_arch` (Rust's names), or why none.
pub fn build_for(os: &str, arch: &str, here_os: &str, here_arch: &str) -> std::result::Result<Build, String> {
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        other => return Err(format!("its architecture, {other}, has no Yori build: x86_64 and aarch64 do")),
    };
    match os {
        "Linux" => Ok(Build::Linux(arch)),
        "Darwin" if here_os == "macos" && here_arch == arch => Ok(Build::ThisOne),
        "Darwin" => Err(format!(
            "it is a Mac ({arch}), and only a Mac of the same kind can send it its own build: build it there with \
             `just install`"
        )),
        other => Err(format!("it runs {other}, which Yori doesn't support yet (Linux and macOS do)")),
    }
}

/// Where the static Linux builds are kept (`just server-builds`):
/// `$XDG_DATA_HOME/yori/servers`, else `~/.local/share/yori/servers`.
pub fn servers_folder() -> Result<std::path::PathBuf> {
    let data = match std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        Some(d) => std::path::PathBuf::from(d),
        None => std::path::PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".local/share"),
    };
    Ok(data.join("yori").join("servers"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_server_gets_the_build_that_runs_there() {
        assert_eq!(build_for("Linux", "x86_64", "linux", "x86_64"), Ok(Build::Linux("x86_64")));
        assert_eq!(build_for("Linux", "aarch64", "macos", "aarch64"), Ok(Build::Linux("aarch64")));
        assert_eq!(build_for("Linux", "arm64", "linux", "x86_64"), Ok(Build::Linux("aarch64")));
        assert_eq!(build_for("Darwin", "arm64", "macos", "aarch64"), Ok(Build::ThisOne));
        assert!(build_for("Darwin", "x86_64", "macos", "aarch64").unwrap_err().contains("just install"));
        assert!(build_for("Darwin", "arm64", "linux", "aarch64").is_err());
        assert!(build_for("FreeBSD", "amd64", "linux", "x86_64").unwrap_err().contains("doesn't support"));
        assert!(build_for("Linux", "riscv64", "linux", "x86_64").unwrap_err().contains("riscv64"));
    }
}
