//! Each worktree's facts, read fresh with git: when
//! it was made and last committed to, how far it is from its repository's
//! default branch, and what is uncommitted. Every command is a read: it
//! writes nothing and runs no program a repository's config names for
//! showing differences. A worktree whose read fails is still told, as
//! unreadable, with git's reason: never left out, and never its
//! repository with it.

use super::git::Reads;
use super::listed::{Checkouts, Listed, Root};
use anyhow::{Context as _, Result};
use futures_util::future::join_all;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use yori_proto::{AgainstDefault, ComparedWith, Repository, Worktree, WorktreeFacts, WorktreeState};

/// The ref whose target is the branch a repository is compared with,
/// when it names one (`origin/main`).
const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

/// The local branches a repository is compared with when `origin/HEAD`
/// names none, in the order tried: the rule the client crate's read
/// applies too, in its own shell line.
const DEFAULT_BRANCHES: [&str; 2] = ["main", "master"];

/// How every difference is counted: the index is
/// never written back (optional locks don't cover a diff's refresh), and
/// neither a diff program nor a text converter the repository names is
/// run. Clean filters still are, as a status there runs them, so a
/// filtered file counts as git has it.
const DIFF: [&str; 6] = ["-c", "diff.autoRefreshIndex=false", "diff", "--shortstat", "--no-ext-diff", "--no-textconv"];

/// Untracked files count whatever the user's config says of showing them.
const STATUS: [&str; 4] = ["status", "--porcelain=v1", "-z", "--untracked-files=normal"];

/// Read the visible linked worktrees' facts together.
/// No terminals yet: the daemon adds those it knows of.
pub(crate) async fn repository(reads: &Reads, checkouts: Checkouts) -> Repository {
    let root = Path::new(checkouts.root.path());
    let bare = matches!(checkouts.root, Root::Bare(_));
    let mut repository =
        Repository { path: checkouts.root.path().to_owned(), bare, default_branch: None, worktrees: Vec::new() };
    // An empty repository still tells the size cache its last link is gone.
    if checkouts.linked.is_empty() {
        return repository;
    }
    let commits: Vec<&str> = checkouts.linked.iter().filter_map(|listed| listed.commit.as_deref()).collect();
    let (base, made, committed) =
        tokio::join!(default_branch(reads, root), made_times(reads, root), commit_times(reads, root, &commits));
    // What can't be told of the repository as a whole is each worktree's
    // reason for being unreadable.
    let base = base.map_err(|e| e.to_string());
    // No made time is told where none can be read.
    let made = made.unwrap_or_default();
    let reader = Reader { reads, root, base: &base, committed: &committed };
    repository.worktrees = join_all(checkouts.linked.into_iter().map(|linked| {
        let made_at = made.get(Path::new(&linked.path)).copied();
        reader.worktree(linked, made_at)
    }))
    .await;
    repository.default_branch = base.ok().flatten();
    repository
}

/// The branch `origin/HEAD` names (`origin/main`), else the first of
/// [`DEFAULT_BRANCHES`] the repository has.
async fn default_branch(reads: &Reads, root: &Path) -> Result<Option<String>> {
    let mut refs = vec!["for-each-ref", "--format=%(refname) %(symref)", ORIGIN_HEAD];
    let branches = DEFAULT_BRANCHES.map(|branch| format!("refs/heads/{branch}"));
    refs.extend(branches.iter().map(String::as_str));
    // A repository git can't list the refs of has none to compare with.
    Ok(default_among(&reads.git(root, &refs).await?.text()))
}

/// The default branch among git's `<ref> <what it names>` lines. Git
/// lists every ref under a name too (`refs/heads/main/old`): only the
/// refs asked for count.
fn default_among(refs: &str) -> Option<String> {
    let named: BTreeMap<&str, &str> = refs.lines().map(|line| line.split_once(' ').unwrap_or((line, ""))).collect();
    if let Some(branch) = named.get(ORIGIN_HEAD).and_then(|names| names.strip_prefix("refs/remotes/")) {
        return Some(branch.to_string());
    }
    let has = |branch: &str| named.contains_key(format!("refs/heads/{branch}").as_str());
    DEFAULT_BRANCHES.into_iter().find(|branch| has(branch)).map(str::to_string)
}

/// When each of `commits` was made, in milliseconds since 1970, asked of
/// git in one go. Those it doesn't tell (all of them, when it fails for
/// one) are asked for one by one, where each failure is its own.
async fn commit_times(reads: &Reads, root: &Path, commits: &[&str]) -> BTreeMap<String, u64> {
    if commits.is_empty() {
        return BTreeMap::new();
    }
    let mut log = vec!["log", "--no-walk", "--format=%H %ct"];
    log.extend(commits);
    log.push("--");
    let Ok(said) = reads.git_said(root, &log).await else { return BTreeMap::new() };
    let times = said.lines().filter_map(|line| {
        let (commit, secs) = line.split_once(' ')?;
        Some((commit.to_string(), secs.parse::<u64>().ok()? * 1000))
    });
    times.collect()
}

/// When git made each linked worktree, by its folder: the birth time of
/// its record's folder in the repository's `worktrees/`, in milliseconds
/// since 1970, for those whose file system keeps one.
async fn made_times(reads: &Reads, root: &Path) -> Result<BTreeMap<PathBuf, u64>> {
    // From `root` when relative, as every git prints it.
    let common = reads.git_said(root, &["rev-parse", "--git-common-dir"]).await?;
    let records = root.join(common).join("worktrees");
    tokio::task::spawn_blocking(move || records_made(&records)).await.context("reading when worktrees were made")
}

fn records_made(records: &Path) -> BTreeMap<PathBuf, u64> {
    let Ok(entries) = std::fs::read_dir(records) else { return BTreeMap::new() };
    let made = entries.flatten().filter_map(|record| {
        let record = record.path();
        let born = super::born::birth_time(&record)?;
        let at = born.duration_since(UNIX_EPOCH).ok()?.as_millis();
        Some((recorded_folder(&record)?, u64::try_from(at).ok()?))
    });
    made.collect()
}

/// The worktree a record is of: its `gitdir` file names that worktree's
/// `.git`, from the record's own folder when relative. As git lists it:
/// symbolic links resolved where the folder still exists.
fn recorded_folder(record: &Path) -> Option<PathBuf> {
    let gitdir = std::fs::read_to_string(record.join("gitdir")).ok()?;
    let folder = record.join(gitdir.trim()).parent()?.to_path_buf();
    Some(std::fs::canonicalize(&folder).unwrap_or(folder))
}

/// What reading any worktree of one repository needs.
struct Reader<'a> {
    reads: &'a Reads,
    /// Where git is run for the repository as a whole: its main checkout,
    /// or the bare repository.
    root: &'a Path,
    /// Its default branch, or why that couldn't be read.
    base: &'a Result<Option<String>, String>,
    /// When its worktrees' commits were made, those git told at once.
    committed: &'a BTreeMap<String, u64>,
}

impl Reader<'_> {
    /// A linked worktree as told: what git listed, and what it read there
    /// or why it couldn't.
    async fn worktree(&self, listed: Listed, made_at: Option<u64>) -> Worktree {
        let state = match self.facts(&listed).await {
            Ok(facts) => WorktreeState::Read(facts),
            Err(e) => WorktreeState::Unreadable { reason: e.to_string() },
        };
        Worktree {
            path: listed.path,
            main: false,
            head: listed.head,
            locked: listed.locked,
            gone: listed.gone,
            made_at,
            state,
            terminals: Vec::new(),
            size: None,
        }
    }

    /// Its facts, read at once. When more than one read fails, the reason
    /// told is the first's in this order, whichever ended first.
    async fn facts(&self, listed: &Listed) -> Result<WorktreeFacts> {
        let base = self.base.as_ref().map_err(|why| anyhow::anyhow!("{why}"))?;
        // A worktree whose folder is gone is read from the repository: its
        // commit is still there.
        let here = (!listed.gone).then_some(Path::new(&listed.path));
        let last_commit_at = async {
            match &listed.commit {
                Some(commit) => self.committed_at(commit).await.map(Some),
                None => Ok(None),
            }
        };
        let compared_with = async {
            match (base, &listed.commit) {
                (_, None) => Ok(ComparedWith::Nothing),
                (None, Some(_)) => Ok(ComparedWith::Head),
                (Some(base), Some(commit)) => self.compared(base, commit, here).await,
            }
        };
        let uncommitted = async {
            match here {
                Some(here) => self.read(here, &STATUS).await.map(|status| status_entries(&status)),
                None => Ok(0),
            }
        };
        let (last_commit_at, compared_with, uncommitted) = tokio::join!(last_commit_at, compared_with, uncommitted);
        Ok(WorktreeFacts { last_commit_at: last_commit_at?, compared_with: compared_with?, uncommitted: uncommitted? })
    }

    /// When `commit` was made, in milliseconds since 1970.
    async fn committed_at(&self, commit: &str) -> Result<u64> {
        if let Some(at) = self.committed.get(commit) {
            return Ok(*at);
        }
        let secs = self.reads.git_said(self.root, &["log", "-1", "--format=%ct", commit, "--"]).await?;
        let secs: u64 = secs.parse().with_context(|| format!("git's time of {commit}: {secs:?}"))?;
        Ok(secs * 1000)
    }

    /// What `commit` is compared with, given the default branch `base`:
    /// their merge base, with the counts against it, or its own commit
    /// when they share no history or `base` names nothing. The commits
    /// are counted, and the lines from that very merge base to the
    /// working tree at `here` (to the commit when there is no folder).
    async fn compared(&self, base: &str, commit: &str, here: Option<&Path>) -> Result<ComparedWith> {
        let merge_base = self.reads.git(self.root, &["merge-base", base, commit]).await?;
        if !merge_base.ok {
            return Ok(ComparedWith::Head);
        }
        let merge_base = merge_base.text();
        let between = format!("{base}...{commit}");
        let count = ["rev-list", "--left-right", "--count", &between];
        let (folder, to) = match here {
            Some(here) => (here, None),
            None => (self.root, Some(commit)),
        };
        let diff = [&DIFF[..], &[&merge_base], to.as_slice(), &["--"]].concat();
        let (counts, stat) = tokio::join!(self.reads.git_said(self.root, &count), self.reads.git_said(folder, &diff));
        let counts = counts?;
        let (behind, ahead) = counts.split_once('\t').with_context(|| format!("git's counts: {counts:?}"))?;
        let (files_changed, insertions, deletions) = shortstat(&stat?);
        let counts =
            AgainstDefault { ahead: ahead.parse()?, behind: behind.parse()?, files_changed, insertions, deletions };
        Ok(ComparedWith::MergeBase { branch: base.to_string(), commit: merge_base, counts })
    }

    /// A read's output, bytes as they are; git's words as the error.
    async fn read(&self, folder: &Path, args: &[&str]) -> Result<Vec<u8>> {
        let ran = self.reads.git(folder, args).await?;
        anyhow::ensure!(ran.ok, "{}", ran.words());
        Ok(ran.stdout)
    }
}

/// Git's ` 3 files changed, 10 insertions(+), 2 deletions(-)`: files,
/// insertions, deletions. A part git leaves out is 0, and so is all of an
/// empty line (no difference).
fn shortstat(line: &str) -> (u32, u32, u32) {
    let count = |word: &str| {
        let part = line.split(',').find(|part| part.contains(word));
        part.and_then(|part| part.split_whitespace().next()?.parse().ok()).unwrap_or(0)
    };
    (count("file"), count("insertion"), count("deletion"))
}

/// The entries of a `git status --porcelain=v1 -z`: each is `XY <path>`
/// and a NUL, and a rename or a copy is followed by the path it came
/// from, which isn't an entry of its own.
fn status_entries(status: &[u8]) -> u32 {
    let mut fields = status.split(|b| *b == 0).filter(|field| !field.is_empty());
    let mut entries = 0;
    while let Some(entry) = fields.next() {
        entries += 1;
        if entry.iter().take(2).any(|mark| matches!(mark, b'R' | b'C')) {
            fields.next();
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use yori_proto::Head;

    #[test]
    fn no_visible_links_needs_no_git_commands_after_listing() {
        let main = Listed {
            path: "/example".into(),
            head: Head::Branch("main".into()),
            commit: None,
            locked: false,
            gone: false,
        };
        let checkouts = Checkouts { root: Root::Main(main), linked: Vec::new() };
        // With no available permits, even one Git read would leave this pending.
        let listed = repository(&Reads::new(0), checkouts).now_or_never().expect("tried to read Git details");
        assert_eq!(listed.path, "/example");
        assert!(listed.worktrees.is_empty());
    }

    #[test]
    fn the_default_branch_is_what_origin_names_else_main_else_master_among_the_refs_asked_for() {
        let origin = "refs/heads/main \nrefs/heads/master \nrefs/remotes/origin/HEAD refs/remotes/origin/trunk\n";
        assert_eq!(default_among(origin).as_deref(), Some("origin/trunk"));
        // An `origin/HEAD` that names nothing is no default.
        assert_eq!(default_among("refs/heads/master \nrefs/remotes/origin/HEAD \n").as_deref(), Some("master"));
        assert_eq!(default_among("refs/heads/main \nrefs/heads/master \n").as_deref(), Some("main"));
        // Branches under a name asked for aren't that branch.
        assert_eq!(default_among("refs/heads/main/old \nrefs/heads/master/old \n"), None);
        assert_eq!(default_among(""), None);
    }

    #[test]
    fn a_shortstat_line_is_read_whatever_parts_git_leaves_out() {
        assert_eq!(shortstat(" 3 files changed, 10 insertions(+), 2 deletions(-)"), (3, 10, 2));
        assert_eq!(shortstat(" 1 file changed, 1 insertion(+)"), (1, 1, 0));
        assert_eq!(shortstat(" 2 files changed, 7 deletions(-)"), (2, 0, 7));
        assert_eq!(shortstat(""), (0, 0, 0));
    }

    #[test]
    fn a_status_counts_each_entry_once_and_a_rename_with_its_old_path_as_one() {
        assert_eq!(status_entries(b""), 0);
        assert_eq!(status_entries(b" M src/a.rs\0?? new file\0"), 2);
        // A rename staged, a copy, and a file whose name starts like a mark.
        assert_eq!(status_entries(b"R  new.rs\0old.rs\0C  copy.rs\0from.rs\0 M Renamed.rs\0A  R\0"), 4);
        // Renamed in the working tree only (`git add -N`).
        assert_eq!(status_entries(b" R now.rs\0was.rs\0"), 1);
    }
}
