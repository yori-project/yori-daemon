//! What the changes view reads of a changed file's sides beside its
//! diff: how big a binary file's two sides are, and a blob's text for the
//! lines folded away between hunks.

use super::{PRELUDE, reason, sh};
use crate::git::READ_TIMEOUT;
use crate::{Exec, ExecOutput};
use std::path::Path;

/// One side of a binary file whose size is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// A blob in the repository.
    Blob(String),
    /// The work tree's file.
    File(String),
    /// Nothing (a new file's old side).
    None,
}

/// The exec that says how big a binary file's two sides are ("binary,
/// 2.3 MB → 2.4 MB"): a line each, `-` for none.
pub fn sizes_exec(root: &Path, old: &Side, new: &Side) -> Exec {
    let arg = |s: &Side| match s {
        Side::Blob(id) => format!("blob:{id}"),
        Side::File(p) => format!("file:{p}"),
        Side::None => "none".into(),
    };
    let script = format!(
        "{PRELUDE}for s in \"$2\" \"$3\"; do case $s in blob:*) g cat-file -s \"${{s#blob:}}\" 2>/dev/null || echo -;; file:*) wc -c < \"${{s#file:}}\" 2>/dev/null || echo -;; *) echo -;; esac; done"
    );
    sh(script, vec![root.display().to_string(), arg(old), arg(new)], None, READ_TIMEOUT)
}

/// The two sizes its exec said, in bytes.
pub fn parse_sizes(out: &ExecOutput) -> Result<(Option<u64>, Option<u64>), String> {
    if out.code != Some(0) {
        return Err(reason(out, "git failed"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut n = text.lines().map(|l| l.trim().parse::<u64>().ok());
    Ok((n.next().flatten(), n.next().flatten()))
}

/// The exec that reads a blob's text, for unchanged lines folded away
/// between hunks: at most 1 MiB of it, cut (said so) past that.
pub fn blob_exec(root: &Path, id: &str) -> Exec {
    sh(format!("{PRELUDE}g cat-file blob \"$2\""), vec![root.display().to_string(), id.to_string()], None, READ_TIMEOUT)
}
