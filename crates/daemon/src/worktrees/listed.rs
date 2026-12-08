//! A repository's worktrees as git lists them (`git worktree list
//! --porcelain -z`): what the daemon's reads start from,
//! and what a removal is checked against.

use super::git::{CantRun, Ran, Reads};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use yori_proto::Head;

/// One worktree in git's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    /// Its folder.
    pub path: String,
    /// What it has checked out.
    pub head: Head,
    /// The commit it has checked out; `None` on a branch with no commit.
    pub commit: Option<String>,
    /// It is locked.
    pub locked: bool,
    /// Git would prune it: its folder is gone.
    pub gone: bool,
}

/// What a repository's worktrees are worktrees of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Root {
    /// Its main checkout.
    Main(Listed),
    /// A bare repository, at this folder: it has no checkout of its own.
    Bare(String),
}

impl Root {
    /// The folder git is run in for the repository as a whole.
    pub(crate) fn path(&self) -> &str {
        match self {
            Root::Main(checkout) => &checkout.path,
            Root::Bare(path) => path,
        }
    }
}

/// One repository's worktrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Checkouts {
    pub root: Root,
    /// The linked worktrees, in git's order.
    pub linked: Vec<Listed>,
}

impl Checkouts {
    /// Every folder git lists for the repository: its main checkout or
    /// the bare repository, then its linked worktrees.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.root.path()).chain(self.linked.iter().map(|linked| linked.path.as_str()))
    }
}

/// The worktrees of the repository `folder` is a checkout of (its main
/// checkout or any linked one). `Ok(None)` when git lists none there: it
/// isn't a repository (any more). A git too old to list them is
/// [`CantRun`].
pub(crate) async fn checkouts(reads: &Reads, folder: &Path) -> Result<Option<Checkouts>> {
    let ran = reads.git(folder, &["worktree", "list", "--porcelain", "-z"]).await?;
    read(ran).with_context(|| format!("git's worktrees of {}", folder.display()))
}

fn read(ran: Ran) -> Result<Option<Checkouts>> {
    if ran.met_an_unknown_option() {
        return Err(CantRun::too_old().into());
    }
    if !ran.ok {
        return Ok(None);
    }
    parse(&String::from_utf8(ran.stdout).context("a path that isn't UTF-8")?)
}

/// Git's list: each worktree's lines end with a NUL, and an empty one
/// ends the worktree. The first is the main checkout, or the bare
/// repository itself.
fn parse(text: &str) -> Result<Option<Checkouts>> {
    let mut records = text.split("\0\0").filter(|record| !record.is_empty()).map(record);
    let Some(first) = records.next() else { return Ok(None) };
    let root = first?;
    let mut linked = Vec::new();
    for record in records {
        match record? {
            Root::Main(worktree) => linked.push(worktree),
            Root::Bare(path) => bail!("git lists the bare repository {path} after its first worktree"),
        }
    }
    Ok(Some(Checkouts { root, linked }))
}

/// An object id of zeros: a branch with no commit yet.
fn is_unborn(commit: &str) -> bool {
    commit.bytes().all(|b| b == b'0')
}

/// One record's lines: a worktree, or the bare repository.
fn record(record: &str) -> Result<Root> {
    let mut lines = record.split('\0');
    let Some(path) = lines.next().and_then(|line| line.strip_prefix("worktree ")) else {
        bail!("git listed a worktree with no path: {record:?}");
    };
    let (mut commit, mut branch, mut locked, mut gone) = (None, None, false, false);
    for line in lines {
        let (label, value) = line.split_once(' ').unwrap_or((line, ""));
        match label {
            "bare" => return Ok(Root::Bare(path.to_string())),
            "HEAD" if !is_unborn(value) => commit = Some(value.to_string()),
            "branch" => branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
            "locked" => locked = true,
            "prunable" => gone = true,
            // `detached`, and whatever a later git adds.
            _ => {}
        }
    }
    let head = match (branch, &commit) {
        (Some(branch), _) => Head::Branch(branch),
        (None, Some(commit)) => Head::Detached(commit.clone()),
        (None, None) => bail!("git lists {path} with neither a branch nor a commit"),
    };
    Ok(Root::Main(Listed { path: path.to_string(), head, commit, locked, gone }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "1111111111111111111111111111111111111111";

    #[test]
    fn gits_list_is_read_main_checkout_first_with_each_worktrees_marks() {
        let text = format!(
            "worktree /src/api\0HEAD {ONE}\0branch refs/heads/main\0\0\
             worktree /src/api links\0HEAD {ONE}\0detached\0locked a reason\nover two lines\0\0\
             worktree /src/gone\0HEAD {ONE}\0branch refs/heads/feat/gone\0prunable gitdir file points nowhere\0\0\
             worktree /src/new\0HEAD 0000000000000000000000000000000000000000\0branch refs/heads/new\0locked\0\0"
        );
        let Checkouts { root: Root::Main(main), linked } = parse(&text).unwrap().unwrap() else { panic!("bare") };
        assert_eq!((main.path.as_str(), &main.head), ("/src/api", &Head::Branch("main".into())));
        assert_eq!((main.commit.as_deref(), main.locked, main.gone), (Some(ONE), false, false));
        let [links, gone, new] = linked.try_into().unwrap();
        assert_eq!((links.path.as_str(), links.locked, links.gone), ("/src/api links", true, false));
        assert_eq!(links.head, Head::Detached(ONE.into()));
        assert_eq!((gone.head, gone.locked, gone.gone), (Head::Branch("feat/gone".into()), false, true));
        assert_eq!((new.commit, new.head, new.locked), (None, Head::Branch("new".into()), true));
    }

    #[test]
    fn a_bare_repositorys_worktrees_are_listed_under_it_and_it_has_no_checkout() {
        let text = format!("worktree /src/api.git\0bare\0\0worktree /src/w\0HEAD {ONE}\0detached\0\0");
        let Checkouts { root, linked } = parse(&text).unwrap().unwrap();
        assert_eq!(root, Root::Bare("/src/api.git".into()));
        assert_eq!((root.path(), linked.len(), linked[0].path.as_str()), ("/src/api.git", 1, "/src/w"));
        assert_eq!(parse("").unwrap(), None);
        assert!(parse("HEAD 11\0\0").is_err());
        assert!(parse("worktree /w\0detached\0\0").is_err(), "neither a branch nor a commit");
    }

    #[test]
    fn a_git_too_old_to_list_them_is_said_and_a_folder_that_is_no_repository_lists_none() {
        let old = Ran { ok: false, stdout: Vec::new(), stderr: "error: unknown switch `z'\nusage: …\n".into() };
        let said = read(old).unwrap_err();
        assert!(said.is::<CantRun>(), "{said:#}");
        let none = Ran { ok: false, stdout: Vec::new(), stderr: "fatal: not a git repository\n".into() };
        assert_eq!(read(none).unwrap(), None);
    }
}
