//! `yori exec`'s exit code, how names are printed, and the bound on what is read for sending.

use super::exec::exit_code;
use super::*;
use yori_proto::ExecEnd;

#[test]
fn the_exit_code_is_the_commands_or_says_how_it_ended() {
    let end = |code, signal, timed_out| ExecEnd { code, signal, timed_out, stdout_cut: false, stderr_cut: false };
    assert_eq!(exit_code(&end(Some(3), None, false)), 3);
    assert_eq!(exit_code(&end(None, Some(9), false)), 137);
    assert_eq!(exit_code(&end(None, Some(1), true)), 124);
    assert_eq!(exit_code(&end(None, None, false)), 1);
}

#[test]
fn names_are_printed_with_their_control_characters_escaped() {
    assert_eq!(shown("shot.png"), "shot.png");
    assert_eq!(shown("a\x1b[2Jb\nc\x7f"), "a\\u{1b}[2Jb\\nc\\u{7f}");
    assert_eq!(shown("caf\u{e9}"), "caf\u{e9}");
}

#[test]
fn input_over_its_bound_is_refused_before_anything_is_sent() {
    assert_eq!(read_at_most(&b"abc"[..], 3, "x").unwrap(), b"abc");
    assert!(read_at_most(&b"abcd"[..], 3, "the input").unwrap_err().to_string().contains("bigger than"));
}
