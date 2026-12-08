use super::*;

#[test]
fn focus_reports_are_taken_out_of_the_keys_in_order() {
    let (rest, reports) = focus_reports(b"a\x1b[Ob\x1b[I\x1b[A\x1b[");
    assert_eq!((rest.as_slice(), reports.as_slice()), (&b"ab\x1b[A\x1b["[..], &[false, true][..]));
    assert_eq!(focus_reports(b"plain"), (b"plain".to_vec(), vec![]));
}

#[test]
fn a_window_sees_each_turn_once_while_it_has_the_focus() {
    // Focused until a report says otherwise.
    let mut s = Seeing::new();
    assert_eq!(s.next_seen(), None, "no agent");
    s.turns = Some(0);
    assert_eq!(s.next_seen(), None, "no turn has ended");
    s.turns = Some(2);
    assert_eq!(s.next_seen(), Some(2));
    assert_eq!(s.next_seen(), None, "told once");
    s.focused = false;
    s.turns = Some(3);
    assert_eq!(s.next_seen(), None, "not while another window has the focus");
    s.focused = true;
    assert_eq!(s.next_seen(), Some(3), "seen once it is back");
}

#[test]
fn ctrl_bracket_then_a_letter_is_yoris_and_everything_else_goes_in_order() {
    let mut p = false;
    assert_eq!(chords(b"ls\r", &mut p), (b"ls\r".to_vec(), vec![]));
    assert_eq!(chords(&[b'a', PREFIX, b't', b'b'], &mut p), (b"ab".to_vec(), vec![Action::Take]));
    // `^] ^]` sends one; anything else after `^]` says the keys.
    assert_eq!(chords(&[PREFIX, PREFIX, PREFIX, b'x'], &mut p), (vec![PREFIX], vec![Action::Help]));
    for (key, action) in
        [(b'd', Action::Detach), (b'r', Action::Release), (b'y', Action::HandOver), (b'n', Action::NotNow)]
    {
        assert_eq!(chords(&[PREFIX, key], &mut p), (vec![], vec![action]));
    }
    // Split across reads: the `^]` waits for the next.
    assert_eq!(chords(&[b'x', PREFIX], &mut p), (b"x".to_vec(), vec![]));
    assert!(p);
    assert_eq!(chords(b"d", &mut p), (vec![], vec![Action::Detach]));
    assert!(!p);
}
