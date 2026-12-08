//! What a `[y/N]` takes as yes, what `yori trust add` reads from stdin, and how times are shown.

use super::*;

#[test]
fn only_y_is_yes() {
    assert!(is_yes("y\n") && is_yes(" y "));
    for no in ["Y", "yes", "", "n", "yy", "\n"] {
        assert!(!is_yes(no), "{no:?}");
    }
}

#[test]
fn trust_add_reads_what_is_dash_from_stdin_key_first() {
    let mut both = std::io::Cursor::new(b"KEY\nstudio name\n".to_vec());
    assert_eq!(from_stdin("-".into(), "-".into(), &mut both).unwrap(), ("KEY".into(), "studio name".into()));
    let mut name = std::io::Cursor::new(b"laptop\r\n".to_vec());
    assert_eq!(from_stdin("K".into(), "-".into(), &mut name).unwrap(), ("K".into(), "laptop".into()));
    let mut none = std::io::Cursor::new(Vec::new());
    assert!(from_stdin("-".into(), "x".into(), &mut none).is_err());
    assert_eq!(listening_port(&["[::]:4710".into()]), Some(4710));
    assert_eq!(listening_port(&["127.0.0.1:52011".into()]), Some(52011));
    assert_eq!(listening_port(&[]), None);
}

#[test]
fn times_are_shown_as_utc_dates() {
    assert_eq!(when(0), "1970-01-01 00:00");
    assert_eq!(when(1_793_862_925), "2026-11-05 07:15");
    assert_eq!(when(951_782_400), "2000-02-29 00:00");
}
