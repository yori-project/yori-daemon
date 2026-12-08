//! A finished run folder renamed into place under the time it finished, and
//! the old folders of its kind pruned, newest kept.

use super::Kind;
use anyhow::{Context as _, Result, bail};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Rename the finished `stage` to `<id_dir>/<stamp>`, or `<stamp>-1`,
/// `-2`… if a run that finished in the same microsecond got there first.
pub(super) fn publish(stage: &Path, id_dir: &Path, stamp: &str) -> Result<PathBuf> {
    for n in 0..1_000u32 {
        let name = if n == 0 { stamp.to_string() } else { format!("{stamp}-{n}") };
        let dir = id_dir.join(&name);
        // A finished folder is never empty, so renaming onto one fails
        // instead of replacing it.
        match fs::rename(stage, &dir) {
            Ok(()) => return Ok(dir),
            Err(e) if matches!(e.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty) => {}
            Err(e) => return Err(e).with_context(|| format!("renaming {} to {}", stage.display(), dir.display())),
        }
    }
    bail!("no free report folder name for {stamp} in {}", id_dir.display())
}

/// Delete all but the newest `keep` finished folders of `kind` in
/// `id_dir`. Newest by name: the time it was finished, then the collision
/// suffix. Safe to run from several runs at once: it only deletes a folder
/// it saw `keep` newer ones of its kind beside, one already deleted by
/// another is skipped, and a folder `kind` doesn't count (another kind,
/// or one still being written) is never touched.
pub(super) fn prune(id_dir: &Path, kind: Kind, keep: usize) {
    let Ok(entries) = fs::read_dir(id_dir) else { return };
    let mut runs: Vec<((String, u32), PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && kind.counts(&e.path()))
        .filter_map(|e| Some((report_order(e.file_name().to_str()?)?, e.path())))
        .collect();
    runs.sort();
    let old = runs.len().saturating_sub(keep);
    for (_, path) in runs.into_iter().take(old) {
        let _ = fs::remove_dir_all(&path);
    }
}

/// `20261103T142501.123456Z` or `20261103T142501.123456Z-2`, as a sort
/// key; anything else (`.writing-…`) isn't a run's folder.
pub(super) fn report_order(name: &str) -> Option<(String, u32)> {
    let (stamp, n) = match name.split_once('-') {
        Some((stamp, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (stamp, n.parse().ok()?),
        Some(_) => return None,
        None => (name, 0),
    };
    let b = stamp.as_bytes();
    let shaped = b.len() == 23
        && b[8] == b'T'
        && b[15] == b'.'
        && b[22] == b'Z'
        && b.iter().enumerate().all(|(i, c)| matches!(i, 8 | 15 | 22) || c.is_ascii_digit());
    shaped.then(|| (stamp.to_string(), n))
}
