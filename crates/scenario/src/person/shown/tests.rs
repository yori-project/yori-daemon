//! Tests of reading the text a terminal showed, and the clipboard reads, out
//! of its bytes.

use super::*;

#[test]
fn escape_sequences_dont_hide_text() {
    assert_eq!(shown(b"a\x1b[1;31mb\x1b[0mc\x1b]0;title\x07d\x1b]2;t\x1b\\e\x1b7f"), "abcdef");
    assert_eq!(shown(b"cut\x1b["), "cut");
}

#[test]
fn clipboard_reads_are_found_and_writes_are_not() {
    assert!(clipboard_read(b"a\x1b]52;c;?\x07b").is_some());
    assert!(clipboard_read(b"\x1b]52;;?\x1b\\").is_some());
    assert!(clipboard_read(b"\x1b[\x9d52;!;\x01?\x07").is_some());
    assert!(clipboard_read(b"x\x1b]52;c;?").is_some(), "one that could still be ended");
    assert_eq!(clipboard_read(b"\x1b]52;c;aGk=\x07\x1b]52;c;?x\x07\x1b]52;c;\x1b\\\x1b]4;1;?\x07"), None);
}
