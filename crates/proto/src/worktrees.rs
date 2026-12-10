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

/// One repository the daemon found under its home, with its linked
/// worktrees: only a repository with one is sent.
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
    /// end in time), or that it stopped being a worktree meanwhile.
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
