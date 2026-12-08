//! A machine without some programs (`MachineBuilder::without`): its `PATH`
//! leaves them out, and so does its login shell's.

use super::path_for;
use anyhow::{Context as _, Result};
use std::path::Path;

/// Leave `without` off the machine whose home is `home`: make its `.path/`
/// folder, which [`path_for`] then puts on its `PATH`, and its login
/// profile, which keeps that `PATH`.
pub(super) fn leave_out(home: &Path, without: &[String]) -> Result<()> {
    make_path_without(home, without)?;
    write_login_profile(home)
}

/// Make `<home>/.path/`: a link to every program of `/usr/bin` and `/bin`
/// except `without`.
fn make_path_without(home: &Path, without: &[String]) -> Result<()> {
    let dir = home.join(".path");
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    for from in ["/usr/bin", "/bin"] {
        let Ok(entries) = std::fs::read_dir(from) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if without.iter().any(|w| name.to_str() == Some(w.as_str())) {
                continue;
            }
            let link = dir.join(&name);
            if !link.exists() && std::fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink(entry.path(), &link)
                    .with_context(|| format!("linking {} into {}", entry.path().display(), dir.display()))?;
            }
        }
    }
    Ok(())
}

/// Write `<home>/.profile` (the machine's `HOME`), setting the machine's
/// `PATH` again. The daemon runs commands through a login shell, which
/// reads the host's `/etc/profile` first, and that may rebuild `PATH`
/// with `/usr/bin` in it (a Mac's does), where git would be found.
fn write_login_profile(home: &Path) -> Result<()> {
    let profile = home.join(".profile");
    let quoted = path_for(home).replace('\'', r"'\''");
    std::fs::write(&profile, format!("PATH='{quoted}'\nexport PATH\n"))
        .with_context(|| format!("writing {}", profile.display()))
}
