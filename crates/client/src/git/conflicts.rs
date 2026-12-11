//! Conflicts: the unmerged files a read lists apart from
//! the staged and the not staged, and the count a write says when what it
//! ran left some.

use super::FileKind;
use super::changes::Changes;
use super::diff::{Change, FileDiff};
use crate::ExecOutput;

/// The exit code of a write that left unmerged files (or would have):
/// their count is its output.
pub(super) const LEFT: u32 = 7;

/// The shell lines that run `command` (what it said on stdout when it
/// works) and, when it fails leaving unmerged
/// files where there were none, run `then`, print how many and exit
/// [`LEFT`]. Any other failure exits as git did, with what it said on
/// stderr. Files unmerged before are never counted as this command's: it
/// was refused because of them, and they aren't its to undo.
pub(super) fn counting(command: &str, then: &str) -> String {
    format!(
        r#"unmerged() {{ echo $(($(g diff --name-only -z --diff-filter=U | tr -cd '\000' | wc -c))); }}
before=$(unmerged)
said=$({command} 2>&1) && {{ printf '%s\n' "$said"; exit 0; }}
code=$?
left=$(unmerged)
if [ "$before" -eq 0 ] && [ "$left" -gt 0 ]; then
  {then}
  printf '%s' "$left"; exit {LEFT}
fi
printf '%s\n' "$said" >&2
exit $code"#
    )
}

/// How many files a write that exited [`LEFT`] said, in words: `1 file`,
/// `3 files`.
pub(super) fn files(out: &ExecOutput) -> String {
    match String::from_utf8_lossy(&out.stdout).trim() {
        "1" => "1 file".into(),
        count => format!("{count} files"),
    }
}

/// Moves each unmerged file out of the not staged and the staged lists
/// into `changes.conflicts`, in the status's order. One git printed no
/// diff for (deleted on one side) is listed with no hunks.
pub(super) fn split(mut changes: Changes) -> Changes {
    let unmerged = changes.status.files.iter().filter(|f| f.kind == FileKind::Unmerged);
    for path in unmerged.map(|f| f.path.clone()).collect::<Vec<_>>() {
        let diff = take(&mut changes.unstaged, &path);
        let staged = take(&mut changes.staged, &path);
        changes.conflicts.push(diff.or(staged).unwrap_or_else(|| FileDiff {
            path,
            from: None,
            change: Change::Modified,
            old_id: None,
            new_id: None,
            mode: None,
            binary: false,
            hunks: Vec::new(),
            whole: false,
        }));
    }
    changes
}

/// The diff of `path` taken out of `diffs`, if it is there.
fn take(diffs: &mut Vec<FileDiff>, path: &str) -> Option<FileDiff> {
    let at = diffs.iter().position(|d| d.path == path)?;
    Some(diffs.remove(at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::LineKind;
    use crate::git::scratch::{committed, output, read};
    use crate::git::{Compare, File};

    fn diff_of(path: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            from: None,
            change: Change::Modified,
            old_id: Some("1".into()),
            new_id: None,
            mode: None,
            binary: false,
            hunks: Vec::new(),
            whole: true,
        }
    }

    fn file(path: &str, kind: FileKind) -> File {
        File { path: path.into(), from: None, staged: 'U', unstaged: 'U', kind, index: None }
    }

    #[test]
    fn conflicts_split_moves_unmerged_files_out_of_both_lists_in_status_order() {
        let mut changes = Changes::default();
        changes.status.files = vec![
            file("z.txt", FileKind::Unmerged),
            file("b.txt", FileKind::Changed),
            file("a.txt", FileKind::Unmerged),
        ];
        changes.unstaged = vec![diff_of("a.txt"), diff_of("b.txt")];
        changes.staged = vec![diff_of("b.txt")];
        let changes = split(changes);
        assert_eq!(changes.conflicts.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["z.txt", "a.txt"]);
        assert_eq!(changes.conflicts[0].old_id, None, "no diff parsed: an empty one");
        assert!(changes.conflicts[0].hunks.is_empty() && changes.conflicts[0].change == Change::Modified);
        assert_eq!(changes.conflicts[1], diff_of("a.txt"));
        assert_eq!(changes.unstaged, [diff_of("b.txt")]);
        assert_eq!(changes.staged, [diff_of("b.txt")]);
    }

    #[test]
    fn conflicts_count_is_said_in_files() {
        assert_eq!(files(&output(LEFT, "1", "")), "1 file");
        assert_eq!(files(&output(LEFT, "12\n", "")), "12 files");
    }

    #[test]
    fn conflicts_read_lists_marked_and_deleted_files_and_leaves_the_others_where_they_were() {
        let repo = committed();
        repo.write("both.txt", b"one\ntwo\n");
        repo.write("gone.txt", b"here\n");
        repo.write("plain.txt", b"keep\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "files"]);
        repo.git(&["switch", "-q", "-c", "other"]);
        repo.write("both.txt", b"one\ntheirs\n");
        repo.git(&["rm", "-q", "gone.txt"]);
        repo.git(&["commit", "-q", "-a", "-m", "theirs"]);
        repo.git(&["switch", "-q", "main"]);
        repo.write("both.txt", b"one\nours\n");
        repo.write("gone.txt", b"changed\n");
        repo.git(&["commit", "-q", "-a", "-m", "ours"]);
        repo.write("plain.txt", b"keep\nmore\n");
        let merge = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "merge", "-q", "--no-edit", "other"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(!merge.status.success(), "the merge conflicts");

        let c = read(&repo, Compare::Uncommitted);
        assert_eq!(c.conflicts.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["both.txt", "gone.txt"]);
        let added: Vec<&str> = c.conflicts[0].hunks[0]
            .lines
            .iter()
            .filter(|l| l.kind == LineKind::Added)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(
            added,
            ["<<<<<<< HEAD", "=======", "theirs", ">>>>>>> other"],
            "against our side, the markers added"
        );
        assert!(c.conflicts[1].hunks.is_empty(), "modified here, deleted there: no diff");
        assert_eq!(c.unstaged.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["plain.txt"]);
        assert_eq!(c.unstaged[0].counts(), (1, 0), "the file after an unmerged one is read whole");
        assert!(c.staged.is_empty(), "{:?}", c.staged);
    }
}
