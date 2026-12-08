use super::*;

fn file(path: &str, text: &str) -> (String, Vec<u8>) {
    (path.to_string(), text.as_bytes().to_vec())
}

/// The kinds of line Ghostty's own two files hold at the pinned commit.
const GHOSTTY_LIKE: &str = "# Line endings\n*.zig text eol=lf\nCMakeLists.txt text eol=lf\n*.rc -text\n\
                            *.png binary\nbuild.zig.zon.nix linguist-generated=true\nvendor/** linguist-vendored\n";

#[test]
fn ghostty_like_files_pass() {
    let files = [file(".gitattributes", GHOSTTY_LIKE), file("test/fuzz/.gitattributes", "corpus/** binary\n")];
    refuse_archive_attributes(&files).unwrap();
}

#[test]
fn each_refused_attribute_refuses_at_the_root_and_nested() {
    for token in
        ["export-ignore", "export-subst", "ident", "filter=lfs", "filter", "eol=crlf", "working-tree-encoding=UTF-16"]
    {
        for path in [".gitattributes", "deep/folder/.gitattributes"] {
            let files = [file(path, &format!("# comment\n*.c text\nsrc/* {token}\n"))];
            let message = refuse_archive_attributes(&files).unwrap_err();
            assert_eq!(
                message,
                format!("{path} sets {token} (line 3), which changes what GitHub's archive of the commit holds")
            );
        }
    }
}

#[test]
fn a_macro_that_sets_one_refuses() {
    let files = [file(".gitattributes", "[attr]hidden export-ignore\n*.secret hidden\n")];
    assert!(refuse_archive_attributes(&files).unwrap_err().contains("sets export-ignore (line 1)"));
}

#[test]
fn unset_or_unspecified_passes() {
    let files = [file(".gitattributes", "*.c -ident !filter -export-ignore eol=lf\n")];
    refuse_archive_attributes(&files).unwrap();
}

#[test]
fn a_quoted_pattern_isnt_read_as_attributes() {
    let files = [file(".gitattributes", "\"name with ident inside\" text\n\"a \\\" quote\" binary\n")];
    refuse_archive_attributes(&files).unwrap();
    let files = [file(".gitattributes", "\"spaced name\" ident\n")];
    assert!(refuse_archive_attributes(&files).is_err());
}
