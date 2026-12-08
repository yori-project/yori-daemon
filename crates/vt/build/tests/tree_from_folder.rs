use super::*;
use crate::scratch::{Scratch, make_executable};
use crate::tree_hash::tree_sha256;

/// The tree `tree_hash`'s own test works out by hand.
const SMALL_TREE: &str = "fc4121f173095779f9774bfc03bb496683c0b9ed73f58fb19e9f0958831c00eb";

fn small_tree(scratch: &Scratch) {
    scratch.write("tree/a/b", b"x\n");
    scratch.write("tree/c/d/e", b"");
    make_executable(&scratch.write("tree/a-b", b"#!/bin/sh\n"));
}

#[test]
fn a_folder_gives_the_trees_value() {
    let scratch = Scratch::new("folder-small");
    small_tree(&scratch);
    std::fs::create_dir_all(scratch.path.join("tree/empty/folder")).unwrap();
    assert_eq!(tree_sha256(tree_from_folder(&scratch.path.join("tree")).unwrap()), SMALL_TREE);
}

#[test]
fn a_link_is_refused() {
    let scratch = Scratch::new("folder-link");
    small_tree(&scratch);
    std::os::unix::fs::symlink("a/b", scratch.path.join("tree/link")).unwrap();
    let Err(message) = tree_from_folder(&scratch.path.join("tree")) else { panic!("a link was taken") };
    assert!(message.contains("neither a plain file nor a folder"), "{message}");
}

#[test]
fn a_path_holding_a_newline_is_refused() {
    let scratch = Scratch::new("folder-newline");
    scratch.write("tree/two\nlines", b"");
    assert!(tree_from_folder(&scratch.path.join("tree")).is_err());
}
