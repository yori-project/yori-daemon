//! What a `WorktreeList` holds from protocol 35: only what can be cleaned up. A
//! main checkout is never sent, nor a repository with no linked worktree, and
//! each worktree goes with the size on disk the daemon knows of it.

use super::sizes::{Asked, Wanted};
use std::collections::BTreeMap;
use yori_proto::Repository;

/// `repositories` without their main checkouts, and without those left
/// with no worktree. A bare repository's worktrees are all linked ones.
pub(crate) fn only_linked(mut repositories: Vec<Repository>) -> Vec<Repository> {
    for repository in &mut repositories {
        repository.worktrees.retain(|worktree| !worktree.main);
    }
    repositories.retain(|repository| !repository.worktrees.is_empty());
    repositories
}

/// What an ask that listed `repositories` (every one git listed, main
/// checkouts and all) wants the sizes of: their linked worktrees.
pub(crate) fn asked(repositories: &[Repository]) -> Asked {
    let wanted = |repository: &Repository| {
        let linked = repository.worktrees.iter().filter(|worktree| !worktree.main);
        let wanted = linked.map(|worktree| Wanted {
            folder: worktree.path.clone(),
            made_at: worktree.made_at,
            repository: repository.path.clone(),
        });
        wanted.collect::<Vec<_>>()
    };
    Asked {
        repositories: repositories.iter().map(|repository| repository.path.clone()).collect(),
        worktrees: repositories.iter().flat_map(wanted).collect(),
    }
}

/// Give each worktree that has no size yet the one in `sizes`, by folder.
/// The folders still without one: what the daemon has yet to measure.
pub(crate) fn sized(repositories: &mut [Repository], sizes: &BTreeMap<String, u64>) -> Vec<String> {
    let mut lacking = Vec::new();
    for worktree in repositories.iter_mut().flat_map(|repository| &mut repository.worktrees) {
        worktree.size = worktree.size.or_else(|| sizes.get(&worktree.path).copied());
        if worktree.size.is_none() {
            lacking.push(worktree.path.clone());
        }
    }
    lacking
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::{Head, Worktree, WorktreeState};

    fn worktree(path: &str, main: bool) -> Worktree {
        Worktree {
            path: path.into(),
            main,
            head: Head::Branch("b".into()),
            locked: false,
            gone: false,
            made_at: None,
            state: WorktreeState::Unreadable { reason: "not read".into() },
            terminals: Vec::new(),
            size: None,
        }
    }

    fn repository(path: &str, bare: bool, worktrees: Vec<Worktree>) -> Repository {
        Repository { path: path.into(), bare, default_branch: None, worktrees }
    }

    #[test]
    fn a_main_checkout_and_a_repository_with_no_linked_worktree_are_left_out_a_bare_ones_worktrees_kept() {
        let listed = vec![
            repository("/h/api", false, vec![worktree("/h/api", true), worktree("/h/links", false)]),
            repository("/h/web", false, vec![worktree("/h/web", true)]),
            repository("/h/bare.git", true, vec![worktree("/h/from-bare", false)]),
            repository("/h/empty.git", true, vec![]),
        ];
        let cleanable = only_linked(listed);
        let told: Vec<(&str, Vec<&str>)> = cleanable
            .iter()
            .map(|r| (r.path.as_str(), r.worktrees.iter().map(|w| w.path.as_str()).collect()))
            .collect();
        assert_eq!(told, [("/h/api", vec!["/h/links"]), ("/h/bare.git", vec!["/h/from-bare"])]);
    }

    #[test]
    fn an_ask_wants_the_size_of_each_linked_worktree_and_names_every_repository_listed() {
        let mut links = worktree("/h/links", false);
        links.made_at = Some(7);
        let listed = vec![
            repository("/h/api", false, vec![worktree("/h/api", true), links]),
            repository("/h/web", false, vec![worktree("/h/web", true)]),
        ];
        let asked = asked(&listed);
        // One with no linked worktree too: git listed it, so what was
        // kept of a worktree it had is known to be gone.
        assert_eq!(asked.repositories, ["/h/api", "/h/web"]);
        let wanted = Wanted { folder: "/h/links".into(), made_at: Some(7), repository: "/h/api".into() };
        assert_eq!(asked.worktrees, [wanted]);
    }

    #[test]
    fn each_worktree_takes_the_size_known_of_its_folder_and_those_without_one_are_named() {
        let mut listed =
            vec![repository("/h/api", false, vec![worktree("/h/links", false), worktree("/h/typo", false)])];
        let lacking = sized(&mut listed, &BTreeMap::from([("/h/links".to_string(), 19_200_000_000)]));
        assert_eq!(lacking, ["/h/typo"]);
        let sizes = |listed: &[Repository]| listed[0].worktrees.iter().map(|w| w.size).collect::<Vec<_>>();
        assert_eq!(sizes(&listed), [Some(19_200_000_000), None]);
        // Measured since: the one that lacked a size takes it, the other keeps its own.
        let measured = BTreeMap::from([("/h/links".to_string(), 1), ("/h/typo".to_string(), 104_000_000)]);
        assert_eq!(sized(&mut listed, &measured), Vec::<String>::new());
        assert_eq!(sizes(&listed), [Some(19_200_000_000), Some(104_000_000)]);
    }
}
