//! A daemon's state kept private: its files and folders readable by its owner
//! alone.

use super::Machine;
use anyhow::{Context as _, Result, bail};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a temp file may stand before it counts as left. A daemon
/// writes its state in the background just after a change, through a temp
/// file it renames into place, and removes the temp file if the write fails:
/// one seen mid-write is gone within moments, one still there after this was
/// left.
const WRITE_IN_FLIGHT: Duration = Duration::from_secs(2);

/// How often a temp file is looked at again while a write may be in flight.
const WRITE_LOOKS: Duration = Duration::from_millis(20);

impl Machine {
    /// Its home and `state/` folder are private (0700) and so is every
    /// file in `state/` (0600), with no temp file left from a write; and so
    /// are its identity files: `device.key` (made on its first
    /// start) and `trust.json` (once something is trusted), 0600.
    pub async fn keeps_its_state_private(&self) -> Result<()> {
        let what = "keeps its state, key and trust store private (0700 folders, 0600 files, no temp files)";
        let home = self.0.home.clone();
        let checking = async { tokio::task::spawn_blocking(move || private_state(&home)).await? };
        self.0.steps.record(&self.0.name, what.to_string(), checking).await
    }
}

/// The home and its identity files are private, and `home/state` is 0700
/// and holds only files that are 0600, none of them a temp file left from a
/// write.
fn private_state(home: &Path) -> Result<()> {
    private_home(home)?;
    private_state_folder(&home.join("state"))
}

/// `home` is 0700, its identity files 0600, and no write of one left its
/// temp file.
fn private_home(home: &Path) -> Result<()> {
    has_mode(home, 0o700)?;
    for (file, required) in [("device.key", true), ("trust.json", false), ("trust-aside.json", false)] {
        let path = home.join(file);
        if path.exists() {
            has_mode(&path, 0o600)?;
        } else if required {
            bail!("{} has no {file}", home.display());
        }
    }
    for entry in std::fs::read_dir(home)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let identity_temp = [".device.key.", ".trust.json.", ".trust-aside.json."].iter().any(|t| name.starts_with(t));
        if identity_temp && name.ends_with(".tmp") && left_after_any_write(&entry.path()) {
            bail!("a temp file was left in {}: {name}", home.display());
        }
    }
    Ok(())
}

/// `dir` and its folders (`screens/`) are 0700, every file in them is 0600
/// with no temp file left, and it holds `sessions.state`.
fn private_state_folder(dir: &Path) -> Result<()> {
    has_mode(dir, 0o700)?;
    let mut files = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder)? {
            match private_entry(&folder, &entry?)? {
                StateEntry::Folder(path) => folders.push(path),
                StateEntry::File(name) => files.push(name),
                StateEntry::WriteInFlight => {}
            }
        }
    }
    if !files.iter().any(|f| f == "sessions.state") {
        bail!("{} has no sessions.state: {files:?}", dir.display());
    }
    Ok(())
}

/// One private entry of the state folder.
enum StateEntry {
    /// A 0700 folder, to look into.
    Folder(PathBuf),
    /// A 0600 file, by its name.
    File(String),
    /// A temp file a write in flight renamed away.
    WriteInFlight,
}

/// `entry` of `folder` as a private entry, or why it isn't one.
fn private_entry(folder: &Path, entry: &std::fs::DirEntry) -> Result<StateEntry> {
    let name = entry.file_name().to_string_lossy().into_owned();
    // Before its metadata: a write in flight may rename it away.
    if name.ends_with(".tmp") {
        if left_after_any_write(&entry.path()) {
            bail!("a temp file was left in {}: {name}", folder.display());
        }
        return Ok(StateEntry::WriteInFlight);
    }
    let meta = entry.metadata()?;
    let mode = meta.permissions().mode() & 0o777;
    let (private, found) =
        if meta.is_dir() { (0o700, StateEntry::Folder(entry.path())) } else { (0o600, StateEntry::File(name.clone())) };
    if mode != private {
        bail!("{}/{name} is {mode:o}, not {private:o}", folder.display());
    }
    Ok(found)
}

/// `path` has exactly the permission bits `private`.
fn has_mode(path: &Path, private: u32) -> Result<()> {
    let mode =
        std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?.permissions().mode() & 0o777;
    if mode != private {
        bail!("{} is {mode:o}, not {private:o}", path.display());
    }
    Ok(())
}

/// Whether the temp file at `path` is still there once any write in flight
/// would have renamed it into place ([`WRITE_IN_FLIGHT`]).
fn left_after_any_write(path: &Path) -> bool {
    let since = Instant::now();
    while path.exists() {
        if since.elapsed() >= WRITE_IN_FLIGHT {
            return true;
        }
        std::thread::sleep(WRITE_LOOKS);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A private home with its key and a written `state/sessions.state`.
    fn private_home(label: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("yori-private-state-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("state")).unwrap();
        for folder in [home.clone(), home.join("state")] {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for file in [home.join("device.key"), home.join("state/sessions.state")] {
            std::fs::write(&file, "x").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        home
    }

    #[test]
    fn a_write_in_flight_is_no_temp_file_left() {
        let home = private_home("in-flight");
        let tmp = home.join("state/.sessions.state.4242.tmp");
        std::fs::write(&tmp, "y").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).unwrap();
        // The daemon renames it into place a moment after the check looks.
        let renaming = {
            let (tmp, to) = (tmp.clone(), home.join("state/sessions.state"));
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                std::fs::rename(tmp, to).unwrap();
            })
        };
        let checked = private_state(&home);
        renaming.join().unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        checked.unwrap();
    }

    #[test]
    fn a_temp_file_that_stays_is_left() {
        let home = private_home("left");
        let tmp = home.join("state/.sessions.state.4242.tmp");
        std::fs::write(&tmp, "y").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).unwrap();
        let checked = private_state(&home);
        std::fs::remove_dir_all(&home).unwrap();
        let why = checked.unwrap_err().to_string();
        assert!(why.contains("a temp file was left") && why.contains(".sessions.state.4242.tmp"), "{why}");
    }
}
