//! Which terminals work in which worktree: a fact only the
//! daemon has, since it alone knows every terminal's folder.

use std::path::{Path, PathBuf};
use yori_proto::Repository;

/// A running terminal and the folder its listing says.
pub(crate) struct Working {
    pub terminal: u64,
    pub folder: PathBuf,
}

/// Give each terminal to the worktree its folder is in: the innermost,
/// where one worktree's folder holds another's. Folders are compared as
/// git names worktrees', symbolic links resolved. Blocking: it reads the
/// file system.
pub(crate) fn place(working: Vec<Working>, repositories: &mut [Repository]) {
    for Working { terminal, folder } in working {
        let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
        let worktrees = repositories.iter_mut().flat_map(|repository| &mut repository.worktrees);
        let inside = worktrees.filter(|worktree| folder.starts_with(&worktree.path));
        if let Some(innermost) = inside.max_by_key(|worktree| Path::new(&worktree.path).components().count()) {
            innermost.terminals.push(terminal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::{Head, Worktree, WorktreeState};

    fn worktree(path: &str) -> Worktree {
        Worktree {
            path: path.into(),
            main: false,
            head: Head::Branch("b".into()),
            locked: false,
            gone: false,
            made_at: None,
            state: WorktreeState::Unreadable { reason: "not read".into() },
            terminals: Vec::new(),
            size: None,
        }
    }

    #[test]
    fn a_terminal_is_in_the_innermost_worktree_its_folder_is_in_and_in_none_by_a_shared_start_of_a_name() {
        // Nothing here exists, so each folder is compared as written.
        let paths = ["/gone/api", "/gone/api/.trees/fix", "/gone/api-links"];
        let worktrees = paths.iter().map(|path| worktree(path)).collect();
        let mut repositories =
            vec![Repository { path: "/gone/api".into(), bare: false, default_branch: None, worktrees }];
        let folders = ["/gone/api/src", "/gone/api/.trees/fix", "/gone/api-links/docs", "/gone/api-other", "/gone"];
        let working = folders.iter().zip(1..).map(|(folder, terminal)| Working { terminal, folder: folder.into() });
        place(working.collect(), &mut repositories);
        let placed: Vec<&[u64]> = repositories[0].worktrees.iter().map(|w| w.terminals.as_slice()).collect();
        assert_eq!(placed, [&[1][..], &[2], &[3]], "4 and 5 are in no worktree");
    }
}
