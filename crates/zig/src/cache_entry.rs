//! How anything enters a cache (a library, a source tree, a Zig): made in
//! a work folder of its own beside the entry, under the entry's lock, and
//! renamed into place whole. A finished entry is never changed, so a build
//! never takes half of one, and two builds at once never break each other.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

/// Where caches live: `${XDG_CACHE_HOME:-~/.cache}`, or on Windows
/// `%LOCALAPPDATA%` (falling back to `%USERPROFILE%\.cache`).
pub fn cache_home() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(home).join(".cache"));
    }
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()) {
            return Ok(PathBuf::from(local));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|d| !d.is_empty()) {
            return Ok(PathBuf::from(profile).join(".cache"));
        }
    }
    Err("neither XDG_CACHE_HOME nor HOME is set, so there is no cache folder".into())
}

/// Take the lock at `path`, waiting for whoever holds it; it is held until
/// the file returned is dropped.
pub fn locked(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let lock = File::create(path).map_err(|e| format!("creating {}: {e}", path.display()))?;
    lock.lock().map_err(|e| format!("locking {}: {e}", path.display()))?;
    Ok(lock)
}

/// A new, empty work folder `.<name>.<kind>-<pid>` in `parent`. Called with
/// the entry's lock held, so any other such folder of the entry is one a
/// killed run left, and is removed first.
pub fn work_folder(parent: &Path, name: &str, kind: &str) -> Result<PathBuf, String> {
    let prefix = format!(".{name}.{kind}-");
    if let Ok(listing) = fs::read_dir(parent) {
        for item in listing.flatten() {
            if item.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_dir_all(item.path());
            }
        }
    }
    let work = parent.join(format!("{prefix}{}", std::process::id()));
    fs::create_dir_all(&work).map_err(|e| format!("creating {}: {e}", work.display()))?;
    Ok(work)
}

/// Rename `work` to `entry`. An entry already there and `finished` counts
/// as done (on a file system where the lock doesn't hold, whoever got there
/// first made the same thing); one left unfinished is replaced.
pub fn rename_into_place(work: &Path, entry: &Path, finished: impl Fn(&Path) -> bool) -> Result<(), String> {
    if entry.exists() && !finished(entry) {
        let _ = fs::remove_dir_all(entry);
    }
    if let Err(e) = fs::rename(work, entry) {
        let _ = fs::remove_dir_all(work);
        if finished(entry) {
            return Ok(());
        }
        return Err(format!("moving {} into {}: {e}", work.display(), entry.display()));
    }
    Ok(())
}
