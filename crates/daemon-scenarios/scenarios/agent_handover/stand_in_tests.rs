use super::{contains_brief, received_brief};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;

#[test]
fn only_a_complete_nonempty_frame_supplies_the_brief() {
    assert_eq!(received_brief(b"\x04"), None);
    assert_eq!(received_brief(b"\x1b[200~unfinished"), None);
    assert_eq!(received_brief(b"\x1b[200~\x1b[201~"), None);
    let framed = "\x04\x1b[200~neutral α\nstep\tcheck\x1b[201~\x04";
    assert_eq!(received_brief(framed.as_bytes()), Some("neutral α\nstep\tcheck".as_bytes()));
}

#[test]
fn launch_value_checks_detect_the_complete_brief_without_formatting_values() {
    let brief = b"neutral-check-marker";
    assert!(!contains_brief([OsString::from("neutral-check")].into_iter(), brief));
    assert!(contains_brief([OsString::from("before-neutral-check-marker-after")].into_iter(), brief));
    let mut non_unicode = vec![0xff];
    non_unicode.extend_from_slice(brief);
    assert!(contains_brief([OsString::from_vec(non_unicode)].into_iter(), brief));
}
