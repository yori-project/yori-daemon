//! Tests of how a step that types reads.

use super::*;

#[test]
fn typing_reads_as_english() {
    assert_eq!(typing("echo hi\r"), "types \"echo hi\" and presses Enter");
    assert_eq!(typing("\x1dd"), "types \"\\u{1d}d\"");
}
