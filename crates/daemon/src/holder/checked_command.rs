use anyhow::{Context as _, Result, ensure};
use std::{os::unix::fs::MetadataExt as _, path::Path};
use yori_proto::holder::checked::InstalledCommandCheck;

pub(crate) fn capture(path: &Path) -> Result<InstalledCommandCheck> {
    ensure!(path.is_absolute(), "the chosen executable must have an absolute path");
    let metadata = std::fs::metadata(path).context("the chosen executable is unavailable")?;
    ensure!(metadata.is_file() && metadata.mode() & 0o111 != 0, "the chosen command is not executable");
    Ok(InstalledCommandCheck {
        device: metadata.dev(),
        inode: metadata.ino(),
        length: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
        mode: metadata.mode(),
    })
}

pub(crate) fn recheck(path: &Path, expected: &InstalledCommandCheck) -> Result<()> {
    ensure!(&capture(path)? == expected, "the chosen executable changed");
    Ok(())
}
