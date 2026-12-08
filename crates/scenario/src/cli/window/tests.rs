//! Tests of reading what a window printed, and how a terminal ended.

use super::*;

#[test]
fn reads_how_the_terminal_ended() {
    assert_eq!(ended("$ \n[terminal ended]"), Some(None));
    assert_eq!(ended("[terminal ended, exit code 2]"), Some(Some(2)));
    assert_eq!(ended("[detached]"), None);
}

#[test]
fn a_line_the_window_wrapped_at_a_space_is_written_whole_where_its_rows_lose_the_space() {
    let mut window = Window {
        purpose: Purpose::Command,
        command: "yori holders".to_string(),
        opened: Duration::ZERO,
        screen: yori_vt::Screen::new(80, 24).unwrap(),
        log: Vec::new(),
        titles: Vec::new(),
        exited: None,
        answers_pending: 0,
        asked_last: false,
    };
    // 79 characters, then a space as the 80th: the window wraps after it.
    let line = format!("{}cap of 32 would block you", "x".repeat(76));
    window.screen.feed(format!("first line\r\n{line}\r\n").as_bytes());
    assert_eq!(window.written().unwrap(), format!("first line\n{line}"));
    // As one line, the words across the wrap are found.
    assert_eq!(window.said().unwrap(), format!("first line{line}"));
    assert!(window.said().unwrap().contains("cap of 32"));
    // Read row by row, the space at the edge is trimmed away.
    assert!(
        window.printed().ends_with(&format!("{}cap\nof 32 would block you", "x".repeat(76))),
        "{}",
        window.printed()
    );
}
