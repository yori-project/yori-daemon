//! Cropping a screen to a smaller window, and what of the program's output still passes.

use super::*;

fn screen(cols: u16, rows: u16, bytes: &[u8]) -> Screen {
    let mut s = Screen::new(cols, rows).unwrap();
    s.feed(bytes);
    s
}

/// What a window of `window` shows after drawing `s` cropped at `at`,
/// over garbage.
fn shown(s: &Screen, at: Origin, window: (u16, u16)) -> Screen {
    let mut w = screen(window.0, window.1, b"\x1b[41mgarbage everywhere garbage everywhere garbage\x1b[0m\r\nmore");
    w.feed(&Cropper::default().render(s, at, window));
    w
}

#[test]
fn blank_rows_at_the_bottom_are_drawn_blank_too() {
    let s = screen(10, 4, b"top");
    let w = shown(&s, Origin { col: 0, row: 0 }, (5, 4));
    assert_eq!(w.rows(), ["top", "", "", ""]);
    assert_eq!(shown(&screen(2, 2, b""), Origin::default(), (1, 2)).rows(), ["", ""]);
}

#[test]
fn a_window_that_fits_needs_no_crop() {
    assert!(fits((80, 24), (80, 24)));
    assert!(fits((100, 30), (80, 24)));
    assert!(!fits((79, 24), (80, 24)));
    assert!(!fits((100, 23), (80, 24)));
}

#[test]
fn the_view_follows_the_cursor() {
    let (screen, window) = ((120, 40), (80, 24));
    let o = |col, row| Origin { col, row };
    // A shell at the bottom: the bottom rows show.
    assert_eq!(follow(o(0, 0), (2, 39), screen, window), o(0, 16));
    // Still in view: nothing moves.
    assert_eq!(follow(o(0, 16), (79, 20), screen, window), o(0, 16));
    // Past the right edge: just enough to show it.
    assert_eq!(follow(o(0, 16), (85, 20), screen, window), o(6, 16));
    assert_eq!(follow(o(6, 16), (119, 39), screen, window), o(40, 16));
    // Back near the start: back to the start.
    assert_eq!(follow(o(40, 16), (3, 2), screen, window), o(0, 0));
    // Left of the view but far from the start: just enough.
    assert_eq!(follow(o(40, 16), (90, 30), screen, window), o(40, 16));
    assert_eq!(follow(o(40, 16), (85, 30), screen, window), o(40, 16));
    assert_eq!(follow(o(40, 16), (82, 30), screen, window), o(40, 16));
    assert_eq!(follow(o(40, 30), (82, 28), (120, 80), window), o(40, 28));
    // A side that fits doesn't move.
    assert_eq!(follow(o(0, 0), (100, 39), (120, 20), (80, 24)), o(21, 0));
    // Nothing past the screen's edge.
    assert_eq!(follow(o(70, 30), (119, 39), screen, window), o(40, 16));
}

#[test]
fn the_part_that_fits_is_drawn() {
    let mut text = String::new();
    for r in 0..10 {
        text.push_str(&format!("\r\n{r}:{}", "abcdefghij".repeat(4)));
    }
    let s = screen(42, 11, text.as_bytes());
    let w = shown(&s, Origin { col: 5, row: 3 }, (20, 6));
    let want: Vec<String> = s.rows()[3..9].iter().map(|r| r.chars().skip(5).take(20).collect()).collect();
    assert_eq!(w.rows(), want);
    // The cursor is past the window's right edge, so it is hidden there.
    assert!(!w.cursor_visible());
    let w = shown(&s, Origin { col: 22, row: 5 }, (20, 6));
    assert_eq!(w.rows()[5], s.rows()[10].chars().skip(22).collect::<String>());
    assert_eq!(w.cursor(), (42 - 22 - 1, 5));
    assert!(w.cursor_visible());
}

/// The cursor inside the view is drawn where it is, counted from the
/// view's top left, and shown.
#[test]
fn the_cursor_in_view_is_drawn_at_its_place_in_the_view() {
    let s = screen(30, 5, b"\x1b[3;13H");
    assert_eq!(s.cursor(), (12, 2));
    let w = shown(&s, Origin { col: 5, row: 1 }, (10, 3));
    assert_eq!(w.cursor(), (7, 1));
    assert!(w.cursor_visible());
}

#[test]
fn styles_carry_into_the_crop() {
    let s = screen(30, 2, b"plain \x1b[1;31mbold red text\x1b[0m \x1b[44m  blue  \x1b[K\x1b[0m");
    let w = shown(&s, Origin { col: 11, row: 0 }, (12, 2));
    assert_eq!(w.rows()[0], "red text   b");
    let styled = String::from_utf8_lossy(&w.styled()).into_owned();
    assert!(styled.starts_with("\x1b[0m\x1b[1m\x1b[38;5;1mred text"), "{styled:?}");
    assert!(styled.contains("\x1b[48;5;4m"), "{styled:?}");
}

#[test]
fn wide_characters_and_marks_are_cut_cleanly() {
    let s = screen(20, 1, "ab日本語e\u{301}xyz".as_bytes());
    // 日 is at columns 2–3, 本 4–5, 語 6–7, é 8, x 9.
    let w = shown(&s, Origin { col: 3, row: 0 }, (6, 1));
    assert_eq!(w.rows()[0], " 本語e\u{301}");
    let w = shown(&s, Origin { col: 0, row: 0 }, (5, 1));
    assert_eq!(w.rows()[0], "ab日");
    let w = shown(&s, Origin { col: 8, row: 0 }, (4, 1));
    assert_eq!(w.rows()[0], "e\u{301}xyz");
}

#[test]
fn a_link_carries_into_the_crop() {
    let s = screen(30, 1, b"see \x1b]8;;https://a.example\x1b\\the long link\x1b]8;;\x1b\\ end");
    let w = shown(&s, Origin { col: 8, row: 0 }, (10, 1));
    assert_eq!(w.rows()[0], "long link");
    assert!(String::from_utf8_lossy(&w.styled()).contains("a.example"));
}

fn passed(out: &[u8]) -> String {
    let passed: Vec<u8> = Scan::default().feed(out).iter().filter_map(passes).flat_map(|b| b.into_owned()).collect();
    String::from_utf8_lossy(&passed).into_owned()
}

#[test]
fn only_what_isnt_drawing_passes() {
    let out = b"text\r\n\x1b[1;31m\x1b[2J\x1b[5;5H\x1b]2;title\x07\x1b]4;1;#123\x07\x1b[?1;6;25;1000;2004h\x1b[4h\x1b[20h\x07\x1b[5 q\x1b[>4;2m\x1b[=1u\x1b]8;;x\x1b\\\x1bPq#0;2;0;0;0~\x1b\\\x1b=\x1b(0\x1b]52;c;aGk=\x1b[0m";
    assert_eq!(
        passed(out),
        "\x1b]4;1;#123\x1b\\\x1b[?1;1000;2004h\x1b[20h\x07\x1b[5 q\x1b[>4;2m\x1b[=1u\x1b=\x1b]52;c;aGk=\x1b\\"
    );
}

#[test]
fn the_programs_queries_and_clipboard_reads_dont_pass() {
    let queries = b"\x1b[c\x1b[>c\x1b[=c\x1b[0c\x1b[6n\x1b[5n\x1b[?6n\x1b[?2004$p\x1b[4$p\x1b[>q\x1b[?u\x1bZ\x1bP$q q\x1b\\\x1bP+q544e\x1b\\\x1b]4;1;?\x07\x1b]10;?\x1b\\\x1b]11;?\x07\x1b]52;c;?\x07\x1b]52;;?\x1b\\\x1b[14t";
    assert_eq!(passed(queries), "");
    // What sets a colour still passes, without the query beside it.
    assert_eq!(passed(b"\x1b]4;1;?;2;#00ff00\x07"), "\x1b]4;2;#00ff00\x1b\\");
    assert_eq!(passed(b"\x1b]10;?;#000000\x07"), "\x1b]11;#000000\x1b\\");
}

/// The cells `from..from + n` of a row of text in which `日` is two
/// columns wide and everything else one; a wide character cut by
/// either edge shows as a blank.
fn cells(row: &str, from: usize, n: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    for ch in row.chars() {
        let w = if ch == '日' { 2 } else { 1 };
        let (start, end) = (col, col + w);
        col = end;
        if end <= from || start >= from + n {
            continue;
        }
        if start < from || end > from + n {
            out.extend(std::iter::repeat_n(' ', end.min(from + n) - start.max(from)));
        } else {
            out.push(ch);
        }
    }
    out.trim_end().to_string()
}

proptest::proptest! {
    #[test]
    fn a_crop_shows_exactly_the_cells_in_view(
        cols in 2u16..60,
        rows in 1u16..12,
        lines in proptest::collection::vec("[a-z 日]{0,70}", 0..14),
        at in (0u16..60, 0u16..12),
        window in (1u16..60, 1u16..12),
    ) {
        let s = screen(cols, rows, lines.join("\r\n").as_bytes());
        let window = (window.0.min(cols), window.1.min(rows));
        let at = Origin { col: at.0.min(cols - window.0), row: at.1.min(rows - window.1) };
        let w = shown(&s, at, window);
        let want: Vec<String> = s.rows()[usize::from(at.row)..][..usize::from(window.1)]
            .iter()
            .map(|r| cells(r, usize::from(at.col), usize::from(window.0)))
            .collect();
        proptest::prop_assert_eq!(w.rows(), want);
    }
}
