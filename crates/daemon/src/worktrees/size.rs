//! A worktree's size on disk: everything in
//! its folder, build output too, as the disk blocks it uses. Symbolic
//! links are counted as themselves and never followed, nothing on another
//! file system than the folder's is counted or looked in, and a file with
//! several names (hard links) is counted once.

use std::collections::HashSet;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// The unit `st_blocks` counts in, whatever the file system's own block
/// size.
const BLOCK: u64 = 512;

/// The bytes of disk `folder` and everything in it use; 0 when it is gone.
/// What can't be read (another user's folder, a file gone meanwhile) isn't
/// counted. Blocking, and long for a folder of millions of files: it runs
/// on a thread of its own.
pub(crate) fn on_disk(folder: &Path) -> u64 {
    let Ok(root) = std::fs::symlink_metadata(folder) else { return 0 };
    let mut counted = Counted { on: root.dev(), several_names: HashSet::new(), bytes: used(&root) };
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(folder) = waiting.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            // An entry's own metadata: a symbolic link's is the link's.
            let Ok(metadata) = entry.metadata() else { continue };
            if counted.count(&metadata) && metadata.is_dir() {
                waiting.push(entry.path());
            }
        }
    }
    counted.bytes
}

fn used(metadata: &Metadata) -> u64 {
    metadata.blocks().saturating_mul(BLOCK)
}

/// What one measurement has counted so far.
struct Counted {
    /// The file system the worktree's folder is on.
    on: u64,
    /// The files with several names counted already, by file system and
    /// inode.
    several_names: HashSet<(u64, u64)>,
    bytes: u64,
}

impl Counted {
    /// Count one entry, unless it is on another file system or is a file
    /// counted already under another name: whether it was counted.
    fn count(&mut self, metadata: &Metadata) -> bool {
        if metadata.dev() != self.on {
            return false;
        }
        let has_several_names = metadata.nlink() > 1 && !metadata.is_dir();
        if has_several_names && !self.several_names.insert((metadata.dev(), metadata.ino())) {
            return false;
        }
        self.bytes = self.bytes.saturating_add(used(metadata));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;

    /// The disk `path` itself uses.
    fn blocks_of(path: &Path) -> u64 {
        used(&std::fs::symlink_metadata(path).unwrap())
    }

    #[test]
    fn everything_in_the_folder_is_counted_by_the_disk_it_uses_build_output_too() {
        let scratch = Scratch::new();
        let tree = scratch.folder("tree");
        let source = scratch.file("tree/src/main.rs", &"x".repeat(10_000));
        let built = scratch.file("tree/target/debug/app", &"y".repeat(300_000));
        let dependency = scratch.file("tree/node_modules/dep/index.js", "z");
        let folders = ["", "src", "target", "target/debug", "node_modules", "node_modules/dep"];
        let of_folders: u64 = folders.iter().map(|folder| blocks_of(&tree.join(folder))).sum();
        let of_files: u64 = [&source, &built, &dependency].iter().map(|file| blocks_of(file)).sum();
        assert!(of_files >= 310_000, "the disk a file uses is at least its bytes here: {of_files}");
        assert_eq!(on_disk(&tree), of_folders + of_files);
    }

    #[test]
    fn a_file_with_several_names_is_counted_once_and_a_symbolic_link_is_never_followed() {
        let scratch = Scratch::new();
        let tree = scratch.folder("tree");
        let file = scratch.file("tree/one", &"x".repeat(100_000));
        let alone = on_disk(&tree);
        std::fs::hard_link(&file, tree.join("two")).unwrap();
        assert_eq!(on_disk(&tree), alone, "the same file under a second name");

        // A link out of the folder, to far more than is in it, and one
        // back to the folder itself.
        scratch.file("outside/big", &"y".repeat(1_000_000));
        std::os::unix::fs::symlink(scratch.path().join("outside"), tree.join("out")).unwrap();
        std::os::unix::fs::symlink(&tree, tree.join("around")).unwrap();
        let links = blocks_of(&tree.join("out")) + blocks_of(&tree.join("around"));
        assert_eq!(on_disk(&tree), alone + links, "each link as itself, nothing it points at");
    }

    #[test]
    fn a_folder_that_is_gone_uses_nothing_and_nothing_on_another_file_system_is_counted() {
        let scratch = Scratch::new();
        assert_eq!(on_disk(&scratch.path().join("gone")), 0);
        // Stands in for a mount inside the worktree: counted as if the
        // worktree were on another file system than everything in it.
        let file = scratch.file("tree/one", "x");
        let here = std::fs::symlink_metadata(&file).unwrap();
        let mut elsewhere = Counted { on: here.dev() + 1, several_names: HashSet::new(), bytes: 0 };
        assert!(!elsewhere.count(&here));
        assert_eq!(elsewhere.bytes, 0);
    }

    #[test]
    fn a_folder_that_cant_be_read_is_passed_over_and_the_rest_counted() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let tree = scratch.folder("tree");
        scratch.file("tree/open/one", &"x".repeat(100_000));
        let readable = on_disk(&tree);
        scratch.file("tree/closed/secret", &"y".repeat(500_000));
        let closed = tree.join("closed");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let measured = on_disk(&tree);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        // The folder itself is counted; nothing in it can be.
        assert_eq!(measured, readable + blocks_of(&closed));
        assert!(on_disk(&tree) >= measured + 500_000, "open again, what it holds is counted");
    }
}
