//! A machine's git worktrees, as its daemon lists them (capability
//! `worktrees`): the answer to `ClientMsg::Worktrees` ([`Repository`],
//! [`Worktree`]) and to `ClientMsg::RemoveWorktree` ([`BranchOutcome`]).
//!
//! Every value here is a fact the daemon read on its own machine: a client
//! runs no git to list worktrees, and guesses none of these (D27). Times
//! are milliseconds since 1970; paths are as git names them there
//! (absolute, symbolic links resolved). A worktree git couldn't read is
//! still sent, saying so ([`WorktreeState::Unreadable`]): one worktree's failure
//! never hides another, nor its repository.

use serde::{Deserialize, Serialize};

/// One repository the daemon found under its home, with its worktrees.
/// To a peer of [`crate::WORKTREE_SIZES_SINCE`] or later, only a
/// repository with a linked worktree is sent, and only its linked
/// worktrees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// Its main checkout's folder; a bare repository's own folder.
    pub path: String,
    /// It is a bare repository: it has no main checkout, so no worktree
    /// here is `main`, and every one is a linked worktree.
    pub bare: bool,
    /// The branch every worktree is compared with, as the changes view's
    /// "Branch vs main" picks it: the one `origin/HEAD` names
    /// (`origin/main`), else `main`, else `master`; `None` when the
    /// repository has none of them.
    pub default_branch: Option<String>,
    /// Its worktrees as git lists them: the main checkout first, when it
    /// has one.
    pub worktrees: Vec<Worktree>,
}

/// One worktree of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// Its folder.
    pub path: String,
    /// It is the repository's main checkout, never removed; every other
    /// one is a linked worktree.
    pub main: bool,
    /// What it has checked out.
    pub head: Head,
    /// It is locked: git removes it only when asked twice over, which the
    /// daemon never does.
    pub locked: bool,
    /// Its folder is gone: git still keeps its record.
    pub gone: bool,
    /// When git made it: the birth time of its record's folder in the
    /// repository's `.git/worktrees/`. `None` for a main checkout, and
    /// where the file system keeps no birth time.
    pub made_at: Option<u64>,
    /// What git read there, or why it couldn't.
    pub state: WorktreeState,
    /// The ids of the running terminals whose folder is in it, and in no
    /// worktree inside it.
    pub terminals: Vec<u64>,
    /// The disk everything in its folder uses, build output too, in bytes: its
    /// disk blocks, symbolic links not followed, nothing on another file
    /// system, a file with several names once. `None` in an ask's first list
    /// while the daemon hasn't measured it yet: the list then comes once more,
    /// where `None` says for good that it couldn't be measured (its walk didn't
    /// end in time), or that it stopped being a worktree meanwhile. From
    /// [`crate::WORKTREE_SIZES_SINCE`], in the other side's shape: a peer
    /// of an older version is sent none.
    #[serde(
        default,
        skip_serializing_if = "crate::shape::before_worktree_sizes",
        deserialize_with = "crate::shape::since_worktree_sizes"
    )]
    pub size: Option<u64>,
}

/// What reading a worktree gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorktreeState {
    /// Git read it.
    Read(WorktreeFacts),
    /// Git couldn't read it (a damaged index, a read past its time), and
    /// why in git's words. Nothing is known of what removing it would
    /// lose.
    Unreadable { reason: String },
}

/// What git read of a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeFacts {
    /// When its last commit was made; `None` on a branch with no commit.
    pub last_commit_at: Option<u64>,
    /// What it was compared with, and how far it is from it.
    pub compared_with: ComparedWith,
    /// How many entries `git status` lists (a rename is one); 0 when its
    /// folder is gone.
    pub uncommitted: u32,
}

/// What the daemon compared a worktree with: what its counts are against, and
/// so what a diff of it that shows the same lines starts from. The daemon
/// decides it; a client never works a base out for itself (D27).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparedWith {
    /// The merge base of its commit and the repository's default branch:
    /// `branch` is that branch as [`Repository::default_branch`] names
    /// it, `commit` the merge base's full id, and `counts` are against
    /// them.
    MergeBase { branch: String, commit: String, counts: AgainstDefault },
    /// Its own commit: the repository has no default branch, or the two
    /// share no history. Only what is uncommitted differs.
    Head,
    /// Nothing: it is on a branch with no commit, so everything in it is
    /// new.
    Nothing,
}

impl ComparedWith {
    /// How far it is from the default branch, when it was compared with
    /// one: never zeros for what couldn't be compared.
    pub fn counts(&self) -> Option<AgainstDefault> {
        match self {
            ComparedWith::MergeBase { counts, .. } => Some(*counts),
            ComparedWith::Head | ComparedWith::Nothing => None,
        }
    }
}

/// What a worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Head {
    /// A branch, by its short name (`feat/links`).
    Branch(String),
    /// No branch: this commit, by its full id.
    Detached(String),
}

/// A worktree against its repository's default branch
/// ([`ComparedWith::MergeBase`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgainstDefault {
    /// Commits here the default branch lacks.
    pub ahead: u32,
    /// Commits on the default branch this lacks.
    pub behind: u32,
    /// Files that differ between the merge base and the working tree
    /// (the checked-out commit, when the folder is gone).
    pub files_changed: u32,
    /// Lines added since the merge base.
    pub insertions: u32,
    /// Lines removed since the merge base.
    pub deletions: u32,
}

/// What became of a removed worktree's branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BranchOutcome {
    /// Deleting it wasn't asked for, or the worktree was on no branch.
    NotAsked,
    /// `git branch -d` deleted it.
    Deleted { branch: String },
    /// Git kept it, and why in git's words (it isn't fully merged).
    Kept { branch: String, reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CAPABILITIES, NO_VERSIONS, PROTOCOL_VERSION, RELEASE_SINCE, RESTARTING_SINCE, ServerMsg, WORKTREE_SIZES_SINCE,
        WORKTREES_SINCE, daemon_version, decode_server_on, encode_server_on,
    };

    /// What a daemon says it can do, less `left_out`.
    fn capabilities_without(left_out: &[&str]) -> Vec<String> {
        CAPABILITIES.iter().filter(|c| !left_out.contains(c)).map(|c| c.to_string()).collect()
    }

    #[test]
    fn a_peer_of_the_released_version_before_is_never_sent_the_worktrees_nor_read_as_offering_them() {
        // Version 33 was released without the worktrees, so nothing of
        // them may reach, or be expected of, a peer of 33 or of the number
        // skipped below it: a daemon sends a message only to a client
        // whose version is at least the message's.
        let list =
            ServerMsg::WorktreeList { id: 1, searched_at: 0, cut: false, now: 0, generation: 1, repositories: vec![] };
        let removed = ServerMsg::WorktreeRemoved { id: 2, branch: BranchOutcome::NotAsked, generation: 2 };
        for msg in [list, removed] {
            for peer in [RESTARTING_SINCE, NO_VERSIONS[0], RELEASE_SINCE] {
                assert!(msg.since() > peer, "{msg:?} would be sent to a client of version {peer}");
            }
        }
        // A daemon of 33 says everything but "worktrees", and is read as
        // 33 whatever version the hello it welcomed was in.
        let released = capabilities_without(&["worktrees"]);
        for hello in [RELEASE_SINCE, WORKTREES_SINCE] {
            let speaks = daemon_version(hello, &released);
            assert_eq!(speaks, RELEASE_SINCE);
            assert!(speaks < WORKTREES_SINCE, "a daemon of {RELEASE_SINCE} read as offering the worktrees");
        }
        // No set of capabilities is read as the skipped number, so nothing
        // can come to mean it.
        for left_out in [&["worktrees"][..], &["worktrees", "release"], &["worktrees", "release", "restarting"]] {
            assert!(!NO_VERSIONS.contains(&daemon_version(WORKTREES_SINCE, &capabilities_without(left_out))));
        }
    }

    /// A linked worktree at `path` that git couldn't read, of `size`.
    fn sized(path: &str, size: Option<u64>) -> Worktree {
        Worktree {
            path: path.into(),
            main: false,
            head: Head::Detached("c".into()),
            locked: false,
            gone: false,
            made_at: None,
            state: WorktreeState::Unreadable { reason: "no".into() },
            terminals: vec![],
            size,
        }
    }

    #[test]
    fn a_worktrees_size_is_appended_for_a_peer_of_its_version_and_left_out_for_an_older_one_as_these_bytes() {
        let worktrees = vec![sized("/w", Some(300)), sized("/m", None)];
        let repository = Repository { path: "/r".into(), bare: false, default_branch: None, worktrees };
        let list = ServerMsg::WorktreeList {
            id: 1,
            searched_at: 9,
            cut: false,
            now: 10,
            generation: 11,
            repositories: vec![repository],
        };
        // Channel 0, `WorktreeList` (74), id 1, searched at 9, not cut,
        // now 10, generation 11, one repository: "/r", not bare, no
        // default branch, two worktrees.
        let start = [0, 74, 1, 9, 0, 10, 11, 1, 2, b'/', b'r', 0, 0, 2];
        // Each: its path, linked, detached (1) at "c", not locked, not
        // gone, no made time, unreadable (1): "no"; no terminals.
        let worktree = |name: u8| [2, b'/', name, 0, 1, 1, b'c', 0, 0, 0, 1, 2, b'n', b'o', 0];

        // To a peer of 35, each then with its size: 300 (a varint of two
        // bytes), and none yet.
        let mut with_sizes = start.to_vec();
        with_sizes.extend(worktree(b'w'));
        with_sizes.extend([1, 0xac, 0x02]);
        with_sizes.extend(worktree(b'm'));
        with_sizes.extend([0]);
        assert_eq!(encode_server_on(0, &list, WORKTREE_SIZES_SINCE).unwrap(), with_sizes);
        assert_eq!(decode_server_on(&with_sizes, WORKTREE_SIZES_SINCE).unwrap(), (0, list.clone()));

        // To a peer of 34, exactly what 34 sent: no size at all.
        let mut as_34 = start.to_vec();
        as_34.extend(worktree(b'w'));
        as_34.extend(worktree(b'm'));
        assert_eq!(encode_server_on(0, &list, WORKTREES_SINCE).unwrap(), as_34);
        // And a daemon of 34 is read as sending none.
        let (_, ServerMsg::WorktreeList { repositories, .. }) = decode_server_on(&as_34, WORKTREES_SINCE).unwrap()
        else {
            panic!("not a list")
        };
        assert_eq!(repositories[0].worktrees, [sized("/w", None), sized("/m", None)]);
    }

    #[test]
    fn a_daemon_without_the_sizes_is_read_as_the_version_before() {
        assert!(CAPABILITIES.contains(&"worktree-sizes"));
        // The released daemon of 34 says everything but "worktree-sizes".
        let released = capabilities_without(&["worktree-sizes"]);
        assert_eq!(daemon_version(PROTOCOL_VERSION, &released), WORKTREES_SINCE);
        // The list itself is 34's message still: a peer of 34 is sent it.
        let list =
            ServerMsg::WorktreeList { id: 1, searched_at: 0, cut: false, now: 0, generation: 1, repositories: vec![] };
        assert_eq!(list.since(), WORKTREES_SINCE);
    }
}
