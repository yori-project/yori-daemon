//! A machine's git worktrees, as its daemon lists them:
//! what [`crate::Client::worktrees`] gives and what
//! [`crate::Client::remove_worktree`] takes. The daemon finds the
//! repositories under its home and reads every fact here itself: nothing
//! is run through `exec` to list them, and nothing here is guessed (D27).
//! Only an Owner of the machine may ask (the daemon decides, D18).

use crate::{Client, Error, ListedWorktrees, TerminalId};
use std::path::PathBuf;
use std::time::Duration;

/// The worktrees of a machine, repository by repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktrees {
    /// When the daemon's search of its home that found these repositories
    /// ended, in milliseconds since 1970. It searches again, behind an
    /// answer, once this is over five minutes old.
    pub searched_at: u64,
    /// The search stopped at one of its bounds: there may be repositories
    /// it never reached.
    pub cut: bool,
    /// The daemon's clock as it answered, in milliseconds since 1970:
    /// what every time here is an age against ([`Worktrees::age`]), never
    /// this device's clock, which may differ from that machine's.
    pub now: u64,
    /// Where this list comes in the daemon's lists and removals
    /// ([`Worktrees::is_after`]).
    pub generation: Generation,
    /// Every repository found that has a linked worktree, by path.
    pub repositories: Vec<Repository>,
}

impl Worktrees {
    /// The daemon read this list after it made `removal`: the worktree
    /// removed can't be in it, and what it says of the others is from
    /// after it went. A list the daemon began before the removal ended is
    /// not, though it may arrive later.
    pub fn is_after(&self, removal: &Removed) -> bool {
        self.generation.0 > removal.generation.0
    }

    /// The daemon is still measuring a worktree here: it sends the list
    /// once more when it is done ([`crate::ListedWorktrees::measured`]).
    pub fn is_measuring(&self) -> bool {
        let worktrees = self.repositories.iter().flat_map(|repository| &repository.worktrees);
        worktrees.into_iter().any(|worktree| worktree.size == DiskSize::Measuring)
    }

    /// This is `first` come once more, with what the daemon measured
    /// since: the very list, of the same ask, never another ask's.
    pub fn is_again(&self, first: &Worktrees) -> bool {
        self.generation == first.generation
    }

    /// How long before the daemon answered `at` was (a time from this
    /// list, in milliseconds since 1970); nothing for one after it.
    pub fn age(&self, at: u64) -> Duration {
        Duration::from_millis(self.now.saturating_sub(at))
    }
}

/// Where a list or a removal comes among the lists and removals of a
/// machine's daemons, in the daemon's own counting. Compared only by
/// [`Worktrees::is_after`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generation(u64);

impl Generation {
    /// The generation a daemon sent as `sent`.
    pub fn new(sent: u64) -> Generation {
        Generation(sent)
    }
}

/// One repository with its linked worktrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Its main checkout's folder; a bare repository's own folder.
    pub path: PathBuf,
    /// It is a bare repository: it has no main checkout.
    pub bare: bool,
    /// The branch every worktree is compared with (`origin/main`, `main`,
    /// `master`: the changes view's "Branch vs main"), if it has one.
    pub default_branch: Option<String>,
    /// Its linked worktrees as git lists them, at least one: its main
    /// checkout is never among them.
    pub worktrees: Vec<Worktree>,
}

/// One linked worktree: what Clean up can remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Its folder.
    pub path: PathBuf,
    /// What it has checked out.
    pub head: Head,
    /// It is locked: removing it is refused, forced or not.
    pub locked: bool,
    /// Its folder is gone; git still keeps its record.
    pub gone: bool,
    /// When git made it, in milliseconds since 1970; `None` where the
    /// machine's file system keeps no birth time.
    pub made_at: Option<u64>,
    /// What git read there, or why it couldn't.
    pub state: State,
    /// The running terminals whose folder is in it.
    pub terminals: Vec<TerminalId>,
    /// The disk everything in its folder uses, build output too, as its
    /// daemon measured it.
    pub size: DiskSize,
}

/// A worktree's size on disk, as far as its daemon has told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskSize {
    /// The daemon is measuring it: the list comes once more with it.
    Measuring,
    /// Its bytes ([`disk_size`] words them).
    Known(u64),
    /// The daemon couldn't measure it (its folder didn't answer in
    /// time), or it stopped being a worktree meanwhile: nothing more is
    /// coming for this list.
    Unknown,
}

impl DiskSize {
    /// Its bytes, when known.
    pub fn bytes(self) -> Option<u64> {
        match self {
            DiskSize::Known(bytes) => Some(bytes),
            DiskSize::Measuring | DiskSize::Unknown => None,
        }
    }
}

impl Worktree {
    /// What git read there; `None` for one it couldn't read.
    pub fn facts(&self) -> Option<&Facts> {
        match &self.state {
            State::Read(facts) => Some(facts),
            State::Unreadable { .. } => None,
        }
    }

    /// Removing it loses nothing: no commit the default
    /// branch lacks and nothing uncommitted. Never so when it couldn't be
    /// read, or couldn't be compared.
    pub fn has_nothing_to_lose(&self) -> bool {
        let lost_nothing =
            |facts: &Facts| facts.uncommitted == 0 && facts.compared_with.counts().is_some_and(|a| a.ahead == 0);
        self.facts().is_some_and(lost_nothing)
    }
}

/// A size on disk in words: whole megabytes
/// under a gigabyte ("104 MB"), one decimal from a gigabyte ("19.2 GB"),
/// in powers of 1000, rounded to the nearest.
pub fn disk_size(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    const TENTH_OF_A_GB: u64 = 100 * MB;
    let megabytes = bytes.saturating_add(MB / 2) / MB;
    if megabytes < 1000 {
        return format!("{megabytes} MB");
    }
    let tenths = bytes.saturating_add(TENTH_OF_A_GB / 2) / TENTH_OF_A_GB;
    format!("{}.{} GB", tenths / 10, tenths % 10)
}

/// What reading a worktree gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Git read it.
    Read(Facts),
    /// Git couldn't read it (a damaged index, a read that took too long).
    /// It is still a worktree, and can still be removed; nothing is known
    /// of what that would lose.
    Unreadable {
        /// Why, in git's words.
        reason: String,
    },
}

/// What git read of a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// When its last commit was made, in milliseconds since 1970; `None`
    /// on a branch with no commit.
    pub last_commit_at: Option<u64>,
    /// What the daemon compared it with, and how far it is from it.
    pub compared_with: ComparedWith,
    /// How many entries `git status` lists there.
    pub uncommitted: u32,
}

/// What the daemon compared a worktree with: what its counts are against,
/// and what a diff of it starts from to show the same lines. The daemon
/// decides it; nothing here works a base out (D27).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparedWith {
    /// The merge base of its commit and its repository's default branch.
    MergeBase {
        /// The default branch, as [`Repository::default_branch`] names it.
        branch: String,
        /// The merge base's full id: what a diff starts from.
        commit: String,
        /// How far the worktree is from them.
        counts: AgainstDefault,
    },
    /// Its own commit: the repository has no default branch, or the two
    /// share no history. Only what is uncommitted differs.
    Head,
    /// Nothing: it is on a branch with no commit, so everything in it is
    /// new.
    Nothing,
}

impl ComparedWith {
    /// How far it is from the default branch, when it was compared with
    /// one.
    pub fn counts(&self) -> Option<AgainstDefault> {
        match self {
            ComparedWith::MergeBase { counts, .. } => Some(*counts),
            ComparedWith::Head | ComparedWith::Nothing => None,
        }
    }
}

/// What a worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// A branch, by its short name.
    Branch(String),
    /// No branch: this commit, by its full id.
    Detached(String),
}

/// A worktree against its repository's default branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgainstDefault {
    /// Commits here the default branch lacks.
    pub ahead: u32,
    /// Commits on the default branch this lacks.
    pub behind: u32,
    /// Files that differ between the merge base and the working tree.
    pub files_changed: u32,
    /// Lines added since the merge base.
    pub insertions: u32,
    /// Lines removed since the merge base.
    pub deletions: u32,
}

/// What a removal does besides removing the worktree
/// ([`crate::Client::remove_worktree`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Removal {
    /// Git's `--force`, once: what is uncommitted and any submodule go
    /// with it. A locked worktree is still refused.
    pub force: bool,
    /// Then delete its branch, if git finds it merged.
    pub delete_branch: bool,
}

/// A removal the daemon made ([`crate::Client::remove_worktree`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// What became of the worktree's branch.
    pub branch: BranchOutcome,
    /// Where the removal comes among the daemon's lists
    /// ([`Worktrees::is_after`]).
    pub generation: Generation,
}

/// What became of a removed worktree's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchOutcome {
    /// Deleting it wasn't asked for, or the worktree was on no branch.
    NotAsked,
    /// It was deleted.
    Deleted {
        /// The branch's short name.
        branch: String,
    },
    /// Git kept it.
    Kept {
        /// The branch's short name.
        branch: String,
        /// Why, in git's words (it isn't fully merged).
        reason: String,
    },
}

impl Client {
    /// The git worktrees on this client's machine that can be cleaned up: every
    /// linked worktree of the repositories its daemon found under its home,
    /// each one's branch, times, distance from the default branch, uncommitted
    /// changes, the terminals working there and its size on disk, read by the
    /// daemon as it answers. A worktree the daemon hasn't measured yet has no
    /// size, and [`ListedWorktrees::measured`] then gives the list once
    /// more, as the daemon sends it by itself once it has. Only an Owner
    /// of the machine may; a daemon without [`Feature::Worktrees`](crate::Feature::Worktrees) is
    /// never asked, and this says it is too old.
    pub async fn worktrees(&self) -> Result<ListedWorktrees, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.worktrees().await }).await?
    }

    /// Remove the linked worktree at `path` on this client's machine, as
    /// [`Client::worktrees`] lists it; a main checkout is always refused. What
    /// git refuses (uncommitted changes, a submodule, a lock) is an error in
    /// git's words with nothing changed; [`Removal::force`] then removes all
    /// but a locked one. With [`Removal::delete_branch`], says what became of
    /// its branch; a list asked for afterwards
    /// [`Worktrees::is_after`] it. Needs [`Feature::Worktrees`](crate::Feature::Worktrees), and an Owner of the
    /// machine.
    pub async fn remove_worktree(&self, path: impl Into<PathBuf>, removal: Removal) -> Result<Removed, Error> {
        let (core, path) = (self.core.clone(), path.into());
        self.runtime.run(async move { core.remove_worktree(&path, removal).await }).await?
    }
}

#[cfg(test)]
mod tests {
    use super::disk_size;

    #[test]
    fn a_size_is_whole_megabytes_under_a_gigabyte_and_one_decimal_from_one_in_powers_of_1000() {
        let said = [
            (0, "0 MB"),
            (499_999, "0 MB"),
            (500_000, "1 MB"),
            (104_000_000, "104 MB"),
            (104_499_999, "104 MB"),
            (999_499_999, "999 MB"),
            // No "1000 MB": from here it is a gigabyte.
            (999_500_000, "1.0 GB"),
            (1_000_000_000, "1.0 GB"),
            (1_049_999_999, "1.0 GB"),
            (1_050_000_000, "1.1 GB"),
            (19_200_000_000, "19.2 GB"),
            // Never the 17.9 a power of 1024 would say.
            (19_249_999_999, "19.2 GB"),
            (19_250_000_000, "19.3 GB"),
            (2_340_000_000_000, "2340.0 GB"),
        ];
        for (bytes, words) in said {
            assert_eq!(disk_size(bytes), words, "{bytes} bytes");
        }
        assert_eq!(disk_size(u64::MAX), "18446744073.7 GB");
    }
}
