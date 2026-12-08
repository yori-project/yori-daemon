//! The SHA-256 of a source tree's content: what `GHOSTTY_TREE_SHA256` pins. It
//! is the SHA-256 of one line per file, `<mode> <SHA-256 of the file's bytes>
//! <path>\n`, in the order of the paths' bytes. Whoever reads the tree (a
//! folder, or a commit's objects) hands its files here in any order.

use crate::sha256::Sha256Stream;

/// A file's mode, as git keeps it: whether its owner may run it.
#[derive(Clone, Copy)]
pub enum Mode {
    /// git's `100644`.
    Plain,
    /// git's `100755`.
    Executable,
}

/// One file of a tree, its bytes already hashed.
pub struct TreeEntry {
    /// Relative, its parts joined by `/`.
    pub path: String,
    mode: Mode,
    content_sha256: String,
}

impl TreeEntry {
    /// The entry for the file at `path` (relative, `/`-joined bytes), or
    /// why the tree can't be pinned: a path that isn't UTF-8 or holds a
    /// newline would make the lines ambiguous.
    pub fn new(path: &[u8], mode: Mode, content: &[u8]) -> Result<TreeEntry, String> {
        let shown = String::from_utf8_lossy(path);
        let path = String::from_utf8(path.to_vec()).map_err(|_| format!("the path {shown} isn't UTF-8"))?;
        if path.contains('\n') {
            return Err(format!("the path {shown:?} holds a newline"));
        }
        Ok(TreeEntry { path, mode, content_sha256: sha256_hex(content) })
    }
}

/// The tree's SHA-256. Sorted here by the paths' bytes, never by Rust's
/// `Path` order, which compares part by part and would put `a/b` before
/// `a-b`.
pub fn tree_sha256(mut entries: Vec<TreeEntry>) -> String {
    entries.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut lines = String::new();
    for entry in &entries {
        let mode = match entry.mode {
            Mode::Plain => "644",
            Mode::Executable => "755",
        };
        lines.push_str(&format!("{mode} {} {}\n", entry.content_sha256, entry.path));
    }
    sha256_hex(lines.as_bytes())
}

/// The SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    let mut stream = Sha256Stream::default();
    stream.update(bytes);
    stream.finish()
}

#[cfg(test)]
#[path = "tests/tree_hash.rs"]
mod tests;
