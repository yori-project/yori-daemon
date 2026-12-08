//! The render state: dirty tracking, row ids across
//! scrolling, cells and styles for rich content, the cursor, colours, the
//! selection, synchronized output, and the pane's own scroll position.

use yori_vt::{
    Color, CursorShape, DefaultColors, Dirty, RenderState, Rgb, RowId, Screen, Scroll, Style, Underline, Width,
};

/// A screen of `cols` × `rows` showing `output`, and a render state that
/// has drawn it.
fn drawn(cols: u16, rows: u16, output: &[u8]) -> (Screen, RenderState) {
    let mut screen = Screen::new(cols, rows).unwrap();
    screen.feed(output);
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    state.frame_done();
    (screen, state)
}

/// Each row's id and text.
fn ids(state: &mut RenderState) -> Vec<(RowId, String)> {
    let mut out = Vec::new();
    let mut rows = state.rows();
    while let Some(mut row) = rows.next() {
        out.push((row.id(), row.text()));
    }
    out
}

/// The cells of row `y`, owned: `(text, width, style, fg, bg, selected,
/// hyperlink)`.
type Owned = (String, Width, Style, Option<Rgb>, Option<Rgb>, bool, bool);

fn cells(state: &mut RenderState, y: u16) -> Vec<Owned> {
    let mut rows = state.rows();
    while let Some(mut row) = rows.next() {
        if row.y() != y {
            continue;
        }
        let mut out = Vec::new();
        let mut cells = row.cells();
        while let Some(c) = cells.next() {
            assert_eq!(usize::from(c.col), out.len(), "cells come left to right, one per column");
            out.push((c.text.to_string(), c.width, c.style, c.fg, c.bg, c.selected, c.hyperlink));
        }
        return out;
    }
    panic!("no row {y}");
}

#[test]
fn a_first_update_is_full_and_matches_the_screen() {
    let mut screen = Screen::new(20, 4).unwrap();
    screen.feed(b"one\r\ntwo\r\n  three");
    let mut state = RenderState::new().unwrap();
    assert_eq!(state.size(), (0, 0));
    state.update(&mut screen).unwrap();
    assert_eq!(state.size(), (20, 4));
    assert_eq!(state.dirty(), Dirty::Full);
    assert_eq!(state.dirty_rows(), [0, 1, 2, 3]);
    assert_eq!(state.text(), screen.rows());
}

#[test]
fn one_changed_row_marks_one_row_and_a_frame_clears_the_marks() {
    let (mut screen, mut state) = drawn(20, 5, b"a\r\nb\r\nc\r\nd");
    assert_eq!(state.dirty(), Dirty::Clean);
    assert!(state.dirty_rows().is_empty());

    // Nothing new: still clean.
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Clean);

    // Typing on the cursor's row changes that row alone.
    screen.feed(b"x");
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Partial);
    assert_eq!(state.dirty_rows(), [3]);
    assert_eq!(state.text()[3], "dx");

    // Marks add up until the frame is drawn.
    screen.feed(b"\x1b7\x1b[1;1HA\x1b8");
    state.update(&mut screen).unwrap();
    let dirty = state.dirty_rows();
    assert!(dirty.contains(&0) && dirty.contains(&3), "{dirty:?}");
    assert!(!dirty.contains(&1) && !dirty.contains(&2), "{dirty:?}");

    state.frame_done();
    assert_eq!(state.dirty(), Dirty::Clean);
    assert!(state.dirty_rows().is_empty());
    assert_eq!(state.text(), screen.rows());
}

#[test]
fn a_status_line_rewritten_elsewhere_marks_its_row() {
    // A program redrawing a status row: save the cursor, move, write,
    // restore.
    let (mut screen, mut state) = drawn(30, 6, b"$ ");
    screen.feed(b"\x1b7\x1b[6;1H\x1b[2Kstatus 1\x1b8");
    state.update(&mut screen).unwrap();
    let dirty = state.dirty_rows();
    assert!(dirty.contains(&5), "{dirty:?}");
    assert!(dirty.len() <= 2, "only the status row and the cursor's: {dirty:?}");
    assert_eq!(state.text()[5], "status 1");
}

#[test]
fn row_ids_stay_with_their_rows_as_output_scrolls() {
    let (mut screen, mut state) = drawn(10, 3, b"1\r\n2\r\n3");
    let before = ids(&mut state);
    assert_eq!(before.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
    let distinct: std::collections::HashSet<_> = before.iter().map(|(id, _)| *id).collect();
    assert_eq!(distinct.len(), 3, "every row has its own id");

    screen.feed(b"\r\n4");
    state.update(&mut screen).unwrap();
    let after = ids(&mut state);
    assert_eq!(after.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["2", "3", "4"]);
    // Rows "2" and "3" moved up one and kept their ids; "4" is new.
    assert_eq!(after[0].0, before[1].0);
    assert_eq!(after[1].0, before[2].0);
    assert!(!before.iter().any(|(id, _)| *id == after[2].0));
}

#[test]
fn row_ids_stay_with_their_rows_as_the_view_scrolls() {
    let mut screen = Screen::new(10, 3).unwrap();
    screen.feed(b"1\r\n2\r\n3\r\n4\r\n5");
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    state.frame_done();
    let live = ids(&mut state);
    assert_eq!(live.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["3", "4", "5"]);
    assert!(screen.viewport_at_bottom());

    screen.scroll_viewport(Scroll::Rows(-2));
    assert!(!screen.viewport_at_bottom());
    let bar = screen.scrollbar();
    assert_eq!((bar.total, bar.offset, bar.len), (5, 0, 3));
    state.update(&mut screen).unwrap();
    let up = ids(&mut state);
    assert_eq!(up.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
    assert_eq!(up[2].0, live[0].0, "row 3 keeps its id in the scrollback");
    // The cursor is on row "5", out of view; the live screen is unchanged.
    assert_eq!(state.cursor().position, None);
    assert_eq!(screen.rows(), ["3", "4", "5"]);

    // Output doesn't move a view scrolled up.
    screen.feed(b"\r\n6");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["1", "2", "3"]);

    screen.scroll_viewport(Scroll::Bottom);
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["4", "5", "6"]);
    screen.scroll_viewport(Scroll::Top);
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["1", "2", "3"]);
}

#[test]
fn the_view_steps_between_the_prompts_a_shell_marks() {
    // Three commands, each prompt marked as a shell does (OSC 133;A at the
    // prompt, B where the command starts, C as its output starts).
    let mut screen = Screen::new(12, 3).unwrap();
    for (n, out) in [(1, "a"), (2, "b"), (3, "c")] {
        screen.feed(format!("\x1b]133;A\x07${n}\x1b]133;B\x07\x1b]133;C\x07\r\n{out}1\r\n{out}2\r\n").as_bytes());
    }
    screen.feed(b"\x1b]133;A\x07$4\x1b]133;B\x07");
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    assert!(screen.viewport_at_bottom());

    screen.scroll_viewport(Scroll::Prompts(-1));
    state.update(&mut screen).unwrap();
    assert_eq!(state.text()[0], "$3", "{:?}", state.text());
    screen.scroll_viewport(Scroll::Prompts(-1));
    state.update(&mut screen).unwrap();
    assert_eq!(state.text()[0], "$2", "{:?}", state.text());
    screen.scroll_viewport(Scroll::Prompts(1));
    state.update(&mut screen).unwrap();
    assert_eq!(state.text()[0], "$3", "{:?}", state.text());

    // Unmarked output has no prompts to step to: the view stays put.
    let mut plain = Screen::new(12, 3).unwrap();
    plain.feed(b"$ ls\r\n1\r\n2\r\n3\r\n$ ");
    plain.scroll_viewport(Scroll::Prompts(-1));
    assert!(plain.viewport_at_bottom());
}

#[test]
fn another_update_of_the_same_screen_makes_the_next_one_full() {
    let (mut screen, mut state) = drawn(20, 3, b"a\r\nb");
    // A redraw reads the cursor shape through a render state of its own,
    // which takes the terminal's dirty marks.
    screen.feed(b"\x1b[1;1Hz");
    let _ = screen.redraw();
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Full);
    assert_eq!(state.text(), screen.rows());

    // And a second render state of the same screen.
    let mut other = RenderState::new().unwrap();
    state.frame_done();
    screen.feed(b"\x1b[2;1Hy");
    other.update(&mut screen).unwrap();
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Full);
    assert_eq!(state.text(), ["z", "y", ""]);
}

#[test]
fn a_resize_is_a_full_update() {
    let (mut screen, mut state) = drawn(20, 3, b"hello");
    screen.resize(10, 2).unwrap();
    state.update(&mut screen).unwrap();
    assert_eq!(state.size(), (10, 2));
    assert_eq!(state.dirty(), Dirty::Full);
    assert_eq!(state.text(), screen.rows());
}

#[test]
fn wide_characters_take_two_cells() {
    let (_, mut state) = drawn(10, 2, "日本x".as_bytes());
    let row = cells(&mut state, 0);
    let shape: Vec<(&str, Width)> = row.iter().take(6).map(|c| (c.0.as_str(), c.1)).collect();
    assert_eq!(
        shape,
        [
            ("日", Width::Wide),
            ("", Width::SpacerTail),
            ("本", Width::Wide),
            ("", Width::SpacerTail),
            ("x", Width::Narrow),
            ("", Width::Narrow),
        ]
    );
    assert_eq!(state.text()[0], "日本x");

    // One that doesn't fit at the end of a row wraps whole, leaving a
    // spacer at the end of the row.
    let (_, mut state) = drawn(5, 2, "abcd日".as_bytes());
    let row = cells(&mut state, 0);
    assert_eq!(row[4].1, Width::SpacerHead);
    assert_eq!(cells(&mut state, 1)[0], ("日".into(), Width::Wide, Style::default(), None, None, false, false));
    let mut rows = state.rows();
    assert!(rows.next().unwrap().wraps(), "the first row soft-wraps");
    assert!(!rows.next().unwrap().wraps());
}

#[test]
fn combining_marks_and_emoji_stay_in_their_cell() {
    // With grapheme clustering (mode 2027, which programs turn on), an
    // emoji and its skin tone are one cluster.
    let (_, mut state) = drawn(10, 1, "\x1b[?2027he\u{301}a\u{308}👍🏽!".as_bytes());
    let row = cells(&mut state, 0);
    assert_eq!((row[0].0.as_str(), row[0].1), ("e\u{301}", Width::Narrow));
    assert_eq!((row[1].0.as_str(), row[1].1), ("a\u{308}", Width::Narrow));
    assert_eq!((row[2].0.as_str(), row[2].1), ("👍🏽", Width::Wide));
    assert_eq!(row[3].1, Width::SpacerTail);
    assert_eq!(row[4].0, "!");
    // Without it, as a fresh screen is, combining marks still join their
    // character, but the skin tone takes cells of its own.
    let (screen, mut state) = drawn(10, 1, "e\u{301}👍🏽!".as_bytes());
    let row = cells(&mut state, 0);
    assert_eq!(row[0].0, "e\u{301}");
    assert_eq!((row[1].0.as_str(), row[1].1), ("👍", Width::Wide));
    assert_eq!(state.text(), screen.rows());
}

/// libghostty-vt doesn't mark the row when a later write joins a
/// zero-width character to a cell (mode 2027 off); the render state
/// rebuilds instead of showing the cell without it.
#[test]
fn a_mark_written_after_its_character_is_drawn() {
    for (first, then) in [("!", "\u{301}"), ("ก", "\u{e48}"), ("a", "\u{200d}"), ("x\x1b[31m", "\u{308}")] {
        let (mut screen, mut state) = drawn(20, 2, first.as_bytes());
        screen.feed(then.as_bytes());
        state.update(&mut screen).unwrap();
        assert_eq!(state.text(), screen.rows(), "{first:?} then {then:?}");
        assert!(state.dirty_rows().contains(&0), "{first:?} then {then:?}");
    }
    // Split in the middle of the mark's bytes.
    let (mut screen, mut state) = drawn(20, 2, b"e");
    screen.feed(b"\xcc");
    state.update(&mut screen).unwrap();
    state.frame_done();
    screen.feed(b"\x81");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), screen.rows());
    // Plain text after that is incremental again.
    state.frame_done();
    screen.feed(b"\r\nok");
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Partial);
}

#[test]
fn styles_and_resolved_colours() {
    let output = concat!(
        "\x1b[31mR\x1b[m",               // palette red
        "\x1b[38;2;1;2;3mT\x1b[m",       // true colour
        "\x1b[48;5;100mB\x1b[m",         // palette background
        "\x1b[1;3;2;5;7;8;9;53mA\x1b[m", // bold italic faint blink inverse invisible strike overline
        "\x1b[4:3;58;2;9;8;7mU\x1b[m",   // curly underline in its own colour
        "\x1b[21mD\x1b[m",               // double underline
        "N",
    );
    let (_, mut state) = drawn(20, 2, output.as_bytes());
    let palette = state.colors().palette;
    let row = cells(&mut state, 0);

    assert_eq!(row[0].2.fg, Color::Palette(1));
    assert_eq!(row[0].3, Some(palette[1]));
    assert_eq!(row[1].2.fg, Color::Rgb(Rgb::new(1, 2, 3)));
    assert_eq!(row[1].3, Some(Rgb::new(1, 2, 3)));
    assert_eq!(row[2].2.bg, Color::Palette(100));
    assert_eq!(row[2].4, Some(palette[100]));
    assert_eq!(row[2].3, None, "no foreground of its own");

    let a = row[3].2;
    assert!(a.bold && a.italic && a.faint && a.blink && a.inverse && a.invisible && a.strikethrough && a.overline);
    assert_eq!(a.underline, Underline::None);
    let u = row[4].2;
    assert_eq!(u.underline, Underline::Curly);
    assert_eq!(u.underline_color, Color::Rgb(Rgb::new(9, 8, 7)));
    assert_eq!(row[5].2.underline, Underline::Double);
    assert_eq!(row[6], ("N".into(), Width::Narrow, Style::default(), None, None, false, false));
}

#[test]
fn an_erase_in_a_colour_colours_blank_cells() {
    let (_, mut state) = drawn(6, 2, b"\x1b[44m\x1b[2K\x1b[m");
    let palette = state.colors().palette;
    for (text, _, _, fg, bg, ..) in cells(&mut state, 0) {
        assert_eq!((text.as_str(), fg, bg), ("", None, Some(palette[4])));
    }
    assert_eq!(cells(&mut state, 1)[0].4, None);
}

#[test]
fn the_palette_and_default_colours() {
    let mut screen = Screen::new(10, 2).unwrap();
    let theme = DefaultColors {
        foreground: Some(Rgb::new(0xdd, 0xdd, 0xdd)),
        background: Some(Rgb::new(0x11, 0x12, 0x13)),
        cursor: Some(Rgb::new(0xff, 0, 0)),
        palette: Some(std::array::from_fn(|i| Rgb::new(i as u8, i as u8, 0))),
    };
    screen.set_default_colors(&theme).unwrap();
    screen.feed(b"\x1b[32mG");
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    let colors = state.colors();
    assert_eq!(colors.foreground, Rgb::new(0xdd, 0xdd, 0xdd));
    assert_eq!(colors.background, Rgb::new(0x11, 0x12, 0x13));
    assert_eq!(colors.cursor, Some(Rgb::new(0xff, 0, 0)));
    assert_eq!(colors.palette[2], Rgb::new(2, 2, 0));
    assert_eq!(cells(&mut state, 0)[0].3, Some(Rgb::new(2, 2, 0)));

    // A program's own colours win: OSC 4 for an entry, OSC 11 for the
    // background, and reverse video swaps the defaults.
    state.frame_done();
    screen.feed(b"\x1b]4;2;rgb:12/34/56\x07\x1b]11;rgb:01/02/03\x07");
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Full, "a palette change redraws everything");
    let colors = state.colors();
    assert_eq!(colors.palette[2], Rgb::new(0x12, 0x34, 0x56));
    assert_eq!(colors.palette[3], Rgb::new(3, 3, 0));
    assert_eq!(colors.background, Rgb::new(1, 2, 3));
    assert_eq!(cells(&mut state, 0)[0].3, Some(Rgb::new(0x12, 0x34, 0x56)));
    screen.feed(b"\x1b[?5h");
    state.update(&mut screen).unwrap();
    let colors = state.colors();
    assert_eq!((colors.foreground, colors.background), (Rgb::new(1, 2, 3), Rgb::new(0xdd, 0xdd, 0xdd)));
}

#[test]
fn the_cursor() {
    let (mut screen, mut state) = drawn(10, 3, b"ab\r\ncd");
    let cursor = state.cursor();
    assert_eq!(cursor.position, Some((2, 1)));
    assert!(cursor.visible && !cursor.on_wide_tail && !cursor.password_input);
    assert_eq!(cursor.shape, CursorShape::Block);

    screen.feed(b"\x1b[?25l\x1b[5 q");
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert!(!cursor.visible);
    assert_eq!(cursor.shape, CursorShape::Bar);
    assert!(cursor.blinking);

    screen.feed(b"\x1b[?25h\x1b[4 q");
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert!(cursor.visible && !cursor.blinking);
    assert_eq!(cursor.shape, CursorShape::Underline);

    // On the second half of a wide character.
    screen.feed("\x1b[3;1H日\x1b[3;2H".as_bytes());
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert_eq!(cursor.position, Some((1, 2)));
    assert!(cursor.on_wide_tail);
}

#[test]
fn hyperlinks() {
    let output = "see \x1b]8;;https://example.com/a\x1b\\the docs\x1b]8;;\x1b\\ now";
    let (screen, mut state) = drawn(30, 1, output.as_bytes());
    let row = cells(&mut state, 0);
    let linked: Vec<u16> = row.iter().enumerate().filter(|(_, c)| c.6).map(|(i, _)| i as u16).collect();
    assert_eq!(linked, (4..12).collect::<Vec<_>>());
    assert_eq!(screen.hyperlink_at(4, 0).as_deref(), Some("https://example.com/a"));
    assert_eq!(screen.hyperlink_at(11, 0).as_deref(), Some("https://example.com/a"));
    assert_eq!(screen.hyperlink_at(0, 0), None);
    assert_eq!(screen.hyperlink_at(12, 0), None);
    assert_eq!(screen.hyperlink_at(500, 500), None);
}

#[test]
fn the_selection_shows_in_the_render_state() {
    let (mut screen, mut state) = drawn(20, 3, b"hello world\r\nsecond line");
    assert_eq!(screen.selection_text(), None);

    assert!(screen.select_word((7, 0)).unwrap());
    assert_eq!(screen.selection_text().as_deref(), Some("world"));
    state.update(&mut screen).unwrap();
    // A new selection redraws (libghostty-vt marks the screen).
    assert!(state.dirty_rows().contains(&0));
    let mut rows = state.rows();
    assert_eq!(rows.next().unwrap().selection(), Some((6, 10)));
    assert_eq!(rows.next().unwrap().selection(), None);
    let selected: Vec<bool> = cells(&mut state, 0).iter().map(|c| c.5).collect();
    assert_eq!(selected.iter().filter(|&&s| s).count(), 5);
    assert!(selected[6] && selected[10] && !selected[5] && !selected[11]);

    assert!(screen.select_line((3, 1)).unwrap());
    assert_eq!(screen.selection_text().as_deref(), Some("second line"));
    screen.select((3, 0), (2, 1), false).unwrap();
    assert_eq!(screen.selection_text().as_deref(), Some("lo world\nsec"));
    screen.select((0, 0), (1, 1), true).unwrap();
    assert_eq!(screen.selection_text().as_deref(), Some("he\nse"));
    assert!(screen.select_all().unwrap());
    assert_eq!(screen.selection_text().as_deref(), Some("hello world\nsecond line"));
    assert!(!screen.select_word((15, 2)).unwrap(), "no word on a blank row");
    assert!(screen.select((0, 0), (99, 99), false).is_err());

    screen.clear_selection();
    assert_eq!(screen.selection_text(), None);
    state.frame_done();
    state.update(&mut screen).unwrap();
    let mut rows = state.rows();
    assert_eq!(rows.next().unwrap().selection(), None);
}

#[test]
fn the_selection_follows_the_text_as_output_scrolls() {
    let (mut screen, _) = drawn(10, 3, b"one\r\ntwo\r\nthree");
    assert!(screen.select_word((0, 1)).unwrap());
    screen.feed(b"\r\nfour");
    assert_eq!(screen.selection_text().as_deref(), Some("two"));
}

/// While a program holds the frame (mode 2026), the render state keeps
/// the frame from when the hold began; when it ends, everything redraws.
#[test]
fn synchronized_output_holds_the_frame() {
    let mut screen = Screen::new(10, 2).unwrap();
    screen.set_render_holds(true).unwrap();
    let mut state = RenderState::new().unwrap();
    screen.feed(b"A");
    state.update(&mut screen).unwrap();
    state.frame_done();
    assert!(screen.render_hold().is_none());

    // The hold begins, and the program goes on drawing in the same write.
    screen.feed(b"\x1b[?2026h\x1b[2J\x1b[HB");
    assert!(screen.render_hold().is_some());
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["A", ""], "the frame from when the hold began");
    state.frame_done();
    screen.feed(b"C");
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Clean, "nothing new to draw while held");
    assert_eq!(state.text(), ["A", ""]);

    screen.feed(b"\x1b[?2026l");
    assert!(screen.render_hold().is_none());
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Full);
    assert_eq!(state.text(), ["BC", ""]);

    // Incremental again after that.
    state.frame_done();
    screen.feed(b"\r\nD");
    state.update(&mut screen).unwrap();
    assert_eq!(state.dirty(), Dirty::Partial);
    assert_eq!(state.text(), screen.rows());
}

#[test]
fn a_hold_begun_and_ended_between_frames_shows_the_finished_frame() {
    let mut screen = Screen::new(10, 1).unwrap();
    screen.set_render_holds(true).unwrap();
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    screen.feed(b"\x1b[?2026hhalf\x1b[2K\rdone\x1b[?2026l");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["done"]);
}

#[test]
fn the_app_can_end_a_hold_that_lasts_too_long() {
    let mut screen = Screen::new(10, 1).unwrap();
    screen.set_render_holds(true).unwrap();
    let mut state = RenderState::new().unwrap();
    screen.feed(b"old\x1b[?2026h\rnew");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["old"]);
    assert!(screen.render_hold().is_some());
    screen.end_render_hold();
    assert!(screen.render_hold().is_none());
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["new"]);
    // Once the app has ended it, the program's next hold is a new one.
    screen.feed(b"\x1b[?2026h\rnow");
    assert!(screen.render_hold().is_some());
}

#[test]
fn without_holds_the_render_state_shows_the_screen_as_it_is() {
    let mut screen = Screen::new(10, 1).unwrap();
    let mut state = RenderState::new().unwrap();
    screen.feed(b"old\x1b[?2026h\rnew");
    assert!(screen.render_hold().is_none());
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["new"]);
    // Turned on and off again.
    screen.set_render_holds(true).unwrap();
    screen.set_render_holds(false).unwrap();
    screen.feed(b"\x1b[?2026l\x1b[?2026h\rnow");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["now"]);
}

#[test]
fn a_render_state_moves_to_another_thread() {
    let (mut screen, mut state) = drawn(10, 1, b"hi");
    let handle = std::thread::spawn(move || {
        state.update(&mut screen).unwrap();
        state.text()
    });
    assert_eq!(handle.join().unwrap(), ["hi"]);
}

/// Review repros: a mark joined in the same write that turns grapheme
/// clustering off (or soft-resets it), and in the write after.
#[test]
fn a_mark_is_drawn_whatever_mode_2027_was_in() {
    let writes: [&[&str]; 4] =
        [&["\x1b[?2027l\u{301}"], &["\x1b[?2027l\u{301}\x1b[?2027h"], &["\x1b[?2027l", "\u{301}"], &["\x1b[!p\u{301}"]];
    for writes in writes {
        let (mut screen, mut state) = drawn(20, 2, b"\x1b[?2027he");
        for w in writes {
            screen.feed(w.as_bytes());
        }
        state.update(&mut screen).unwrap();
        assert_eq!(state.text(), screen.rows(), "after {writes:?}");
    }
}

/// A hold that begins and ends between frames is still a render-state
/// update of the terminal: output before it must not be lost.
#[test]
fn output_before_a_hold_between_frames_is_drawn() {
    let mut screen = Screen::new(10, 2).unwrap();
    screen.set_render_holds(true).unwrap();
    let mut state = RenderState::new().unwrap();
    screen.feed(b"a");
    state.update(&mut screen).unwrap();
    state.frame_done();
    screen.feed(b"\r\nX\x1b[?2026h\x1b[?2026l");
    state.update(&mut screen).unwrap();
    assert_eq!(state.text(), ["a", "X"]);
}

#[test]
fn a_resize_ends_a_hold() {
    let mut screen = Screen::new(10, 2).unwrap();
    screen.set_render_holds(true).unwrap();
    screen.feed(b"\x1b[?2026h");
    assert!(screen.render_hold().is_some());
    screen.resize(12, 3).unwrap();
    assert!(screen.render_hold().is_none());
}

/// libghostty-vt doesn't mark the row above when a wide character's
/// spacer head there is cleared (crate docs, "Gaps"). Only the spacer's
/// width reads stale; what is drawn is right.
#[test]
fn a_cleared_spacer_head_only_leaves_its_width_stale() {
    let screen = || {
        let mut s = Screen::new(20, 5).unwrap();
        s.feed("helloabe\u{301}日本".as_bytes());
        s.resize(9, 3).unwrap();
        s
    };
    let (mut a, mut b) = (screen(), screen());
    let mut state = RenderState::new().unwrap();
    state.update(&mut a).unwrap();
    state.frame_done();
    a.feed(b"\r\n\x1bM ");
    b.feed(b"\r\n\x1bM ");
    state.update(&mut a).unwrap();
    let mut fresh = RenderState::new().unwrap();
    fresh.update(&mut b).unwrap();
    let shown = |state: &mut RenderState| -> Vec<Vec<(String, Style)>> {
        let mut out = Vec::new();
        let mut rows = state.rows();
        while let Some(mut row) = rows.next() {
            let mut cells = row.cells();
            let mut line = Vec::new();
            while let Some(c) = cells.next() {
                let text = if matches!(c.width, Width::SpacerHead | Width::SpacerTail) { "" } else { c.text };
                line.push((text.to_string(), c.style));
            }
            out.push(line);
        }
        out
    };
    assert_eq!(shown(&mut state), shown(&mut fresh));
    assert_eq!(state.text(), b.rows());
}

#[test]
fn the_default_cursor_is_shown_until_a_program_sets_one_and_a_reset_goes_back_to_it() {
    let mut screen = Screen::new(10, 2).unwrap();
    let mut state = RenderState::new().unwrap();
    screen.set_default_cursor(CursorShape::Bar, true).unwrap();
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Bar, true), "applied at once");

    // A program's own shape wins, and changing the default leaves it.
    screen.feed(b"\x1b[2 q");
    screen.set_default_cursor(CursorShape::Underline, false).unwrap();
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Block, false));

    // Its reset (vim on leaving) goes back to the default, not a block.
    screen.feed(b"\x1b[0 q");
    state.update(&mut screen).unwrap();
    let cursor = state.cursor();
    assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Underline, false));
}

#[test]
fn default_colours_change_without_marking_anything_dirty_and_need_both_set() {
    // A background alone reads as black: libghostty-vt reports the
    // defaults only while both are set.
    let mut screen = Screen::new(10, 2).unwrap();
    let bg = Rgb::new(0x11, 0x14, 0x19);
    let only_bg = DefaultColors { background: Some(bg), ..DefaultColors::default() };
    screen.set_default_colors(&only_bg).unwrap();
    let mut state = RenderState::new().unwrap();
    state.update(&mut screen).unwrap();
    assert_eq!(state.colors().background, Rgb::new(0, 0, 0));
    let both = DefaultColors { foreground: Some(Rgb::new(0xdd, 0xdd, 0xdd)), ..only_bg };
    screen.set_default_colors(&both).unwrap();
    state.update(&mut screen).unwrap();
    assert_eq!(state.colors().background, bg);
    state.frame_done();

    // OSC 11 and OSC 12 on their own: new colours, nothing dirty.
    screen.feed(b"\x1b]11;rgb:40/20/20\x07\x1b]12;rgb:00/ff/00\x07");
    state.update(&mut screen).unwrap();
    assert_eq!(state.colors().background, Rgb::new(0x40, 0x20, 0x20));
    assert_eq!(state.colors().cursor, Some(Rgb::new(0, 0xff, 0)));
    assert_eq!(state.dirty(), Dirty::Clean, "a renderer must compare the colours itself");
}
