//! What a delete never removes, whoever asks: the user's home, the daemon's
//! own home, and every folder either is in.

use super::target::FileId;
use anyhow::{Result, bail};
use rustix::fs;
use std::path::{Path, PathBuf};

/// The folders a delete refuses, by path and by which folder each is. The
/// path alone isn't enough: a file system that ignores case, or a second
/// mount, gives one folder other names.
pub(super) struct Protected {
    paths: Vec<PathBuf>,
    ids: Vec<FileId>,
}

impl Protected {
    /// `homes` (the user's, and the daemon's own if it has one) and every
    /// folder above each, both as given and with symlinks followed.
    pub(super) fn holding<'a>(homes: impl IntoIterator<Item = &'a Path>) -> Protected {
        let mut paths = vec![PathBuf::from("/")];
        for home in homes {
            let followed = std::fs::canonicalize(home).ok();
            let given = std::iter::once(home.to_path_buf());
            for path in given.chain(followed) {
                paths.extend(path.ancestors().map(Path::to_path_buf));
            }
        }
        paths.sort();
        paths.dedup();
        // Each symlink on the way too: without it the home is out of reach.
        let ids =
            paths.iter().flat_map(|path| [fs::lstat(path), fs::stat(path)]).flatten().map(|st| (&st).into()).collect();
        Protected { paths, ids }
    }

    /// Refuse if what is at `path`, which is `id`, is protected.
    pub(super) fn refuse(&self, path: &Path, id: FileId) -> Result<()> {
        if self.ids.contains(&id) || self.paths.iter().any(|protected| protected == path) {
            bail!("refusing to delete {}: your home folder or Yori's is there", path.display());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::scratch;
    use super::*;

    fn id_of(path: &Path) -> FileId {
        (&fs::stat(path).unwrap()).into()
    }

    /// As on a file system that ignores case, where `/Users/Kai` is
    /// `/Users/kai`: another path to the same folder.
    #[test]
    fn a_home_under_another_name_is_still_the_home() {
        let dir = scratch();
        let (home, other) = (dir.join("kai"), dir.join("other"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&other).unwrap();
        let protected = Protected::holding([home.as_path()]);
        let spelled_otherwise = dir.join("KAI");
        assert!(protected.refuse(&spelled_otherwise, id_of(&home)).is_err());
        assert!(protected.refuse(&spelled_otherwise, id_of(&dir)).is_err(), "nor the folder it is in");
        assert!(protected.refuse(&other, id_of(&other)).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
