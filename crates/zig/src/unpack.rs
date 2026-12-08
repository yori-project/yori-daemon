//! Unpacking a downloaded archive with the system's tar: GNU tar on Linux,
//! bsdtar on macOS. Both take the compression from the file, refuse
//! absolute paths and `..`, and never write through a link the archive
//! made. Zig's `.tar.xz` needs `xz`, which GNU tar runs and bsdtar has
//! built in.

use std::path::Path;
use std::process::{Command, Stdio};

/// Unpack `archive` into the empty folder `into`, its one top folder
/// stripped.
pub fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(|e| format!("creating {}: {e}", into.display()))?;
    let out = Command::new("tar")
        .args(["--no-same-owner", "--strip-components=1", "-xf"])
        .arg(archive)
        .arg("-C")
        .arg(into)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            format!("running tar to unpack {}: {e} (tar is needed to unpack a download)", archive.display())
        })?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("unpacking {} into {} failed: {}", archive.display(), into.display(), said.trim()));
    }
    Ok(())
}
