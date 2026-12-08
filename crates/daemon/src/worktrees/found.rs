//! The folders a search found, sorted before git is asked about any: a linked
//! worktree under the home is found beside its repository's main checkout, and
//! git lists the whole repository from either, so only one folder of each
//! repository is asked about.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What the folders found are now.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Sorted {
    /// One folder of each repository, the first found, in the order found.
    pub one_of_each: Vec<String>,
    /// Those that hold no `.git` any more.
    pub gone: Vec<String>,
}

/// Sort `found` by the repository each folder is a checkout of, as its
/// `.git` says. Reads files; runs nothing.
pub(crate) fn sort(found: Vec<String>) -> Sorted {
    let (mut sorted, mut seen) = (Sorted::default(), BTreeSet::new());
    for folder in found {
        let git = Path::new(&folder).join(".git");
        // Only one seen to be gone: a folder that can't be looked at now
        // (a disk that isn't there for a moment) is still known.
        if let Ok(false) = git.try_exists() {
            sorted.gone.push(folder);
        } else if seen.insert(repository_folder(&git)) {
            sorted.one_of_each.push(folder);
        }
    }
    sorted
}

/// The folder that is the repository a checkout's `.git` belongs to, the
/// same for every checkout of it. A `.git` that can't be followed is its
/// own: git is then asked about its folder, and says.
fn repository_folder(git: &Path) -> PathBuf {
    let followed = named_by(git).map(|named| shared_by(&named).unwrap_or(named));
    followed.unwrap_or_else(|| std::fs::canonicalize(git).unwrap_or_else(|_| git.to_path_buf()))
}

/// The folder a `.git` that is a file names (`gitdir: <folder>`, from the
/// checkout when relative): a linked worktree's record in its repository,
/// or a repository kept apart from its checkout.
fn named_by(git: &Path) -> Option<PathBuf> {
    let named = std::fs::read_to_string(git).ok()?;
    std::fs::canonicalize(git.parent()?.join(named.strip_prefix("gitdir:")?.trim())).ok()
}

/// The repository a linked worktree's record is in: its `commondir` file
/// names it, from the record when relative.
fn shared_by(record: &Path) -> Option<PathBuf> {
    let shared = std::fs::read_to_string(record.join("commondir")).ok()?;
    std::fs::canonicalize(record.join(shared.trim())).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;

    #[test]
    fn every_checkout_of_one_repository_is_one_folder_to_ask_about_and_a_folder_without_git_is_gone() {
        let scratch = Scratch::new();
        let at = |path: &str| scratch.path().join(path).display().to_string();
        // A main checkout with two linked worktrees, as git lays them out.
        scratch.folder("api/.git/worktrees/fix");
        scratch.file("api/.git/worktrees/fix/commondir", "../..\n");
        scratch.file("api-fix/.git", &format!("gitdir: {}\n", at("api/.git/worktrees/fix")));
        scratch.file("api/.git/worktrees/links/commondir", "../..\n");
        scratch.file("links/.git", "gitdir: ../api/.git/worktrees/links\n");
        // A bare repository's worktree, a submodule (a record with no
        // `commondir`), another repository, and a folder emptied since.
        scratch.file("bare.git/worktrees/w/commondir", "../..\n");
        scratch.file("w/.git", &format!("gitdir: {}\n", at("bare.git/worktrees/w")));
        scratch.folder("api/.git/modules/sub");
        scratch.file("api/sub/.git", "gitdir: ../.git/modules/sub\n");
        scratch.folder("web/.git");
        scratch.folder("emptied");
        scratch.file("odd/.git", "not what git writes\n");

        let found = ["api-fix", "api", "links", "w", "api/sub", "web", "emptied", "odd"].map(at).to_vec();
        let sorted = sort(found);
        assert_eq!(sorted.one_of_each, ["api-fix", "w", "api/sub", "web", "odd"].map(at));
        assert_eq!(sorted.gone, [at("emptied")]);
    }
}
