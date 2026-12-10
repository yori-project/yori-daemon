//! Which release a relay program is, as its `--version` says it
//! (`yori-relay 0.2.0 (e400c07)`): for a test whose subject only a release
//! from some point on has, which says it is skipped with an older one
//! rather than pass without it.

use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::process::Command;

/// The first relay release that speaks the relay protocol's major 1:
/// one before it speaks legacy alone.
pub const MAJOR_ONE_SINCE: ReleaseNumber = ReleaseNumber { major: 0, minor: 2, patch: 0 };

/// A relay release's number, compared part by part (`0.2.0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReleaseNumber {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl std::fmt::Display for ReleaseNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The release of the relay program `program`, asked with `--version`.
pub fn release_of(program: &Path) -> Result<ReleaseNumber> {
    let output = Command::new(program)
        .arg("--version")
        .output()
        .with_context(|| format!("asking {} its version", program.display()))?;
    let said = String::from_utf8_lossy(&output.stdout);
    read(&said).with_context(|| format!("{} said its version is {:?}", program.display(), said.trim()))
}

/// The release a relay's `--version` line names: the word after its
/// name, `major.minor.patch`.
fn read(said: &str) -> Result<ReleaseNumber> {
    let Some(number) = said.split_whitespace().nth(1) else { bail!("it names no release") };
    let parts: Vec<u32> = number.split('.').map(str::parse).collect::<Result<_, _>>()?;
    let [major, minor, patch] = parts[..] else { bail!("{number} isn't major.minor.patch") };
    Ok(ReleaseNumber { major, minor, patch })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_line_is_read_as_its_release_and_releases_compare_part_by_part() {
        let release = read("yori-relay 0.2.0 (e400c07)\n").unwrap();
        assert_eq!(release, ReleaseNumber { major: 0, minor: 2, patch: 0 });
        assert!(read("yori-relay 0.1.0 (493120b)").unwrap() < release);
        assert!(read("yori-relay 0.10.0").unwrap() > release);
        for said in ["yori-relay", "yori-relay 0.2", "yori-relay zero"] {
            assert!(read(said).is_err(), "{said}");
        }
    }
}
