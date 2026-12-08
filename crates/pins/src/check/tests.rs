use super::*;
use crate::scratch::{Scratch, git};

/// `tree_hash`'s small tree, worked out by hand there.
const SMALL_TREE: &str = "fc4121f173095779f9774bfc03bb496683c0b9ed73f58fb19e9f0958831c00eb";

fn small_checkout(scratch: &Scratch) -> (PathBuf, String) {
    let files: &[(&str, &[u8], bool)] = &[("a/b", b"x\n", false), ("c/d/e", b"", false), ("a-b", b"#!/bin/sh\n", true)];
    let repo = scratch.repository("ghostty", files);
    let head = String::from_utf8(git(&repo, &["rev-parse", "HEAD"])).unwrap().trim().to_string();
    (repo, head)
}

fn pins_file(scratch: &Scratch, commit: &str, tree: &str) -> PathBuf {
    let text = format!("GHOSTTY_COMMIT={commit}\nGHOSTTY_TREE_SHA256={tree}\nZIG_VERSION=0.17.0\n");
    scratch.write("pins.env", text.as_bytes())
}

#[test]
fn a_checkout_at_the_pins_passes() {
    let scratch = Scratch::new("check-agrees");
    let (repo, head) = small_checkout(&scratch);
    check_checkout(&pins_file(&scratch, &head, SMALL_TREE), &repo).unwrap();
}

#[test]
fn another_commit_fails_with_the_lines_to_paste() {
    let scratch = Scratch::new("check-commit");
    let (repo, head) = small_checkout(&scratch);
    let pins = pins_file(&scratch, &"0".repeat(40), SMALL_TREE);
    let message = check_checkout(&pins, &repo).unwrap_err();
    assert!(message.ends_with(&format!("GHOSTTY_COMMIT={head}\nGHOSTTY_TREE_SHA256={SMALL_TREE}")), "{message}");
}

#[test]
fn another_tree_fails() {
    let scratch = Scratch::new("check-tree");
    let (repo, head) = small_checkout(&scratch);
    let message = check_checkout(&pins_file(&scratch, &head, &"0".repeat(64)), &repo).unwrap_err();
    assert!(message.contains(&format!("GHOSTTY_TREE_SHA256={SMALL_TREE}")), "{message}");
}

#[test]
fn a_tree_with_an_attribute_that_changes_archives_is_refused() {
    let scratch = Scratch::new("check-attribute");
    let repo = scratch.repository("ghostty", &[("a", b"x\n", false), (".gitattributes", b"a export-ignore\n", false)]);
    let head = String::from_utf8(git(&repo, &["rev-parse", "HEAD"])).unwrap().trim().to_string();
    let message = check_checkout(&pins_file(&scratch, &head, SMALL_TREE), &repo).unwrap_err();
    assert!(message.contains("export-ignore"), "{message}");
}

#[test]
fn a_folder_that_isnt_a_checkout_is_named() {
    let scratch = Scratch::new("check-folder");
    let message = checkout(Source::Folder(scratch.path.clone())).unwrap_err();
    assert!(message.contains("isn't a git checkout"), "{message}");
    assert!(checkout(Source::Download).is_err());
}
