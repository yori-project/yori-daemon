use super::*;

/// The person's window: a terminal of `window` that already shows
/// something of its own, with a look of its own.
fn window(window: (u16, u16)) -> yori_vt::Screen {
    let mut w = yori_vt::Screen::new(window.0, window.1).unwrap();
    w.feed(b"\x1b]4;1;rgb:01/02/03\x1b\\\x1b[6 q$ my shell\r\n");
    w
}

/// What a cropped window at `at` shows of `program`.
fn cropped_rows(program: &yori_vt::Screen, at: Origin, window: (u16, u16)) -> Vec<String> {
    let rows = program.rows();
    rows[usize::from(at.row)..][..usize::from(window.1)]
        .iter()
        .map(|r| r.chars().skip(usize::from(at.col)).take(usize::from(window.0)).collect::<String>())
        .map(|r| r.trim_end().to_string())
        .collect()
}

#[test]
fn a_window_that_fits_gets_the_bytes_and_switches_to_a_crop_and_back() {
    let mut w = window((40, 6));
    w.feed(b"\x1b[?1049h");
    let mut look = Look::default();
    let mut out = Vec::new();
    let mut s = Shown::new((40, 6)).unwrap();
    s.window = (40, 6);
    let mut program = yori_vt::Screen::new(40, 6).unwrap();
    program.feed(b"$ ls\r\n");
    s.redraw(&mut out, &mut look, (40, 6), &program.redraw()).unwrap();
    let live = b"left-0123456789012345678901-right\r\n$ ";
    program.feed(live);
    assert!(!s.output(&mut out, &mut look, live).unwrap());
    // Straight through: exactly the bytes.
    assert!(out.ends_with(live));
    w.feed(&out);
    assert_eq!(w.rows(), program.rows());

    // The window shrinks: the part that fits, around the cursor.
    out.clear();
    s.refit(&mut out, &mut look, (40, 6), (20, 3), false).unwrap();
    w.resize(20, 3).unwrap();
    w.feed(&out);
    assert_eq!(s.crop, Some(Origin { col: 0, row: 0 }));
    assert_eq!(w.rows(), ["$ ls", "left-012345678901234", "$"]);
    assert_eq!(w.cursor(), (2, 2));
    // Typing past the right edge pans to follow the cursor.
    out.clear();
    let typed = b"echo a-long-command-past-the-edge";
    program.feed(typed);
    s.output(&mut out, &mut look, typed).unwrap();
    // Nothing is drawn until the batch is done.
    assert!(s.must_draw() && !out.windows(8).any(|w| w == b"\x1b[?2026h"));
    s.draw_now(&mut out).unwrap();
    w.feed(&out);
    let at = Origin { col: 16, row: 0 };
    assert_eq!(s.crop, Some(at));
    assert_eq!(w.rows(), cropped_rows(&program, at, (20, 3)));
    assert_eq!(w.cursor(), (19, 2));

    // It fits again: a fresh redraw, then the bytes pass straight through.
    out.clear();
    s.refit(&mut out, &mut look, (40, 6), (40, 6), false).unwrap();
    w.resize(40, 6).unwrap();
    w.feed(&out);
    assert!(s.crop.is_none());
    assert_eq!(w.rows(), program.rows());
    assert_eq!(w.cursor(), program.cursor());
    out.clear();
    s.output(&mut out, &mut look, b" more").unwrap();
    assert_eq!(out, b" more");
    // Straight through, but never a clipboard read, however it is split.
    out.clear();
    s.output(&mut out, &mut look, b"a\x1b]52;c").unwrap();
    s.output(&mut out, &mut look, b";?\x1b\\b\x1b]52;c;aGk=\x07").unwrap();
    // The ESC that ends the read stays: with the backslash after it, an ST
    // that does nothing.
    assert_eq!(out, b"a\x1b\x1b\\b\x1b]52;c;aGk=\x07");
}

#[test]
fn a_crop_still_passes_the_look_and_the_keys_modes() {
    let mut look = Look::default();
    let mut out = Vec::new();
    let mut s = Shown::new((40, 6)).unwrap();
    s.window = (20, 3);
    s.crop = Some(Origin::default());
    s.redraw(&mut out, &mut look, (40, 6), &yori_vt::Screen::new(40, 6).unwrap().redraw()).unwrap();
    out.clear();
    s.output(&mut out, &mut look, b"\x1b]4;1;#ff0000\x07\x1b[?2004h\x1b[?1049h\x1b[2;2Hvim\x1b]52;c;?\x07\x1b[c")
        .unwrap();
    s.draw_now(&mut out).unwrap();
    let out = String::from_utf8_lossy(&out);
    assert!(out.starts_with("\x1b]4;1;#ff0000\x1b\\\x1b[?2004h\x1b[?2026h"), "{out:?}");
    assert!(!out.contains("52;") && !out.contains("\x1b[c"), "{out:?}");
    assert!(!out.contains("1049"), "{out:?}");
    // What was passed is noted, to be put back.
    assert_eq!(String::from_utf8(look.undo()).unwrap(), "\x1b]104;1\x1b\\");
}

#[test]
fn detaching_puts_the_persons_look_back() {
    let mut w = window((40, 6));
    let before = w.redraw();
    // What `RawTerminal` writes as it starts.
    w.feed(b"\x1b[?1049h");
    let mut look = Look::default();
    look.own.reply(&Scan::default().feed(b"\x1b]4;1;rgb:01/02/03\x1b\\")[0]);
    look.own.reply(&Scan::default().feed(b"\x1bP1$r6 q\x1b\\")[0]);
    let mut out = Vec::new();
    let mut s = Shown::new((40, 6)).unwrap();
    s.window = (40, 6);
    s.redraw(&mut out, &mut look, (40, 6), &yori_vt::Screen::new(40, 6).unwrap().redraw()).unwrap();
    s.output(&mut out, &mut look, b"\x1b]4;1;#ff0000\x07\x1b]4;9;#00ff00\x07\x1b[1 q").unwrap();
    w.feed(&out);
    assert_ne!(w.redraw(), before);
    // What `RawTerminal` writes as it goes.
    w.feed(&look.undo());
    w.feed(b"\x1b[?1049l");
    assert_eq!(w.redraw(), before);
}

#[test]
fn a_redraw_first_puts_back_what_the_session_changed() {
    let mut look = Look::default();
    let mut out = Vec::new();
    let mut s = Shown::new((40, 6)).unwrap();
    s.window = (40, 6);
    s.output(&mut out, &mut look, b"\x1b]11;#102030\x07").unwrap();
    out.clear();
    let mut program = yori_vt::Screen::new(40, 6).unwrap();
    program.feed(b"\x1b]4;3;#aabbcc\x07fresh");
    s.redraw(&mut out, &mut look, (40, 6), &program.redraw()).unwrap();
    let out = String::from_utf8_lossy(&out).into_owned();
    assert!(out.starts_with(&format!("\x1b]111\x1b\\{}", String::from_utf8_lossy(CLEAR))), "{out:?}");
    // Now only what the new redraw set is the session's.
    assert_eq!(String::from_utf8(look.undo()).unwrap(), "\x1b]104;3\x1b\\");
}
