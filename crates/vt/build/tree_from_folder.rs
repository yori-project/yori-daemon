//! A folder's files as tree entries: the reader for an unpacked download
//! or a local copy of Ghostty's source.

use std::fs;
use std::path::Path;

use crate::tree_hash::{Mode, TreeEntry};

/// Every file under `root`, or why the tree can't be pinned: git keeps
/// only plain files, so a link or any other kind of entry refuses it.
/// Folders count only through their files, as git keeps no empty ones.
pub fn tree_from_folder(root: &Path) -> Result<Vec<TreeEntry>, String> {
    let mut entries = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let listing = fs::read_dir(&folder).map_err(|e| format!("reading {}: {e}", folder.display()))?;
        for item in listing {
            let path = item.map_err(|e| format!("reading {}: {e}", folder.display()))?.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
            if meta.is_dir() {
                folders.push(path);
            } else if meta.is_file() {
                let content = fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
                entries.push(TreeEntry::new(&relative(root, &path), mode(&meta), &content)?);
            } else {
                return Err(format!(
                    "{} is neither a plain file nor a folder, which a pinned tree never holds",
                    path.display()
                ));
            }
        }
    }
    Ok(entries)
}

/// `path` below `root`, its parts joined by `/` whatever the system.
fn relative(root: &Path, path: &Path) -> Vec<u8> {
    let below = path.strip_prefix(root).expect("a path found under the root");
    let parts: Vec<&[u8]> = below.iter().map(|part| part.as_encoded_bytes()).collect();
    parts.join(&b'/')
}

#[cfg(unix)]
fn mode(meta: &fs::Metadata) -> Mode {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o100 != 0 { Mode::Executable } else { Mode::Plain }
}

// Elsewhere no file says whether it runs, so a tree with executables
// doesn't match its pin there and is refused, naming both SHA-256s.
#[cfg(not(unix))]
fn mode(_: &fs::Metadata) -> Mode {
    Mode::Plain
}

#[cfg(test)]
#[path = "tests/tree_from_folder.rs"]
mod tests;
