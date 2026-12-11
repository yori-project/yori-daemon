//! The discard's tests, against real repositories: a module for each
//! concern, sharing the helpers here.

use super::*;
use crate::git::changes::{Changes, Compare, WorkTree};
use crate::git::scratch::{committed, read};
use crate::git::testing::{Repo, run};
use std::os::unix::fs::{PermissionsExt, symlink};

mod checks;
mod kinds;
mod offers;
mod round_trip;
mod writes;

/// What a discard of `discard` in `repo` came to.
fn discard(repo: &Repo, discard: &Discard) -> Result<Result<(), NotDiscarded>, String> {
    discard.parse(&run(&discard.exec(repo.path())))
}

/// `repo`'s changes now.
fn now(repo: &Repo) -> Changes {
    read(repo, Compare::Uncommitted)
}

/// The bytes of `name` in `repo`'s work tree.
fn bytes(repo: &Repo, name: &str) -> Vec<u8> {
    std::fs::read(repo.path().join(name)).unwrap()
}

/// `name`'s index blob.
fn index_of(repo: &Repo, name: &str) -> String {
    repo.says(&["rev-parse", &format!(":0:{name}")])
}

/// The changed path `name`'s whole discard, its kind checked.
fn file_discard(changes: &Changes, name: &str, kind: DiscardKind) -> Discard {
    let d = changes.discard_file(name).unwrap_or_else(|why| panic!("{name}: {why:?}"));
    assert_eq!((d.path(), d.kind()), (name, kind));
    d
}

/// A repository with `lines.txt` (twelve lines) committed.
fn with_lines() -> Repo {
    let repo = committed();
    repo.write("lines.txt", b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    repo.git(&["add", "lines.txt"]);
    repo.git(&["commit", "-q", "-m", "lines"]);
    repo
}

/// No `.yori-discard-` file is left anywhere in `repo`.
fn no_set_aside_copy(repo: &Repo) -> bool {
    !String::from_utf8_lossy(&repo.git(&["ls-files", "-o"])).contains(".yori-discard-")
}
