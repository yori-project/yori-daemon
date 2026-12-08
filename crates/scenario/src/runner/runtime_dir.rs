//! The real runtime folder, checked before and after runs: whatever a run
//! added there under `yori` names is a leak out of its scratch root.

use std::path::{Path, PathBuf};

/// The user's real runtime folder: `XDG_RUNTIME_DIR`, else
/// `/run/user/<uid>`, if it is there. Scenario machines keep it for their
/// systemd user manager but never put anything of Yori's in it: puts go to
/// their scratch homes (`yori_proto::test_started::PUT_BASE_VAR`).
pub fn real_runtime_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
        // SAFETY: geteuid can't fail and has no memory effects.
        PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() }))
    });
    dir.is_dir().then_some(dir)
}

/// Everything under `runtime`'s `yori-*` folders (a put's `yori-<uid>/put/…`),
/// at most 4 levels down and 10 000 entries: what a run must not add to.
pub fn yori_entries(runtime: &Path) -> std::collections::BTreeSet<PathBuf> {
    fn walk(dir: &Path, depth: usize, seen: &mut std::collections::BTreeSet<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            if seen.len() >= 10_000 {
                return;
            }
            let path = entry.path();
            seen.insert(path.clone());
            // Never through a symlink.
            if depth < 4 && entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&path, depth + 1, seen);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(runtime) else { return seen };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("yori-") {
            seen.insert(entry.path());
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path(), 1, &mut seen);
            }
        }
    }
    seen
}

/// What appeared in `runtime`'s `yori-*` folders since `before` was taken
/// with [`yori_entries`]: a run that made any of it fails.
pub fn added_to_runtime(runtime: &Path, before: &std::collections::BTreeSet<PathBuf>) -> Vec<PathBuf> {
    yori_entries(runtime).difference(before).cloned().collect()
}
