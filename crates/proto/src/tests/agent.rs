use super::*;

#[test]
fn a_reports_text_is_kept_without_control_or_format_characters_and_cut_on_a_character() {
    assert_eq!(agent_text("  Fix the login bug ", MAX_AGENT_TITLE).as_deref(), Some("Fix the login bug"));
    assert_eq!(agent_text("a\u{7}b\nc\u{202e}d\u{200b}e", 10).as_deref(), Some("abcde"));
    assert_eq!(agent_text("\u{1b}\u{202e} ", 10), None);
    assert_eq!(agent_text("", 10), None);
    // Cut at a character, never inside one, and marked.
    let long = "é".repeat(MAX_AGENT_TITLE + 5);
    let cut = agent_text(&long, MAX_AGENT_TITLE).unwrap();
    assert_eq!(cut.chars().count(), MAX_AGENT_TITLE);
    assert!(cut.ends_with(AGENT_TEXT_CUT) && cut.starts_with('é'));
    let exact = "x".repeat(MAX_AGENT_MSG);
    assert_eq!(agent_text(&exact, MAX_AGENT_MSG).as_deref(), Some(exact.as_str()));
    // Wide characters count as one each.
    assert_eq!(agent_text("日本語テキスト", 4).as_deref(), Some("日本語…"));
}
