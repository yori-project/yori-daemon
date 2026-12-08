//! Tests of finding torn output in what a person was shown.

use super::*;

#[test]
fn a_gap_in_what_was_shown_is_torn_output_and_a_redraw_is_not() {
    let stretch = |redraw: &[u8], live: &[u8]| Stretch { size: (20, 4), redraw: redraw.into(), live: live.into() };
    // Live output that goes on from where its redraw stopped, cut mid-number.
    let whole = [stretch(b"$ seq 11\r\n9\r\n1", b"0\r\n11\r\n$ "), stretch(b"8\r\n9\r\n$ ", b"")];
    assert_eq!(gap_in(&whole), None);
    let torn = [stretch(b"1\r\n2\r\n", b"3\r\n7\r\n8\r\n")];
    assert_eq!(gap_in(&torn).as_deref(), Some("after redraw 0, 7 came right after 3"));
    // A redraw taken between a line's `\r` and its `\n`.
    assert_eq!(gap_in(&[stretch(b"1\r\n2\r", b"\n3\r\n")]), None);
    // A stretch that stops mid-line, before the next redraw, isn't torn.
    let cut = [stretch(b"1\r\n", b"2\r\n3\r\n4"), stretch(b"40\r\n41\r\n", b"")];
    assert_eq!(gap_in(&cut), None);
}
