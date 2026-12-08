//! Paths some file systems can't hold as they are, so an archive unpacked
//! there would never match the pin: a name that isn't ASCII (macOS may change
//! how its accents are encoded), and two paths that differ only in case (on a
//! file system that ignores case, the default on macOS, the second lands in the
//! first).

use std::collections::HashMap;

use crate::tree_hash::TreeEntry;

/// Refuse a tree with a path that isn't ASCII, or with two paths, or two
/// folders on the way to them, that differ only in case.
pub fn refuse_unportable_paths(entries: &[TreeEntry]) -> Result<(), String> {
    let mut by_folded: HashMap<String, &str> = HashMap::new();
    for entry in entries {
        if !entry.path.is_ascii() {
            return Err(format!("{} isn't an ASCII path, which some file systems store differently", entry.path));
        }
        for path in folders_and_path(&entry.path) {
            let held = *by_folded.entry(path.to_ascii_lowercase()).or_insert(path);
            if held != path {
                return Err(format!(
                    "{held} and {path} differ only in case, so a file system that ignores case holds one of them"
                ));
            }
        }
    }
    Ok(())
}

/// `a`, `a/b` and `a/b/c` for `a/b/c`.
fn folders_and_path(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(index, _)| &path[..index]).chain([path])
}

#[cfg(test)]
mod tests;
