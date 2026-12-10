//! A machine's git worktrees, as its daemon lists them.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// One repository the daemon found under its home, with its worktrees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub path: String,
    pub bare: bool,
    pub default_branch: Option<String>,
    pub worktrees: Vec<Worktree>,
}

/// One worktree of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: String,
    pub main: bool,
    pub head: Head,
    pub locked: bool,
    pub gone: bool,
    pub made_at: Option<u64>,
    pub state: WorktreeState,
    pub terminals: Vec<u64>,
    pub size: Option<u64>,
}

/// What reading a worktree gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorktreeState {
    Read(WorktreeFacts),
    Unreadable { reason: String },
}

/// What git read of a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeFacts {
    pub last_commit_at: Option<u64>,
    pub compared_with: ComparedWith,
    pub uncommitted: u32,
}

/// What the daemon compared a worktree with: what its counts are against, and
/// so what a diff of it that shows the same lines starts from. The daemon
/// decides it; a client never works a base out for itself (D27).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparedWith {
    MergeBase { branch: String, commit: String, counts: AgainstDefault },
    Head,
    Nothing,
}

/// What a worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Head {
    Branch(String),
    Detached(String),
}

/// A worktree against its repository's default branch
/// (`ComparedWith::MergeBase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgainstDefault {
    pub ahead: u32,
    pub behind: u32,
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
}

/// What became of a removed worktree's branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BranchOutcome {
    NotAsked,
    Deleted { branch: String },
    Kept { branch: String, reason: String },
}
