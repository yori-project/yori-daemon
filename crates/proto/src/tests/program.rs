use super::*;

#[test]
fn program_names_are_bounded_text_with_nothing_that_could_act_on_a_terminal_or_forge_a_line() {
    assert_eq!(program_text("vim").as_deref(), Some("vim"));
    assert_eq!(program_text("\u{1b}]2;x\u{7}").as_deref(), Some("?]2;x?"));
    assert_eq!(program_text("a\u{202e}b\u{2066}c\u{200f}d\u{feff}e\u{2028}").as_deref(), Some("a?b?c?d?e?"));
    // Tag characters (which can spell text nobody sees), interlinear
    // annotations, and the rest of the format category.
    assert_eq!(program_text("vim\u{e0041}\u{e0020}\u{e007f}").as_deref(), Some("vim???"));
    assert_eq!(program_text("\u{fff9}a\u{fffa}b\u{fffb}").as_deref(), Some("?a?b?"));
    assert_eq!(program_text("\u{600}\u{110bd}\u{1d173}\u{2064}").as_deref(), Some("????"));
    // What isn't a format character stays: letters, marks, emoji.
    assert_eq!(program_text("naïve-日本-é\u{301}-🦀").as_deref(), Some("naïve-日本-é\u{301}-🦀"));
    assert_eq!(program_text("café").as_deref(), Some("café"));
    assert_eq!(program_text(""), None);
    let cut = program_text(&"é".repeat(200)).unwrap();
    assert!(cut.len() <= MAX_PROGRAM_NAME && cut.chars().all(|c| c == 'é'), "{}", cut.len());
    let sent = Program { name: "\u{202e}vim".into(), script: Some(String::new()) };
    assert_eq!(sent.cleaned(), Some(Program { name: "?vim".into(), script: None }));
    assert_eq!(Program { name: String::new(), script: Some("x".into()) }.cleaned(), None);
}
