//! Tests of reading what `yori ls` and `yori holders` printed.

use super::*;

#[test]
fn reads_the_names_yori_ls_printed() {
    let printed = "work\t1 terminal\talice (owner)\n  work/1\t/bin/sh\t80x24\talice drives, 1 attached\n\
                   notes\t2 terminals\tnobody in it\n  notes/1\tcat\t80x24\tnobody attached\n  notes/tests\tcat\t80x24\tnobody attached";
    assert_eq!(ls_names(printed), ["work", "work/1", "notes", "notes/1", "notes/tests"]);
    assert!(ls_names("no sessions; start one with `yori new`").is_empty());
}

#[test]
fn yori_holders_is_read_by_terminal_name() {
    let by_address =
        "daemon 0.1.0\nterminal forks/1: at most 32 processes and threads, in its own cgroup; hit its process cap";
    let by_name =
        "daemon 0.1.0\nterminal forks: at most 32 processes and threads, in its own cgroup; hit its process cap";
    assert_eq!(read_holders(by_address), by_name);
    assert_eq!(read_holders(by_name), by_name);
    // Only an address: a name with a slash in it, or a number not
    // followed by `:`, is left as it is.
    assert_eq!(read_holders("terminal a/b: x terminal c/2 y"), "terminal a/b: x terminal c/2 y");
}
