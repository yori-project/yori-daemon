//! Tests of reading the status line.

use super::*;

#[test]
fn reads_the_status_line() {
    let s = Status::parse("yori pair · kai drives · with kai, bob · alice asks to drive: ^] y · ^] ? keys").unwrap();
    assert_eq!(s.terminal, "pair");
    assert_eq!(s.program_title, None);
    assert_eq!(s.driver, Some(Driver::Named("kai".into())));
    assert_eq!(s.with, ["kai", "bob"]);
    assert_eq!(s.asked_by.as_deref(), Some("alice"));
    assert_eq!(s.note.as_deref(), Some("^] ? keys"));

    let s =
        Status::parse("yori pair · you drive · screen is 100×30, cropped · you're watching: ^] t to drive").unwrap();
    assert_eq!(s.driver, Some(Driver::Me));
    assert!(s.with.is_empty());
    assert_eq!(s.screen.as_deref(), Some("100×30, cropped"));
    assert_eq!(s.note.as_deref(), Some("you're watching: ^] t to drive"));

    let s = Status::parse("yori pair · ^] ? keys").unwrap();
    assert_eq!((s.driver, s.program_title), (None, None));
    assert_eq!(Status::parse("a program's own title"), None);
    // On another machine (`--on`): the machine comes after the terminal.
    let s = Status::parse("yori pair/2 on studio · alice drives · with alice · ^] ? keys").unwrap();
    assert_eq!((s.terminal.as_str(), s.on.as_deref()), ("pair/2", Some("studio")));
    assert_eq!(Status::parse("yori pair · ^] ? keys").unwrap().on, None);
}

#[test]
fn reads_the_programs_title_in_the_status_line() {
    let s = Status::parse("yori pair · make · alice drives · with alice · ^] ? keys").unwrap();
    assert_eq!(s.program_title.as_deref(), Some("make"));
    assert_eq!(s.driver, Some(Driver::Named("alice".into())));
    // A title with the separator in it, or that looks like who drives.
    let s = Status::parse("yori pair · vim · notes.md · bob drives · nobody drives · ^] ? keys").unwrap();
    assert_eq!(s.program_title.as_deref(), Some("vim · notes.md · bob drives"));
    assert_eq!(s.driver, Some(Driver::Nobody));
    // Before the CLI knows who is here.
    let s = Status::parse("yori pair · make · ^] ? keys").unwrap();
    assert_eq!((s.program_title.as_deref(), s.driver), (Some("make"), None));
}
