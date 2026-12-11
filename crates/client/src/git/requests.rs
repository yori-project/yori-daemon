//! The git a [`Client`] reads and writes on its machine: each one exec there,
//! read back as git said it.

use crate::{Client, Error, GitRead, git};

impl Client {
    /// Whether the machine has git: an exec of `command
    /// -v git` there. An Owner of the machine only.
    pub async fn has_git(&self) -> Result<bool, Error> {
        Ok(git::has_git(&self.exec(git::check_exec()).await?))
    }

    /// Read git in `folder` (absolute, on the machine): its repository's
    /// branch, ahead and behind, each file's status and the diff counts
    /// against `HEAD`, in one exec there, ended after 10 s.
    /// Not a repository, or no git there, says so; another failure is
    /// `Err(Refused)` with git's reason. An Owner of the machine only.
    pub async fn git(&self, folder: &std::path::Path) -> Result<GitRead, Error> {
        let out = self.exec(git::read_exec(folder)).await?;
        git::parse_read(&out).map_err(Error::Refused)
    }

    /// Read the changes view's diffs of the repository `folder` is in: its
    /// status, and its staged, not staged and new files' patches, or its branch
    /// against its merge base with the default branch; in one exec there, ended
    /// after 10 s, cut at 1 MiB (said so). An Owner of the machine only.
    pub async fn git_changes(
        &self,
        folder: &std::path::Path,
        compare: git::Compare,
    ) -> Result<git::ChangesRead, Error> {
        let out = self.exec(git::changes::changes_exec(folder, &compare)).await?;
        git::changes::parse_changes(&out, &compare).map_err(Error::Refused)
    }

    /// Change the repository at `root` (its top folder) as `write` says:
    /// stage or unstage a file or a hunk, commit what is staged, switch
    /// branch. What git made (a commit's short id),
    /// or `Err(Refused)` with git's own reason. An Owner of the machine only.
    pub async fn git_write(&self, root: &std::path::Path, write: &git::Write) -> Result<String, Error> {
        let exec = write.exec(root).map_err(Error::Refused)?;
        let out = self.exec(exec).await?;
        write.parse(&out).map_err(Error::Refused)
    }

    /// Stage or unstage, in the repository at `root` (its top folder),
    /// every path `write` lists, in one exec there: what it passed over,
    /// or `Err(Refused)` with git's reason. An Owner of the machine only.
    pub async fn git_write_list(&self, root: &std::path::Path, write: &git::ListWrite) -> Result<git::Listed, Error> {
        let exec = write.exec(root).map_err(Error::Refused)?;
        let out = self.exec(exec).await?;
        write.parse(&out).map_err(Error::Refused)
    }

    /// Discard, in the repository at `root` (its top folder), what
    /// `discard` says, as the read it came from showed it: `Ok(Err(_))`
    /// when it wasn't done ([`git::NotDiscarded`]: the file changed since,
    /// a hunk its filters don't give back, or a copy kept); `Err(Refused)`
    /// with git's reason. An Owner of the machine only.
    pub async fn git_discard(
        &self,
        root: &std::path::Path,
        discard: &git::Discard,
    ) -> Result<Result<(), git::NotDiscarded>, Error> {
        let out = self.exec(discard.exec(root)).await?;
        discard.parse(&out).map_err(Error::Refused)
    }

    /// The branches of the repository `folder` is in, for the branch
    /// switcher: local ones by most recent commit, then remote-only
    /// ones, at most 200 of each; `None` when it isn't in one.
    pub async fn git_branches(&self, folder: &std::path::Path) -> Result<Option<git::Branches>, Error> {
        let out = self.exec(git::changes::branches_exec(folder)).await?;
        git::changes::parse_branches(&out).map_err(Error::Refused)
    }

    /// A blob's text in the repository at `root` (at most 1 MiB, and
    /// whether it was cut), for unchanged lines folded away.
    pub async fn git_blob(&self, root: &std::path::Path, id: &str) -> Result<(String, bool), Error> {
        let out = self.exec(git::changes::blob_exec(root, id)).await?;
        if out.code != Some(0) {
            return Err(Error::Refused(git::changes::reason(&out, "git failed")));
        }
        Ok((String::from_utf8_lossy(&out.stdout).into_owned(), out.stdout_cut))
    }

    /// How big a binary file's two sides are, in bytes.
    pub async fn git_sizes(
        &self,
        root: &std::path::Path,
        old: &git::changes::Side,
        new: &git::changes::Side,
    ) -> Result<(Option<u64>, Option<u64>), Error> {
        let out = self.exec(git::changes::sizes_exec(root, old, new)).await?;
        git::changes::parse_sizes(&out).map_err(Error::Refused)
    }
}
