//! A message's words as they may be shown: what someone
//! else wrote never moves a cursor, sets a colour or turns a line around.

/// What stands for each character that mustn't be shown.
const REPLACED: char = '\u{fffd}';

/// `text` (a message's, or the title of the terminal it came from) with
/// every unsafe character (`yori_net::name::is_unsafe_char`: a control
/// character, a line or paragraph separator, a format character such as a
/// bidirectional mark, a zero-width or a tag character) replaced by
/// U+FFFD, but for line breaks, kept for the caller to lay its lines out.
pub fn shown(text: &str) -> String {
    let safe = |c: char| c == '\n' || !yori_net::name::is_unsafe_char(c);
    text.chars().map(|c| if safe(c) { c } else { REPLACED }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_and_overrides_are_replaced_and_line_breaks_kept() {
        assert_eq!(shown("plain words"), "plain words");
        assert_eq!(shown("red \u{1b}[31mtext\u{7}"), "red \u{fffd}[31mtext\u{fffd}");
        assert_eq!(shown("one\ntwo\r\n\u{202e}three"), "one\ntwo\u{fffd}\n\u{fffd}three");
        // Invisible to people, read by a program: tags, zero widths, marks.
        let hidden = "run\u{e0072}\u{e006d}\u{200b}\u{200e}\u{2028}\u{feff}\u{61c}";
        assert_eq!(shown(hidden), format!("run{}", "\u{fffd}".repeat(7)));
    }
}
