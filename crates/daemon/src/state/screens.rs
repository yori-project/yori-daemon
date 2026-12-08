//! The exited terminals' last screens: one file each, kept,
//! read back, removed and pruned.

use super::{read_state, write_atomic};
use crate::version::STATE_FORMAT;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};

/// The exited terminals' last screens: one file each, written once when the
/// terminal exits and removed with it.
pub fn screens_dir(home: &Path) -> PathBuf {
    home.join("state").join("screens")
}

/// Exited terminal `id`'s last screen.
pub fn screen_file(home: &Path, id: u64) -> PathBuf {
    screens_dir(home).join(format!("{id:016x}.screen"))
}

/// The most of one exited terminal's last screen that is kept.
pub const MAX_SAVED_SCREEN: usize = 1 << 20;

/// Keep exited terminal `id`'s last screen (a redraw: its visible screen),
/// atomically and privately, its format version first. Makes `screens/`
/// (0700) inside `state/` if need be, never `state/` itself.
pub fn save_screen(home: &Path, id: u64, redraw: &[u8]) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    if redraw.len() > MAX_SAVED_SCREEN {
        bail!("its last screen is {} bytes, more than the {MAX_SAVED_SCREEN} kept", redraw.len());
    }
    if !home.join("state").is_dir() {
        bail!("{} is gone, so no screen is kept", home.join("state").display());
    }
    let dir = screens_dir(home);
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(e).with_context(|| format!("making {}", dir.display()));
        }
        _ => {}
    }
    let mut bytes = STATE_FORMAT.to_be_bytes().to_vec();
    bytes.extend(redraw);
    write_atomic(&screen_file(home, id), &bytes)
}

/// Exited terminal `id`'s last screen, if it was kept and can be read.
pub fn load_screen(home: &Path, id: u64) -> Option<Vec<u8>> {
    let (format, rest) = read_state(&screen_file(home, id), (MAX_SAVED_SCREEN + 4) as u64).ok()??;
    (format <= STATE_FORMAT).then_some(rest)
}

/// Exited terminal `id` was removed: its last screen goes too.
pub fn remove_screen(home: &Path, id: u64) {
    let _ = std::fs::remove_file(screen_file(home, id));
}

/// Remove every saved screen but those of `keep` (the exited terminals
/// still listed): the screens of terminals removed while a daemon couldn't
/// remove them.
pub fn prune_screens(home: &Path, keep: &std::collections::BTreeSet<u64>) {
    let Ok(entries) = std::fs::read_dir(screens_dir(home)) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        let id = name.strip_suffix(".screen").and_then(|h| u64::from_str_radix(h, 16).ok());
        if id.is_some_and(|id| !keep.contains(&id)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
