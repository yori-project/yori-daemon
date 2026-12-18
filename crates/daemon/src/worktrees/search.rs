//! The search of the home for repositories: a walk of
//! folders only, no git. It stops at a repository (a folder holding
//! `.git`) and never looks inside one: linked worktrees are found by
//! asking git, wherever they are. Hidden folders, symbolic links and the
//! folders build tools fill are passed over, and so is a folder on
//! another file system than the home's (a network mount that no longer
//! answers would hold the search for ever). It is
//! bounded by how many folders it looks at and how many repositories it
//! finds, never by depth.

use crate::settings::Worktrees;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// The whole policy kept with the search, including the home it refers to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Scope {
    home: PathBuf,
    folders: Worktrees,
}

impl Scope {
    pub(crate) fn new(home: PathBuf, folders: Worktrees) -> Self {
        // Git names worktrees under the physical home (for example, a
        // system temporary directory can itself be a symbolic link).
        let home = std::fs::canonicalize(&home).unwrap_or(home);
        Self { home, folders }
    }

    /// Git may report links outside every search root, even outside home.
    pub(crate) fn excluded(&self, path: &Path) -> bool {
        path.strip_prefix(&self.home).is_ok_and(|relative| self.folders.excluded(relative))
    }

    fn visit(&self, folder: &Path) -> bool {
        let relative = folder.strip_prefix(&self.home).expect("walking from home");
        !self.folders.excluded(relative) && (self.folders.under_root(relative) || self.folders.leads_to_root(relative))
    }

    fn eligible(&self, folder: &Path) -> bool {
        self.folders.under_root(folder.strip_prefix(&self.home).expect("walking from home"))
    }
}

/// The most folders one search looks at.
pub(crate) const MAX_FOLDERS: usize = 100_000;
/// The most repositories one search finds.
pub(crate) const MAX_REPOSITORIES: usize = 500;

/// Folders never looked in, whatever holds them: what package managers
/// and build tools fill, where no one keeps a repository of their own.
const SKIPPED: [&str; 2] = ["node_modules", "target"];

/// What makes a folder a repository: a main checkout's is a folder, a
/// linked worktree's a file.
const GIT: &str = ".git";

/// How far one search goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    /// The most folders it looks at, the home among them.
    pub folders: usize,
    /// The most repositories it finds.
    pub repositories: usize,
}

impl Bounds {
    /// What every daemon searches within.
    pub(crate) const REAL: Bounds = Bounds { folders: MAX_FOLDERS, repositories: MAX_REPOSITORIES };
}

/// What one search found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The folders holding `.git`, by path.
    pub repositories: Vec<String>,
    /// It stopped at one of its bounds with folders left to look at.
    pub cut: bool,
}

/// Search the selected folders nearest first, so what a bound
/// cuts off is the deepest. Blocking: it runs on a thread of its own.
pub(crate) fn search(scope: &Scope, bounds: Bounds) -> Found {
    walk(scope, bounds, |folder| Some(std::fs::symlink_metadata(folder).ok()?.dev()))
}

/// [`search`], told how to read the id of the file system a folder is on
/// (`None`: it can't be read).
fn walk(scope: &Scope, bounds: Bounds, device_of: impl Fn(&Path) -> Option<u64>) -> Found {
    let mut found = Found { repositories: Vec::new(), cut: false };
    let home = &scope.home;
    if !scope.visit(home) {
        return found;
    }
    let home_is_on = device_of(home);
    let mut waiting = VecDeque::from([home.to_path_buf()]);
    // How many more folders may join those waiting: the home is the first
    // it looks at.
    let mut room = bounds.folders.saturating_sub(1);
    while let Some(folder) = waiting.pop_front() {
        match look_at(&folder) {
            Looked::Repository if !scope.eligible(&folder) => continue,
            Looked::Repository if found.repositories.len() == bounds.repositories => {
                found.cut = true;
                break;
            }
            Looked::Repository => found.repositories.extend(folder.to_str().map(str::to_string)),
            Looked::Folders(mut inside) => {
                inside.retain(|folder| scope.visit(folder) && device_of(folder) == home_is_on);
                found.cut |= inside.len() > room;
                let joining = inside.len().min(room);
                room -= joining;
                waiting.extend(inside.into_iter().take(joining));
            }
        }
    }
    found.repositories.sort();
    found
}

/// What looking at one folder shows.
enum Looked {
    /// It holds `.git`: nothing inside it is looked at.
    Repository,
    /// The folders inside it to look at next.
    Folders(Vec<PathBuf>),
}

/// A folder that can't be read (another user's, gone meanwhile) holds
/// nothing to look at.
fn look_at(folder: &Path) -> Looked {
    let Ok(entries) = std::fs::read_dir(folder) else { return Looked::Folders(Vec::new()) };
    let mut inside = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == GIT {
            return Looked::Repository;
        }
        // A symbolic link's own type is never a folder's: it isn't followed.
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        // A name that isn't UTF-8 can't be told to a client.
        let Some(name) = name.to_str() else { continue };
        if is_folder && !name.starts_with('.') && !SKIPPED.contains(&name) {
            inside.push(entry.path());
        }
    }
    Looked::Folders(inside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;

    fn scope(home: &Scratch) -> Scope {
        Scope::new(home.path().to_owned(), Worktrees::default())
    }

    fn found_in(home: &Scratch, bounds: Bounds) -> (Vec<String>, bool) {
        let found = search(&scope(home), bounds);
        let home = format!("{}/", home.path().display());
        let names = found.repositories.iter().map(|r| r.strip_prefix(&home).unwrap().to_string()).collect();
        (names, found.cut)
    }

    #[test]
    fn it_finds_every_folder_holding_git_at_any_depth_and_looks_in_none_of_them() {
        let home = Scratch::new();
        for folder in ["api/.git", "work/deep/a/b/c/d/e/f/site/.git", "api/vendor/lib/.git", "notes/plain"] {
            home.folder(folder);
        }
        // A linked worktree's `.git` is a file.
        home.file("api-links/.git", "gitdir: elsewhere\n");
        let (found, cut) = found_in(&home, Bounds::REAL);
        assert_eq!(found, ["api", "api-links", "work/deep/a/b/c/d/e/f/site"], "never api/vendor/lib, inside api");
        assert!(!cut);
    }

    #[test]
    fn it_passes_over_hidden_folders_symbolic_links_and_build_folders() {
        let home = Scratch::new();
        for folder in
            [".cache/tool/.git", "web/node_modules/dep/.git", "web/src", "engine/target/package/.git", "real/.git"]
        {
            home.folder(folder);
        }
        std::os::unix::fs::symlink(home.path().join("real"), home.path().join("link")).unwrap();
        std::os::unix::fs::symlink(home.path(), home.path().join("web/src/around")).unwrap();
        let (found, cut) = found_in(&home, Bounds::REAL);
        assert_eq!(found, ["real"]);
        assert!(!cut);
    }

    #[test]
    fn exclusions_match_gits_resolved_paths_when_the_home_has_an_alias() {
        let scratch = Scratch::new();
        let home = scratch.folder("actual");
        let alias = scratch.path().join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        let scope = Scope::new(alias, Worktrees::default());
        assert!(scope.excluded(&home.join("Desktop/topic")));
        assert!(!scope.excluded(&home.join("projects/Desktop/topic")));
    }

    #[test]
    fn personal_folders_are_pruned_before_the_device_check_only_at_home() {
        let home = Scratch::new();
        let personal = ["Desktop", "Downloads", "Photos", "Pictures", "Music", "Movies", "Videos", "Library"];
        for folder in personal {
            home.folder(&format!("{folder}/private/.git"));
        }
        home.folder("Documents/Photos/.git");
        home.folder("DesktopTools/.git");
        let found = walk(&scope(&home), Bounds { folders: 4, repositories: 2 }, |folder| {
            let relative = folder.strip_prefix(home.path()).unwrap();
            assert!(!personal.iter().any(|name| relative.starts_with(name)));
            Some(1)
        });
        let wanted = ["DesktopTools", "Documents/Photos"].map(|path| home.path().join(path).display().to_string());
        assert_eq!(found.repositories, wanted);
        assert!(!found.cut);
    }

    #[test]
    fn roots_share_the_walk_and_cannot_bypass_checkout_or_symlink_boundaries() {
        let home = Scratch::new();
        for path in
            ["earlier/.git", "work/code/api/.git", "work/extra/.git", "other/.git", "outer/.git", "outer/sub/.git"]
        {
            home.folder(path);
        }
        std::os::unix::fs::symlink(home.path().join("other"), home.path().join("via")).unwrap();
        let (settings, warnings) = crate::settings::Settings::parse(
            "[worktrees]\nroots = ['work/code', './work/code/api', 'via', 'outer/sub', 'absent']",
        );
        assert!(warnings.is_empty());
        let scope = Scope::new(home.path().to_owned(), settings.worktrees);
        let found = search(&scope, Bounds::REAL);
        assert_eq!(found.repositories, [home.path().join("work/code/api").display().to_string()]);
    }

    #[test]
    fn a_folder_on_another_file_system_than_the_homes_isnt_walked() {
        let home = Scratch::new();
        for folder in ["here/api/.git", "mount/far/.git", "here/deep/mount/.git", "odd/.git"] {
            home.folder(folder);
        }
        // Stands in for the file systems: every folder called `mount` is
        // one of its own, with everything in it; `odd`'s can't be read.
        let device_of = |folder: &Path| match folder.file_name()?.to_str()? {
            "mount" => Some(2),
            "odd" => None,
            _ => Some(1),
        };
        let found = walk(&scope(&home), Bounds::REAL, device_of);
        assert_eq!(found.repositories, [home.path().join("here/api").display().to_string()]);
        assert!(!found.cut);
        // The real ids: one file system here, so everything is found.
        assert_eq!(search(&scope(&home), Bounds::REAL).repositories.len(), 4);
    }

    #[test]
    fn a_home_that_is_a_repository_is_the_only_one_found() {
        let home = Scratch::new();
        home.folder(".git");
        home.folder("inside/.git");
        let found = search(&scope(&home), Bounds::REAL);
        assert_eq!(found.repositories, [home.path().display().to_string()]);
    }

    #[test]
    fn it_stops_at_its_most_repositories_and_says_it_was_cut() {
        let home = Scratch::new();
        for n in 0..8 {
            home.folder(&format!("repo-{n}/.git"));
        }
        let (found, cut) = found_in(&home, Bounds { folders: 1000, repositories: 5 });
        assert_eq!(found.len(), 5);
        assert!(cut);
        // Exactly at the bound nothing was left out.
        let (found, cut) = found_in(&home, Bounds { folders: 1000, repositories: 8 });
        assert_eq!((found.len(), cut), (8, false));
    }

    #[test]
    fn it_stops_at_its_most_folders_nearest_first_and_says_it_was_cut() {
        let home = Scratch::new();
        home.folder("near/.git");
        // A chain 60 folders deep with a repository at its end.
        let chain: String = (0..60).map(|n| format!("d{n}/")).collect();
        home.folder(&format!("{chain}far/.git"));
        let (found, cut) = found_in(&home, Bounds { folders: 50, repositories: 5 });
        assert_eq!(found, ["near"], "the far one is past the 50th folder");
        assert!(cut);
        // The home, `near`, the chain's 60 and `far`: 63 folders.
        let (found, cut) = found_in(&home, Bounds { folders: 63, repositories: 5 });
        assert_eq!((found.len(), cut), (2, false));
    }

    #[test]
    fn a_wide_folder_never_queues_more_than_the_search_may_look_at() {
        let home = Scratch::new();
        for n in 0..30 {
            home.folder(&format!("wide/f{n:02}/.git"));
        }
        let (found, cut) = found_in(&home, Bounds { folders: 10, repositories: 100 });
        // The home, `wide`, and eight of the thirty.
        assert_eq!(found.len(), 8);
        assert!(cut);
    }
}
