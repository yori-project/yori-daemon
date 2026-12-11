//! Writes that fail part way, and set-aside copies that can't go back: the
//! person's file never half-written, never lost.

use super::*;

/// `exec` with `line` run first, in the same shell.
fn first(mut exec: Exec, line: &str) -> Exec {
    exec.argv[2] = format!("{line}\n{}", exec.argv[2]);
    exec
}

#[test]
fn a_write_cut_short_by_a_size_limit_leaves_the_file_as_it_was() {
    // Lines alike, so git's compressed objects stay under the limit and
    // only the file's own write passes it.
    let line = "the same line, again and again\n";
    let committed_text = line.repeat(2000);
    let repo = committed();
    repo.write("big.txt", committed_text.as_bytes());
    repo.git(&["add", "big.txt"]);
    repo.git(&["commit", "-q", "-m", "big"]);
    let work = format!("first\n{}last\n", line.repeat(1998));
    repo.write("big.txt", work.as_bytes());
    let changes = now(&repo);
    for d in [file_discard(&changes, "big.txt", DiscardKind::Changes), changes.discard_hunk("big.txt", 1).unwrap()] {
        let out = run(&first(d.exec(repo.path()), "ulimit -f 8"));
        assert!(d.parse(&out).is_err(), "{:?}: {:?}", d.kind(), d.parse(&out));
        assert_eq!(String::from_utf8(bytes(&repo, "big.txt")).unwrap(), work, "{:?}: never half-written", d.kind());
        assert!(no_set_aside_copy(&repo), "{:?}", d.kind());
    }
}

/// A `stat` first on `PATH` that, when the discard looks at its set-aside
/// copy, makes a file appear at `appear` (and, with `change_copy`, changes
/// the copy too), then is the machine's own `stat`.
fn meddling_stat(repo: &Repo, appear: &str, change_copy: bool) -> (std::path::PathBuf, String) {
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v stat"]).output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string();
    let bin = repo.path().join(".git/meddling");
    std::fs::create_dir(&bin).unwrap();
    let change = if change_copy { r#"printf x >> "$f";"# } else { "" };
    let appear = repo.path().join(appear);
    let script = format!(
        "#!/bin/sh\nfor f; do case $f in *.yori-discard-*) [ -e '{}' ] || printf 'someone else\\n' > '{}'; {change} esac; done\nexec {real} \"$@\"\n",
        appear.display(),
        appear.display()
    );
    std::fs::write(bin.join("stat"), script).unwrap();
    std::fs::set_permissions(bin.join("stat"), std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, std::env::var("PATH").unwrap())
}

/// `d`'s exec in `repo` with `bin` first on `path`.
fn meddled(
    repo: &Repo,
    d: &Discard,
    (bin, path): (std::path::PathBuf, String),
) -> Result<Result<(), NotDiscarded>, String> {
    let mut exec = d.exec(repo.path());
    exec.env.push(("PATH".into(), format!("{}:{path}", bin.display())));
    d.parse(&run(&exec))
}

#[test]
fn a_file_appearing_where_the_discarded_one_goes_keeps_the_set_aside_copy_and_names_it() {
    let repo = with_lines();
    let work = b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
    repo.write("lines.txt", work);
    let d = file_discard(&now(&repo), "lines.txt", DiscardKind::Changes);
    let Ok(Err(NotDiscarded::Kept { copy, why })) = meddled(&repo, &d, meddling_stat(&repo, "lines.txt", false)) else {
        panic!("not kept")
    };
    assert!(copy.starts_with(".yori-discard-"), "{copy}");
    assert_eq!(bytes(&repo, &copy), work, "the person's file, as it was ({why})");
    assert_eq!(bytes(&repo, "lines.txt"), b"someone else\n", "never written over");
}

#[test]
fn a_set_aside_copy_that_cant_be_put_back_is_kept_and_named() {
    let repo = committed();
    std::fs::create_dir(repo.path().join("dir")).unwrap();
    repo.write("dir/new.txt", b"n\n");
    let d = file_discard(&now(&repo), "dir/new.txt", DiscardKind::Delete);
    let Ok(Err(NotDiscarded::Kept { copy, .. })) = meddled(&repo, &d, meddling_stat(&repo, "dir/new.txt", true)) else {
        panic!("not kept")
    };
    assert!(copy.starts_with("dir/.yori-discard-"), "{copy}");
    assert_eq!(bytes(&repo, &copy), b"n\nx", "the copy, changed while it was aside, kept");
    assert_eq!(bytes(&repo, "dir/new.txt"), b"someone else\n");
}
