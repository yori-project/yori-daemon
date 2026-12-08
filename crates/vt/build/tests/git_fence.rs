use super::*;
use crate::scratch::{Scratch, git as test_git};

fn head(repo: &Path) -> String {
    String::from_utf8(test_git(repo, &["rev-parse", "HEAD"])).unwrap().trim().to_string()
}

#[test]
fn a_checkouts_commit_is_its_own_whatever_git_dir_says() {
    let scratch = Scratch::new("fence-git-dir");
    let source = scratch.repository("source", &[("a", b"source\n", false)]);
    let other = scratch.repository("other", &[("b", b"other\n", false)]);
    assert_ne!(head(&source), head(&other));
    let mut command = Command::new("git");
    // As a git hook's environment would have it.
    command.env("GIT_DIR", other.join(".git")).env("GIT_WORK_TREE", &other).current_dir(&source);
    let out = run_git(fenced(&mut command, &source).args(["rev-parse", "HEAD"])).unwrap();
    assert_eq!(String::from_utf8(out).unwrap().trim(), head(&source));
    assert_eq!(checkout_commit(&source).unwrap(), head(&source));
}

#[test]
fn a_folder_inside_a_repository_finds_no_repository() {
    let scratch = Scratch::new("fence-ceiling");
    let outer = scratch.repository("app", &[("third_party/ghostty/build.zig", b"", false)]);
    let inner = outer.join("third_party/ghostty");
    let Err(message) = run_git(git(&inner).args(["rev-parse", "HEAD"])) else {
        panic!("git found the repository around the source")
    };
    assert!(message.contains("not a git repository"), "{message}");
}

#[test]
fn a_git_file_pointing_nowhere_fails_naming_the_folder() {
    let scratch = Scratch::new("fence-broken");
    scratch.write("source/.git", b"gitdir: ../gone\n");
    let source = scratch.path.join("source");
    let Err(message) = checkout_commit(&source) else { panic!("a broken .git gave a commit") };
    assert!(message.contains(&source.display().to_string()), "{message}");
}

#[test]
fn the_constant_holds_every_variable_git_counts_as_local() {
    let scratch = Scratch::new("fence-local-vars");
    let listed = String::from_utf8(test_git(&scratch.path, &["rev-parse", "--local-env-vars"])).unwrap();
    let mut listed: Vec<&str> = listed.lines().collect();
    let mut ours = GIT_LOCAL_ENV_VARS.to_vec();
    listed.sort_unstable();
    ours.sort_unstable();
    assert_eq!(ours, listed);
}
