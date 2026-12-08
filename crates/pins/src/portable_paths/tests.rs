use super::*;
use crate::tree_hash::Mode;

fn entries(paths: &[&str]) -> Vec<TreeEntry> {
    paths.iter().map(|p| TreeEntry::new(p.as_bytes(), Mode::Plain, b"").unwrap()).collect()
}

#[test]
fn ghostty_like_paths_pass() {
    let paths =
        ["build.zig", "src/terminal/Screen.zig", "src/terminal/screen_test.zig", "pkg/simdutf/vendor/simdutf.h"];
    refuse_unportable_paths(&entries(&paths)).unwrap();
}

#[test]
fn a_path_that_isnt_ascii_is_refused() {
    let message = refuse_unportable_paths(&entries(&["docs/caf\u{e9}.md"])).unwrap_err();
    assert!(message.contains("isn't an ASCII path"), "{message}");
}

#[test]
fn two_files_differing_only_in_case_are_refused() {
    let message = refuse_unportable_paths(&entries(&["src/README.md", "src/readme.md"])).unwrap_err();
    assert_eq!(
        message,
        "src/README.md and src/readme.md differ only in case, so a file system that ignores case holds one of them"
    );
}

#[test]
fn folders_differing_only_in_case_are_refused() {
    let message = refuse_unportable_paths(&entries(&["Src/a.zig", "src/b.zig"])).unwrap_err();
    assert!(message.starts_with("Src and src differ only in case"), "{message}");
    assert!(refuse_unportable_paths(&entries(&["include", "Include/x.h"])).is_err(), "a file and a folder");
}
