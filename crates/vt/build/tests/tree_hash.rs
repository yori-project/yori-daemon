use super::*;

fn entry(path: &str, mode: Mode, content: &[u8]) -> TreeEntry {
    TreeEntry::new(path.as_bytes(), mode, content).unwrap()
}

fn small_tree() -> Vec<TreeEntry> {
    vec![
        entry("a/b", Mode::Plain, b"x\n"),
        entry("c/d/e", Mode::Plain, b""),
        entry("a-b", Mode::Executable, b"#!/bin/sh\n"),
    ]
}

/// Worked out by hand from the format: `a-b` (0x2d) sorts before `a/b`
/// (0x2f) by bytes, though `Path` order would put `a/b` first.
const SMALL_TREE: &str = "fc4121f173095779f9774bfc03bb496683c0b9ed73f58fb19e9f0958831c00eb";

#[test]
fn a_small_trees_value() {
    assert_eq!(tree_sha256(small_tree()), SMALL_TREE);
}

#[test]
fn the_same_for_any_input_order() {
    let mut reversed = small_tree();
    reversed.reverse();
    assert_eq!(tree_sha256(reversed), SMALL_TREE);
}

#[test]
fn the_executable_bit_counts() {
    let mut plain = small_tree();
    plain[2] = entry("a-b", Mode::Plain, b"#!/bin/sh\n");
    assert_ne!(tree_sha256(plain), SMALL_TREE);
}

#[test]
fn every_byte_and_path_counts() {
    let mut changed = small_tree();
    changed[1] = entry("c/d/e", Mode::Plain, b" ");
    assert_ne!(tree_sha256(changed), SMALL_TREE);
    let mut moved = small_tree();
    moved[1] = entry("c/e", Mode::Plain, b"");
    assert_ne!(tree_sha256(moved), SMALL_TREE);
}

#[test]
fn a_path_that_isnt_utf8_or_holds_a_newline_is_refused() {
    let Err(message) = TreeEntry::new(b"bad\xff", Mode::Plain, b"") else { panic!("taken") };
    assert!(message.contains("isn't UTF-8"), "{message}");
    let Err(message) = TreeEntry::new(b"two\nlines", Mode::Plain, b"") else { panic!("taken") };
    assert!(message.contains("newline"), "{message}");
}
