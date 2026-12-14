//! A `.tar.gz` archive's files as tree entries: verifies GitHub's downloaded
//! Ghostty archive directly from its tar headers so POSIX execute bits (`755`
//! vs `644`) are checked identically on Windows, macOS and Linux.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};

use crate::tree_hash::{Mode, TreeEntry};

/// Every file inside the `.tar.gz` archive at `archive` (stripping the single
/// top-level folder component GitHub archives wrap the tree in), or why the
/// archive cannot be pinned.
pub fn tree_from_archive(archive: &Path) -> Result<Vec<TreeEntry>, String> {
    let file = File::open(archive).map_err(|e| format!("opening {}: {e}", archive.display()))?;
    let mut tar = Archive::new(GzDecoder::new(file));
    let raw_entries = tar.entries().map_err(|e| format!("reading {}: {e}", archive.display()))?;
    let mut entries = Vec::new();
    for item in raw_entries {
        let entry = item.map_err(|e| format!("reading {}: {e}", archive.display()))?;
        if let Some(tree_entry) = read_entry(entry, archive)? {
            entries.push(tree_entry);
        }
    }
    Ok(entries)
}

fn read_entry<R: std::io::Read>(mut entry: tar::Entry<'_, R>, archive: &Path) -> Result<Option<TreeEntry>, String> {
    let kind = entry.header().entry_type();
    if is_ignored_kind(kind) {
        return Ok(None);
    }
    if !matches!(kind, EntryType::Regular | EntryType::Continuous) {
        let shown = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        return Err(format!("{shown} is neither a plain file nor a folder, which a pinned tree never holds"));
    }
    let rel = strip_top_folder(&entry.path_bytes())?;
    let raw_mode = entry.header().mode().map_err(|e| format!("reading mode in {}: {e}", archive.display()))?;
    let mode = if raw_mode & 0o100 != 0 { Mode::Executable } else { Mode::Plain };
    let mut content = Vec::new();
    entry.read_to_end(&mut content).map_err(|e| format!("reading {}: {e}", archive.display()))?;
    Ok(Some(TreeEntry::new(&rel, mode, &content)?))
}

fn is_ignored_kind(kind: EntryType) -> bool {
    kind.is_dir()
        || kind.is_pax_global_extensions()
        || kind.is_pax_local_extensions()
        || kind.is_gnu_longname()
        || kind.is_gnu_longlink()
}

/// Strip the single leading top-level directory component from a tar path and
/// reject absolute paths, `..` traversal, or empty segments.
fn strip_top_folder(raw: &[u8]) -> Result<Vec<u8>, String> {
    let trimmed = raw.strip_prefix(b"./").unwrap_or(raw);
    if trimmed.starts_with(b"/") {
        return Err(format!("archive path {} is absolute", String::from_utf8_lossy(raw)));
    }
    let Some(slash) = trimmed.iter().position(|&b| b == b'/') else {
        return Err(format!("archive path {} is outside the top folder", String::from_utf8_lossy(raw)));
    };
    let rest = &trimmed[slash + 1..];
    if rest.is_empty() || rest.split(|&b| b == b'/').any(|part| part.is_empty() || part == b"." || part == b"..") {
        return Err(format!("archive path {} is not a clean relative path", String::from_utf8_lossy(raw)));
    }
    Ok(rest.to_vec())
}

#[cfg(test)]
#[path = "tests/tree_from_archive.rs"]
mod tests;
