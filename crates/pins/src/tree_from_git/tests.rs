use super::*;
use crate::scratch::{Scratch, git as test_git, git_command};
use crate::tree_from_folder::tree_from_folder;
use crate::tree_hash::tree_sha256;
use crate::unpack::unpack;

/// A file outside any `eol=lf` rule, an executable and a nested path.
fn sample_repository(scratch: &Scratch) -> std::path::PathBuf {
    let files: &[(&str, &[u8], bool)] = &[
        (".gitattributes", b"*.zig text eol=lf\n", false),
        ("notes.txt", b"one line\nanother\n", false),
        ("run.sh", b"#!/bin/sh\necho hi\n", true),
        ("src/deep/file.zig", b"const a = 1;\n", false),
    ];
    scratch.repository("ghostty", files)
}

/// The SHA-256 of the tree `git archive` gives with `config` (pairs for
/// `-c`), unpacked as the build unpacks a download.
fn archived_sha256(scratch: &Scratch, repo: &Path, name: &str, config: &[&str]) -> String {
    let archive = scratch.path.join(format!("{name}.tar"));
    let mut command = git_command(repo);
    for setting in config {
        command.args(["-c", setting]);
    }
    let out = command.args(["archive", "--format=tar", "--prefix=top/", "-o"]).arg(&archive).arg("HEAD").output();
    assert!(out.unwrap().status.success(), "git archive with {config:?}");
    let unpacked = scratch.path.join(name);
    unpack(&archive, &unpacked).unwrap();
    tree_sha256(tree_from_folder(&unpacked).unwrap())
}

fn objects_sha256(repo: &Path) -> String {
    tree_sha256(read_commit_tree(repo, "HEAD").unwrap().entries)
}

#[test]
fn the_two_readers_agree_and_crlf_archives_dont() {
    let scratch = Scratch::new("git-two-readers");
    let repo = sample_repository(&scratch);
    // The repository's own setting changes nothing the objects say.
    test_git(&repo, &["config", "core.autocrlf", "true"]);
    let objects = objects_sha256(&repo);
    let plain = ["core.autocrlf=false", "core.eol=lf", "core.attributesFile=/dev/null"];
    assert_eq!(archived_sha256(&scratch, &repo, "plain", &plain), objects);
    assert_ne!(archived_sha256(&scratch, &repo, "crlf", &["core.autocrlf=true"]), objects);
}

#[test]
fn a_replace_ref_doesnt_change_the_commits_hash() {
    let scratch = Scratch::new("git-replace");
    let repo = scratch.repository("ghostty", &[("a", b"original\n", false)]);
    let original = String::from_utf8(test_git(&repo, &["rev-parse", "HEAD:a"])).unwrap();
    let mut hash_object = git_command(&repo);
    hash_object.args(["hash-object", "-w", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = hash_object.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"replaced\n").unwrap();
    let replacement = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    test_git(&repo, &["replace", original.trim(), replacement.trim()]);
    // The replace ref is in force for git that isn't fenced.
    assert_eq!(test_git(&repo, &["cat-file", "blob", "HEAD:a"]), b"replaced\n");
    let own = tree_sha256(vec![TreeEntry::new(b"a", Mode::Plain, b"original\n").unwrap()]);
    assert_eq!(objects_sha256(&repo), own);
}

#[test]
fn a_link_in_the_commit_is_refused() {
    let scratch = Scratch::new("git-link");
    let repo = scratch.repository("ghostty", &[("a", b"x\n", false)]);
    std::os::unix::fs::symlink("a", repo.join("link")).unwrap();
    test_git(&repo, &["add", "link"]);
    test_git(&repo, &["commit", "--quiet", "--message", "link"]);
    let Err(message) = read_commit_tree(&repo, "HEAD") else { panic!("a link was taken") };
    assert!(message.contains("mode 120000"), "{message}");
}

#[test]
fn the_attributes_files_bytes_are_kept() {
    let scratch = Scratch::new("git-attributes");
    let repo = sample_repository(&scratch);
    let tree = read_commit_tree(&repo, "HEAD").unwrap();
    assert_eq!(tree.attributes, [(".gitattributes".to_string(), b"*.zig text eol=lf\n".to_vec())]);
    assert_eq!(tree.entries.len(), 4);
}
