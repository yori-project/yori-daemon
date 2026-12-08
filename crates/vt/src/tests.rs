//! Redraw round trips. Terminal A gets rich content; terminal B, the same
//! size, first shows unrelated garbage and then gets `A.redraw()`. B must
//! then look like A, and keep looking like A when both get the same output
//! afterwards (which proves the pen, modes and wrap state came across, not
//! just the cells). One test per gap the formatter alone leaves (D16).
//!
//! The garbage is what a program can leave on a terminal that the redraw
//! must undo. A person's own look (palette, default colours, cursor shape,
//! alternate scroll: [`THEME`]) isn't garbage: the redraw leaves it alone, so a
//! receiver whose look is the default, as every fresh one is (the app starts
//! each pane from a fresh parser), ends up identical to A.

use super::*;
use crate::ffi::{self, mode};
use crate::raw::Raw;
use crate::redraw::{self, RESET};
use std::fmt::Write as _;

/// Everything a program can leave behind that the redraw must undo.
const GARBAGE: &[u8] = concat!(
    // Mode 47 doesn't clear the alternate screen on the way in or out.
    "\x1b[?47h\x1b[2;1HALTERNATE RESIDUE\x1b[?47l",
    "\x1b]2;garbage title\x1b\\",
    "\x1b]7;file://elsewhere/garbage\x1b\\",
    "\x1b[?1h\x1b=\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1004h\x1b[?25l\x1b[?5h",
    "\x1b[?1002h\x1b[?1003h\x1b[?1005h\x1b[?1015h\x1b[?1016h\x1b[?2026h\x1b[?45h\x1b[?69h",
    "\x1b[=5;1u",
    "\x1b]8;;https://garbage.example\x1b\\",
    "\x1b[3g",
    "\x1b[1;3;4;5;7;38;2;9;9;9;48;5;100m",
    "garbage garbage garbage garbage garbage garbage garbage garbage garbage garbage\r\n",
    "\x1b(0lqqk\r\n",
    "\x1b[2;4r\x1b[?6h\x1b[4h\x1b[?7l",
    "\x1b[1\"q",
)
.as_bytes();

/// A person's own look, set by escape sequences (a colour theme, a bar
/// cursor): the redraw leaves it as it is.
const THEME: &[u8] = concat!(
    "\x1b]4;1;rgb:01/02/03\x1b\\\x1b]4;200;rgb:04/05/06\x1b\\",
    "\x1b]10;rgb:11/22/33\x1b\\\x1b]11;rgb:44/55/66\x1b\\\x1b]12;rgb:77/88/99\x1b\\",
    "\x1b[3 q\x1b[?1007l",
)
.as_bytes();

/// Content that exercises most of what a screen can hold.
const RICH: &[u8] = concat!(
    "hist 1\r\nhist 2\r\nhist 3\r\nhist 4\r\nhist 5\r\nhist 6\r\nhist 7\r\nhist 8\r\nhist 9\r\nhist 10\r\n",
    "\x1b[1;31mBOLD RED\x1b[0m \x1b[3mital\x1b[0m \x1b[4:3;58;2;255;0;128mcurly\x1b[0m ",
    "\x1b[2mfaint\x1b[0m \x1b[7minv\x1b[0m \x1b[9mstrike\x1b[0m\r\n",
    "\x1b[38;5;208m256c\x1b[0m \x1b[48;2;10;20;30;38;2;200;201;202mtruecolor\x1b[0m ",
    "\x1b[53;5moverblink\x1b[0m \x1b[8mhid\x1b[0m\r\n",
    "wide:日本語 emoji:👍🏽 comb:e\u{301} ",
    "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\r\n",
    "this is a long line that will soft-wrap past forty columns ok\r\n",
    "\x1b[44m  blue bg erased tail \x1b[K\x1b[0m\r\n",
    "\x1b[?2004h\x1b[?1h\x1b=\x1b[?1000h\x1b[?1006h\x1b[?1004h",
    "\x1b[2;9r",
    "\x1b[8;13H",
    "\x1b[1;32;45m",
)
.as_bytes();

fn garbage_terminal(cols: u16, rows: u16) -> Screen {
    let mut b = Screen::new(cols, rows).unwrap();
    b.feed(GARBAGE);
    b
}

/// Redraw `a` into a terminal of its size that showed garbage first.
fn redraw_into_garbage(a: &Screen) -> Screen {
    let (cols, rows) = a.size();
    let mut b = garbage_terminal(cols, rows);
    b.feed(&a.redraw());
    b
}

/// The modes a program can change that the screen depends on.
const MODES: &[(u16, bool)] = &[
    (2, true),
    (4, true),
    (20, true),
    (1, false),
    (5, false),
    (6, false),
    (7, false),
    (12, false),
    (1007, false),
    (25, false),
    (45, false),
    (66, false),
    (69, false),
    (1000, false),
    (1002, false),
    (1003, false),
    (1004, false),
    (1005, false),
    (1006, false),
    (1015, false),
    (1016, false),
    (1047, false),
    (1049, false),
    (2004, false),
    (2026, false),
];

/// Every difference between two terminals, in words.
fn differences(a: &Screen, b: &Screen) -> Vec<String> {
    let mut d = Vec::new();
    let mut cmp = |what: &str, x: String, y: String| {
        if x != y {
            d.push(format!("{what}: A={x} B={y}"));
        }
    };
    cmp("size", format!("{:?}", a.size()), format!("{:?}", b.size()));
    cmp("rows", format!("{:#?}", a.rows()), format!("{:#?}", b.rows()));
    cmp("styled", format!("{:?}", links_merged(&a.styled())), format!("{:?}", links_merged(&b.styled())));
    cmp("cursor", format!("{:?}", a.cursor()), format!("{:?}", b.cursor()));
    cmp("cursor visible", a.cursor_visible().to_string(), b.cursor_visible().to_string());
    cmp("alternate screen", a.alternate_screen().to_string(), b.alternate_screen().to_string());
    cmp("title", format!("{:?}", a.title()), format!("{:?}", b.title()));
    cmp("cwd", format!("{:?}", a.cwd()), format!("{:?}", b.cwd()));
    cmp("cursor shape", format!("{:?}", raw(a).cursor_shape()), format!("{:?}", raw(b).cursor_shape()));
    for key in [ffi::DATA_COLOR_FOREGROUND, ffi::DATA_COLOR_BACKGROUND, ffi::DATA_COLOR_CURSOR] {
        cmp(&format!("colour {key}"), format!("{:?}", raw(a).get_rgb(key)), format!("{:?}", raw(b).get_rgb(key)));
    }
    cmp(
        "palette",
        format!("{:?}", raw(a).palette(ffi::DATA_COLOR_PALETTE)),
        format!("{:?}", raw(b).palette(ffi::DATA_COLOR_PALETTE)),
    );
    for &(value, ansi) in MODES {
        let m = mode(value, ansi);
        cmp(&format!("mode {value}"), raw(a).mode(m).to_string(), raw(b).mode(m).to_string());
    }
    cmp(
        "kitty keyboard flags",
        format!("{:?}", raw(a).kitty_keyboard_flags()),
        format!("{:?}", raw(b).kitty_keyboard_flags()),
    );
    // An open hyperlink shows on what's printed next.
    let (mut a, mut b) = (redraw_copy(a), redraw_copy(b));
    a.feed(b"linked?");
    b.feed(b"linked?");
    cmp("what's printed next", format!("{:?}", links_merged(&a.styled())), format!("{:?}", links_merged(&b.styled())));
    d
}

/// `styled()` text, with an OSC 8 that reopens the link already open
/// removed. A link the program was still printing when the redraw was
/// taken continues on the receiver as a second link to the same address
/// (the library numbers links itself); a person can't tell the difference.
fn links_merged(styled: &[u8]) -> String {
    let text = String::from_utf8_lossy(styled);
    let mut out = String::new();
    let mut open = String::new();
    let mut rest = &*text;
    while let Some(start) = rest.find("\x1b]8;") {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find("\x1b\\") else { break };
        let seq = &rest[start..start + len + 2];
        let uri = seq.rsplit_once(';').map_or("", |(_, u)| u.trim_end_matches("\x1b\\"));
        if uri.is_empty() || uri != open {
            out.push_str(seq);
        }
        open = uri.to_string();
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

fn raw(screen: &Screen) -> &Raw {
    screen.raw.as_ref().expect("a usable screen")
}

/// A fresh screen showing `screen`, to try things on without changing it.
fn redraw_copy(screen: &Screen) -> Screen {
    let (cols, rows) = screen.size();
    let mut copy = Screen::new(cols, rows).unwrap();
    copy.feed(&screen.redraw());
    copy
}

#[track_caller]
fn assert_same(a: &Screen, b: &Screen) {
    let d = differences(a, b);
    assert!(d.is_empty(), "A and B differ:\n{}", d.join("\n"));
}

/// Feed both the same bytes, then they must still match.
#[track_caller]
fn feed_both(a: &mut Screen, b: &mut Screen, bytes: &[u8]) {
    a.feed(bytes);
    b.feed(bytes);
    assert_same(a, b);
}

/// Output after the redraw: printing (pen), scrolling inside the region,
/// tabs, and a long line (autowrap).
const MORE: &[u8] =
    b"after\tTAB\r\n\n\n\n\n\nscrolled in region\x1b[1;1Hhome-in-region and then a long line that wraps around";

#[test]
fn a_redraw_recreates_a_rich_screen_over_garbage() {
    let mut a = Screen::new(40, 10).unwrap();
    a.feed(RICH);
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, MORE);
}

#[test]
fn a_redraw_starts_by_resetting_the_receiver() {
    let redraw = Screen::new(10, 3).unwrap().redraw();
    assert!(redraw.starts_with(RESET.as_bytes()), "{:?}", String::from_utf8_lossy(&redraw));
    // Over garbage, a blank terminal's redraw leaves a blank terminal.
    let a = Screen::new(80, 6).unwrap();
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    let mut a = a;
    feed_both(&mut a, &mut b, b"plain text\r\n\x1b(B\x1b)0\x0enot special\x0f");
}

// Gap 1: the formatter doesn't write the title.
#[test]
fn the_title_comes_across() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]2;vim notes.md\x07hi");
    let b = redraw_into_garbage(&a);
    assert_eq!(b.title().as_deref(), Some("vim notes.md"));
    assert_same(&a, &b);
}

#[test]
fn no_title_clears_the_receivers_title() {
    let a = Screen::new(20, 3).unwrap();
    let b = redraw_into_garbage(&a);
    assert_eq!(b.title(), None);
}

#[test]
fn a_title_with_control_characters_cant_break_out_of_its_sequence() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed("\x1b]2;tab\there\u{9b}31m\x07".as_bytes());
    let redraw = a.redraw();
    let start = RESET.len();
    let osc = &redraw[start..start + redraw[start..].windows(2).position(|w| w == b"\x1b\\").unwrap()];
    assert!(!osc[4..].iter().any(|&c| c < 0x20 || c == 0x7f), "{:?}", String::from_utf8_lossy(osc));
    let b = redraw_into_garbage(&a);
    assert_eq!(b.title(), a.title().map(|t| t.chars().filter(|c| !c.is_control()).collect()));
}

// Gap 2: without unwrap, soft wraps become hard line breaks.
#[test]
fn soft_wraps_survive_so_both_reflow_alike() {
    let mut a = Screen::new(20, 6).unwrap();
    a.feed(b"$ 0123456789abcdefghijABCDEFGHIJklmnopqrstUVWXY\r\nnext");
    // The receiver's own scrollback is left alone (see below), and widening
    // pulls scrollback back into view, so this receiver's garbage stays on
    // its screen.
    let mut b = Screen::new(20, 6).unwrap();
    b.feed(b"\x1b]2;junk\x07\x1b[?25l\x1b[?7l\x1b[1;31mjunk junk junk junk\r\njunk\x1b[3;1H");
    b.feed(&a.redraw());
    assert_same(&a, &b);
    for (cols, rows) in [(10, 6), (50, 6), (33, 4)] {
        a.resize(cols, rows).unwrap();
        b.resize(cols, rows).unwrap();
        assert_same(&a, &b);
    }
    assert_eq!(a.rows()[..2], ["$ 0123456789abcdefghijABCDEFGHIJk", "lmnopqrstUVWXY"], "{:?}", a.rows());
}

#[test]
fn the_receivers_scrollback_is_left_alone() {
    let mut b = Screen::new(20, 3).unwrap();
    b.feed(b"mine 1\r\nmine 2\r\nmine 3\r\nmine 4\r\n");
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"theirs 1\r\ntheirs 2\r\ntheirs 3\r\ntheirs 4");
    b.feed(&a.redraw());
    assert_eq!(b.scrollback(), ["mine 1", "mine 2"]);
    assert_eq!(b.rows(), a.rows());
}

#[test]
fn soft_wraps_survive_with_autowrap_off() {
    let mut a = Screen::new(10, 4).unwrap();
    a.feed(b"0123456789abcdef\r\n\x1b[?7l");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    // Autowrap is off on both: the long line stays on one row.
    feed_both(&mut a, &mut b, b"no wrapping here at all");
    a.resize(16, 4).unwrap();
    b.resize(16, 4).unwrap();
    assert_same(&a, &b);
}

// The formatter writes erased cells starting a soft-wrapped line's next
// row as a cursor move, which can't wrap (found by the random redraw
// property in tests/props.rs).
#[test]
fn erased_cells_starting_a_wrapped_row_stay_on_it() {
    for erase in ["\x1b[2;2H\x1b[1K", "\x1b[2;1H\x1b[2X"] {
        let mut a = Screen::new(6, 4).unwrap();
        a.feed(b"abcdefghij");
        a.feed(erase.as_bytes());
        assert_eq!(a.rows()[..2], ["abcdef", "  ij"]);
        let mut b = redraw_into_garbage(&a);
        assert_same(&a, &b);
        feed_both(&mut a, &mut b, b"\x1b[2;5Hxy\r\nmore");
    }
}

#[test]
fn insert_mode_doesnt_shift_the_redrawn_cells() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed("日本 wide\r\nsecond row\x1b[1;3H\x1b[4h".as_bytes());
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"INS");
}

// Gap 3: on the alternate screen the formatter writes only that screen, so
// the primary screen is lost when the program leaves.
#[test]
fn the_primary_screen_survives_while_a_program_is_on_the_alternate_screen() {
    for (enter, leave) in [("\x1b[?1049h", "\x1b[?1049l"), ("\x1b[?1047h", "\x1b[?1047l"), ("\x1b[?47h", "\x1b[?47l")] {
        let mut a = Screen::new(40, 6).unwrap();
        a.feed(b"\x1b[33m$ shell output\r\n$ vim\r\n");
        a.feed(enter.as_bytes());
        a.feed(b"\x1b[H\x1b[7m editor status line \x1b[0m\r\n~\r\n~\x1b[3;5H\x1b[1m");
        assert!(a.alternate_screen());
        let mut b = redraw_into_garbage(&a);
        assert_same(&a, &b);
        feed_both(&mut a, &mut b, b"typed");
        feed_both(&mut a, &mut b, leave.as_bytes());
        assert!(!b.alternate_screen());
        assert_eq!(b.rows()[0], "$ shell output", "{enter}: {:?}", b.rows());
        feed_both(&mut a, &mut b, b"back at the prompt\r\n");
    }
}

#[test]
fn the_alternate_screen_comes_across_mid_sequence() {
    let cuts: [(&[u8], &[u8]); 5] = [
        (b"\x1b[3", b"1mred\x1b[0m"),
        (b"\x1b]2;half a", b" title\x07red"),
        (b"\xe6\x97", b"\xa5red"),
        (b"\x1bP+q544e", b"\x1b\\red"),
        (b"\x1b", b"[1mred"),
    ];
    for (first, rest) in cuts {
        let mut a = Screen::new(30, 4).unwrap();
        a.feed(b"primary\r\n\x1b[?1049halt screen ");
        a.feed(first);
        let mut b = redraw_into_garbage(&a);
        feed_both(&mut a, &mut b, rest);
        // 1049 keeps the cursor where it was on the primary screen.
        assert!(b.rows()[1].starts_with("alt screen ") && b.rows()[1].ends_with("red"), "{:?}", b.rows());
        feed_both(&mut a, &mut b, b"\x1b[?1049l");
        assert_eq!(b.rows()[0], "primary", "{:?}", String::from_utf8_lossy(first));
    }
}

// The primary screen behind an alternate one ends by setting the scroll
// region, left and right margins, origin mode and autowrap the program
// set: the alternate screen's cells after it must land as on a fresh
// receiver.
#[test]
fn the_alternate_screen_comes_across_inside_a_scroll_region() {
    let programs: [&[u8]; 6] = [
        b"\x1b[?1049h\x1b[1;13r hello",
        b"\x1b[?1049h hello\r\nworld\x1b[3;8r\x1b[?6h",
        b"\x1b[?1049h hello\r\nworld long line that wraps around\x1b[?7l",
        b"\x1b[?1049h\x1b[2;5r\x1b[?6h\x1b[4h\x1b[?7lhello",
        b"\x1b[?1049h hello\r\nworld long line that wraps around\x1b[?69h\x1b[5;12s",
        b"\x1b[?1049h\x1b[?69h\x1b[3;9s\x1b[?6hhello there, a line that wraps",
    ];
    for program in programs {
        let mut a = Screen::new(20, 15).unwrap();
        a.feed(b"primary\r\n");
        a.feed(program);
        let mut b = redraw_into_garbage(&a);
        let d = differences(&a, &b);
        assert!(d.is_empty(), "{:?}:\n{}", String::from_utf8_lossy(program), d.join("\n"));
        feed_both(&mut a, &mut b, b"\r\n\n\n\n\n\n\n\n\n\n\n\n\n\n\nscrolled\x1b[Horigin");
        feed_both(&mut a, &mut b, b"\x1b[?1049l");
        assert_eq!(b.rows()[0], "primary", "{:?}", String::from_utf8_lossy(program));
    }
}

/// The primary screen's protection (DECSCA) ends with that screen: 1049
/// copies the cursor onto the alternate screen, so without a reset in
/// between, the alternate screen's cells would be written protected and a
/// selective erase (DECSED) would leave them.
#[test]
fn the_primary_screens_protection_stays_off_the_alternate_screen() {
    let mut a = Screen::new(20, 5).unwrap();
    a.feed(b"\x1b[1\"q\x1b[?1049h\x1b[0\"qon the alternate screen");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"\x1b[?2J");
    assert_eq!(b.rows()[0], "");
    feed_both(&mut a, &mut b, b"\x1b[Hmore\x1b[?2J");
    assert_eq!(b.rows()[0], "");
}

// Gap 4: the formatter doesn't write the cursor shape.
#[test]
fn the_cursor_shape_comes_across() {
    for shape in 1..=6 {
        let mut a = Screen::new(20, 3).unwrap();
        a.feed(format!("\x1b[{shape} qhi").as_bytes());
        let b = redraw_into_garbage(&a);
        assert_eq!(raw(&a).cursor_shape(), raw(&b).cursor_shape(), "DECSCUSR {shape}");
        assert_same(&a, &b);
    }
}

#[test]
fn a_default_cursor_shape_isnt_written() {
    let redraw = Screen::new(20, 3).unwrap().redraw();
    assert!(!redraw[RESET.len()..].windows(2).any(|w| w == b" q"), "{:?}", String::from_utf8_lossy(&redraw));
}

// Gap 5: the program's default colours (OSC 10/11/12).
#[test]
fn the_programs_default_colours_come_across() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]10;rgb:aa/bb/cc\x1b\\\x1b]11;#010203\x1b\\\x1b]12;rgb:ff/00/00\x1b\\x");
    let b = redraw_into_garbage(&a);
    assert_eq!(raw(&b).get_rgb(ffi::DATA_COLOR_FOREGROUND), Some(ffi::GhosttyColorRgb { r: 0xaa, g: 0xbb, b: 0xcc }));
    assert_eq!(raw(&b).get_rgb(ffi::DATA_COLOR_BACKGROUND), Some(ffi::GhosttyColorRgb { r: 1, g: 2, b: 3 }));
    assert_same(&a, &b);
}

#[test]
fn colours_the_program_set_back_arent_written() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]10;rgb:aa/bb/cc\x1b\\\x1b]110\x1b\\");
    let redraw = a.redraw();
    assert!(!redraw.windows(3).any(|w| w == b"\x1b]1"), "{:?}", String::from_utf8_lossy(&redraw));
    let b = redraw_into_garbage(&a);
    assert_eq!(raw(&b).get_rgb(ffi::DATA_COLOR_FOREGROUND), None);
    assert_same(&a, &b);
}

// The reset does a soft reset's work without DECSTR (which would reset the
// person's palette and cursor shape): left and right margins, a saved
// cursor, ISO protected cells, a pending single shift.
#[test]
fn what_a_soft_reset_would_undo_is_undone() {
    let mut a = Screen::new(40, 6).unwrap();
    a.feed(b"$ prompt");
    let mut b = Screen::new(40, 6).unwrap();
    b.feed(b"\x1b[?69h\x1b[5;30s\x1b[3;8H\x1b[1;31m\x1b(0\x1b7\x1bVguarded\x1bW\x1b*0\x1bN");
    b.feed(&a.redraw());
    assert_same(&a, &b);
    // The saved cursor is home with the default pen, and lines wrap at the
    // right edge, not at a margin.
    feed_both(&mut a, &mut b, b"\x1b8saved-qqq\r\n");
    feed_both(&mut a, &mut b, "a long line that runs past column thirty and wraps\r\n".as_bytes());
    assert!(!b.text().contains("guarded"), "{:?}", b.rows());
}

/// The look a person can set on their own terminal, read back.
fn look(s: &Screen) -> String {
    let r = raw(s);
    let colours: Vec<_> = [ffi::DATA_COLOR_FOREGROUND, ffi::DATA_COLOR_BACKGROUND, ffi::DATA_COLOR_CURSOR]
        .into_iter()
        .map(|key| r.get_rgb(key))
        .collect();
    format!(
        "palette {:?}, colours {colours:?}, cursor {:?}, blinking {}, alternate scroll {}",
        r.palette(ffi::DATA_COLOR_PALETTE),
        r.cursor_shape(),
        r.mode(mode(12, false)),
        r.mode(mode(1007, false)),
    )
}

// A redraw changes none of the receiver's
// palette, default colours, cursor shape or alternate scroll.
#[test]
fn the_receivers_own_look_is_left_alone() {
    let mut themed = Screen::new(40, 10).unwrap();
    themed.feed(THEME);
    let mut a = Screen::new(40, 10).unwrap();
    a.feed(RICH);
    let mut b = garbage_terminal(40, 10);
    b.feed(THEME);
    b.feed(&a.redraw());
    assert_eq!(look(&b), look(&themed));
    assert_ne!(look(&b), look(&a));
    // Everything else is A's.
    let look_keys = ["colour ", "palette", "cursor shape", "mode 12:", "mode 1007:"];
    let differ: Vec<String> =
        differences(&a, &b).into_iter().filter(|d| !look_keys.iter().any(|k| d.starts_with(k))).collect();
    assert!(differ.is_empty(), "A and B differ:\n{}", differ.join("\n"));
}

#[test]
fn the_programs_own_look_comes_across_over_the_persons() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]4;1;rgb:12/34/56\x1b\\\x1b]11;rgb:65/43/21\x1b\\\x1b[5 q\x1b[?1007lx");
    let mut b = Screen::new(20, 3).unwrap();
    b.feed(THEME);
    b.feed(b"\x1b[?1007h");
    b.feed(&a.redraw());
    let (ra, rb) = (raw(&a), raw(&b));
    let (pa, pb) = (ra.palette(ffi::DATA_COLOR_PALETTE).unwrap(), rb.palette(ffi::DATA_COLOR_PALETTE).unwrap());
    assert_eq!(pb[1], pa[1], "the program's entry");
    assert_eq!(pb[200], ffi::GhosttyColorRgb { r: 4, g: 5, b: 6 }, "the person's entry");
    assert_eq!(rb.get_rgb(ffi::DATA_COLOR_BACKGROUND), ra.get_rgb(ffi::DATA_COLOR_BACKGROUND));
    assert_eq!(rb.get_rgb(ffi::DATA_COLOR_FOREGROUND), Some(ffi::GhosttyColorRgb { r: 0x11, g: 0x22, b: 0x33 }));
    assert_eq!(rb.cursor_shape(), ra.cursor_shape());
    assert!(!rb.mode(mode(1007, false)), "the program turned alternate scroll off");
    // And on a fresh receiver, the screen is A's exactly.
    let mut fresh = Screen::new(20, 3).unwrap();
    fresh.feed(&a.redraw());
    assert_same(&a, &fresh);
}

// Gap 6: the formatter's palette option writes all 256 entries.
#[test]
fn only_the_palette_entries_the_program_changed_are_written() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]4;1;rgb:12/34/56\x1b\\\x1b]4;250;rgb:65/43/21\x1b\\\x1b[31mred");
    let redraw = a.redraw();
    let entries = redraw.windows(4).filter(|w| w == b"\x1b]4;").count();
    assert_eq!(entries, 2, "{:?}", String::from_utf8_lossy(&redraw));
    let b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    let plain = Screen::new(20, 3).unwrap().redraw();
    assert_eq!(plain.windows(4).filter(|w| w == b"\x1b]4;").count(), 0);
}

// Gap 7: the formatter's OSC 7 carries a stray NUL.
#[test]
fn the_working_directory_comes_across_without_a_nul() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b]7;file://host/home/me/my%20src\x1b\\$ ");
    let redraw = a.redraw();
    assert!(!redraw.contains(&0), "{:?}", String::from_utf8_lossy(&redraw));
    let b = redraw_into_garbage(&a);
    assert_eq!(b.cwd().as_deref(), Some("/home/me/my src"));
    assert_same(&a, &b);
}

#[test]
fn no_working_directory_clears_the_receivers() {
    let b = redraw_into_garbage(&Screen::new(20, 3).unwrap());
    assert_eq!(b.cwd(), None);
}

#[test]
fn a_pending_wrap_at_the_right_edge_survives() {
    let mut a = Screen::new(10, 4).unwrap();
    a.feed(b"0123456789");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"X");
    assert_eq!(b.rows()[1], "X");
}

/// A back tab (CBT) from a pending wrap at the right edge keeps it, so the
/// next character goes to the next line, scrolling at the bottom. Found by
/// `a_redraw_matches_and_keeps_matching_after_any_output` (seed
/// `cc a7d4f329…` in tests/props.proptest-regressions).
#[test]
fn a_pending_wrap_kept_by_a_back_tab_survives() {
    for alternate in [false, true] {
        let mut a = Screen::new(39, 2).unwrap();
        if alternate {
            a.feed(b"shell\r\n\x1b[?1049h");
        }
        a.feed(b" aa a a \x1b[14C   aa  a    a aa a a   a aaaaa  aa   a  a aa   aa a a aa\x1b[1Z");
        let mut b = redraw_into_garbage(&a);
        assert_same(&a, &b);
        feed_both(&mut a, &mut b, b"aa");
        assert_eq!(b.rows()[1], "aa", "alternate: {alternate}");
    }
}

/// Pins a limit (docs/sessions.md, "What a redraw carries"): the primary
/// screen behind mode 1049 comes back with the cursor 1049 saved, and the
/// library's snapshot, which the copy of it is made from, keeps a saved
/// pending wrap only at the right edge. So one a back tab kept is lost, and
/// the next character lands in place. If this starts failing, the library
/// keeps it now: make this test check that it survives, and drop the limit
/// from the docs.
#[test]
fn a_pending_wrap_saved_by_1049_away_from_the_edge_isnt_carried() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b[3;1H01234567890123456789\x1b[Z\x1b[?1049h on the alternate screen");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    a.feed(b"\x1b[?1049lX");
    b.feed(b"\x1b[?1049lX");
    assert_eq!(a.rows()[2], "X");
    assert_eq!(b.rows()[2], "0123456789012345X789");
}

/// A combining mark printed with a pending wrap joins the cell under the
/// cursor, not the one before it.
#[test]
fn a_combining_mark_after_a_back_tab_joins_the_same_cell() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"01234567890123456789\x1b[Z");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, "\u{301}".as_bytes());
    assert_eq!(b.rows()[0], "01234567890123456\u{301}789");
}

/// In origin mode the cursor is restored with the program's origin mode,
/// so the line feed of the wrap scrolls the program's region.
#[test]
fn a_pending_wrap_kept_by_a_back_tab_survives_in_origin_mode() {
    let mut a = Screen::new(20, 5).unwrap();
    a.feed(b"top\x1b[2;4r\x1b[?6h\x1b[3;1Hregion bottom row 3!\x1b[2Z\x1b[1;31m");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"X\x1b[1;1Hhome");
    assert_eq!(b.rows()[0], "top");
    assert_eq!(b.rows()[3], "X");
}

/// Printing at a right margin (DECSLRM) leaves a pending wrap there, away
/// from the right edge.
#[test]
fn a_pending_wrap_at_a_right_margin_survives() {
    let mut a = Screen::new(20, 4).unwrap();
    a.feed(b"\x1b[?69h\x1b[1;10s\x1b[3;1H0123456789");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"X");
    assert_eq!(b.rows()[3], "X");
}

/// Pins a limit (docs/sessions.md, "Planned restart"): the library's
/// snapshot keeps a pending wrap only at the right edge, so a screen
/// restored from one loses a pending wrap a back tab kept. If this starts
/// failing, the library keeps it now: make this test check that it
/// survives, and drop the limit from the docs.
#[test]
fn a_snapshot_loses_a_pending_wrap_away_from_the_edge() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b[3;1H01234567890123456789\x1b[Z");
    let mut b = Screen::from_snapshot(&a.snapshot().unwrap()).unwrap();
    assert_eq!((b.rows(), b.cursor()), (a.rows(), a.cursor()));
    a.feed(b"X");
    b.feed(b"X");
    assert_eq!(a.rows()[2], "X");
    assert_eq!(b.rows()[2], "0123456789012345X789");
}

/// Pins a limit (docs/sessions.md, "What a redraw carries"): the saved
/// cursor. Without a pending wrap away from the edge, the receiver's saved
/// cursor is the reset's (home, with defaults), as for a program that never
/// saved one. With one, the redraw saves its own cursor to make the wait,
/// so a restore without a save (DECRC here; also `CSI u` and leaving mode
/// 1049 while on the primary screen) lands on the redraw's cursor, still
/// waiting to wrap, instead of home: the next character scrolls the
/// receiver.
#[test]
fn a_restore_without_a_save_after_a_kept_pending_wrap_lands_on_the_redraws_cursor() {
    for restore in [&b"\x1b8"[..], b"\x1b[u", b"\x1b[?1049l"] {
        let mut a = Screen::new(20, 5).unwrap();
        a.feed(b"\x1b[5;1Habcdefghijklmnopqrst\x1b[Z");
        let mut b = redraw_into_garbage(&a);
        assert_same(&a, &b);
        for t in [&mut a, &mut b] {
            t.feed(restore);
            t.feed(b"X");
        }
        let restore = String::from_utf8_lossy(restore);
        assert_eq!(a.rows(), ["X", "", "", "", "abcdefghijklmnopqrst"], "{restore:?}");
        assert_eq!(b.rows(), ["", "", "", "abcdefghijklmnopqrst", "X"], "{restore:?}");
    }

    // Without a pending wrap away from the edge, the restore goes home on
    // both.
    let mut a = Screen::new(20, 5).unwrap();
    a.feed(b"\x1b[5;1Habcdefghijklmnop");
    let mut b = redraw_into_garbage(&a);
    feed_both(&mut a, &mut b, b"\x1b8X");
    assert_eq!(b.rows()[0], "X");
}

#[test]
fn a_full_screen_redraws_without_scrolling() {
    let mut a = Screen::new(10, 3).unwrap();
    a.feed(b"row one\r\nrow two\r\nrow three");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"\r\nrow four");
}

#[test]
fn origin_mode_and_scroll_region_come_across() {
    let mut a = Screen::new(20, 8).unwrap();
    a.feed(b"top\r\n\x1b[3;6r\x1b[?6h\x1b[2;4Hin region");
    let mut b = redraw_into_garbage(&a);
    assert_same(&a, &b);
    feed_both(&mut a, &mut b, b"\x1b[H\r\n\n\n\n\nscrolled\x1b[1;1Horigin");
}

#[test]
fn output_cut_mid_sequence_finishes_on_the_receiver() {
    let cuts: [(&[u8], &[u8]); 4] = [
        (b"plain \x1b[3", b"1mred"),
        (b"title \x1b]2;half", b" a title\x07done"),
        ("wide \u{65e5}".as_bytes().split_at(8).0, "wide \u{65e5}".as_bytes().split_at(8).1),
        (b"esc \x1b", b"[1mbold"),
    ];
    for (first, rest) in cuts {
        let mut a = Screen::new(30, 3).unwrap();
        a.feed(first);
        let mut b = redraw_into_garbage(&a);
        feed_both(&mut a, &mut b, rest);
    }
}

#[test]
fn a_redraw_is_only_the_visible_screen() {
    let mut a = Screen::new(80, 24).unwrap();
    for i in 0..5000 {
        a.feed(format!("\x1b[3{}mline {i} with some colour\x1b[0m\r\n", i % 8).as_bytes());
    }
    let redraw = a.redraw();
    assert!(redraw.len() < 16 * 1024, "{} bytes", redraw.len());
    let b = redraw_into_garbage(&a);
    assert_same(&a, &b);
}

#[test]
fn a_large_screen_redraws() {
    let mut a = Screen::new(400, 120).unwrap();
    for i in 0..200 {
        a.feed(format!("\x1b[38;2;{};{};{}m{}\r\n", i, 255 - i, i / 2, "█▀".repeat(190)).as_bytes());
    }
    let b = redraw_into_garbage(&a);
    assert_same(&a, &b);
}

#[test]
fn an_open_hyperlink_comes_across_and_a_stale_one_doesnt() {
    let mut a = Screen::new(30, 3).unwrap();
    a.feed(b"\x1b]8;;https://a.example\x1b\\open ");
    let mut b = redraw_into_garbage(&a);
    feed_both(&mut a, &mut b, b"still linked");
    assert!(String::from_utf8_lossy(&b.styled()).contains("a.example"), "{:?}", String::from_utf8_lossy(&b.styled()));
    // Garbage left a link open on the receiver; this screen has none.
    let plain = Screen::new(30, 3).unwrap();
    let mut b = redraw_into_garbage(&plain);
    b.feed(b"not linked");
    assert!(!String::from_utf8_lossy(&b.styled()).contains("garbage.example"));
}

#[test]
fn kitty_keyboard_flags_come_across() {
    let mut a = Screen::new(20, 3).unwrap();
    a.feed(b"\x1b[=11;1u");
    let b = redraw_into_garbage(&a);
    assert_eq!(raw(&b).kitty_keyboard_flags(), Some(11));
    assert_same(&a, &b);
}

// A string sequence longer than the continuation kept, cut by a late join:
// its rest arrives live and must be swallowed, not printed.
#[test]
fn a_long_sequence_cut_by_a_late_join_is_swallowed() {
    let long = "Q".repeat(redraw::MAX_CONTINUATION + 10_000);
    let cases: [(&str, &str); 3] = [("\x1b]52;c;", "\x07"), ("\x1bP1$t", "\x1b\\"), ("\x1b_G", "\x1b\\")];
    for (start, end) in cases {
        let mut a = Screen::new(40, 4).unwrap();
        a.feed(b"$ ");
        a.feed(format!("{start}{long}").as_bytes());
        let mut b = redraw_into_garbage(&a);
        let rest = format!("QQQQ{end}ok");
        feed_both(&mut a, &mut b, rest.as_bytes());
        assert_eq!(b.rows()[0], "$ ok", "{start:?}");
    }
}

#[test]
fn a_failed_resize_leaves_the_screen_as_it_was() {
    let mut s = Screen::new(40, 6).unwrap();
    s.feed(b"\x1b]2;kept\x07\x1b[31mred\x1b[0m line\r\nsecond\x1b[?25l");
    s.take_events();
    let (rows, cursor, styled) = (s.rows(), s.cursor(), s.styled());

    s.fail_next_resize();
    let err = s.resize(80, 10).unwrap_err().to_string();
    assert!(err.contains("out of memory"), "{err}");
    assert!(s.is_usable());
    assert_eq!(s.size(), (40, 6));
    assert_eq!((s.rows(), s.cursor(), s.styled()), (rows, cursor, styled));
    assert_eq!(s.title().as_deref(), Some("kept"));
    assert!(!s.cursor_visible());
    // The rebuild doesn't report the title again, and still reports events.
    assert_eq!(s.take_events(), []);
    s.feed(b"\x07");
    assert_eq!(s.take_events(), [Event::Bell]);
    s.resize(80, 10).unwrap();
    assert_eq!(s.size(), (80, 10));
    assert_eq!(s.rows()[1], "second");
}

#[test]
fn the_default_cursor_and_colours_are_kept_when_the_screen_is_rebuilt() {
    let mut s = Screen::new(40, 6).unwrap();
    let colors = DefaultColors {
        foreground: Some(Rgb::new(0xdd, 0xdd, 0xdd)),
        background: Some(Rgb::new(0x11, 0x14, 0x19)),
        ..DefaultColors::default()
    };
    s.set_default_colors(&colors).unwrap();
    s.set_default_cursor(CursorShape::Bar, true).unwrap();
    s.feed(b"text");

    // A failed resize rebuilds the screen on a fresh terminal.
    s.fail_next_resize();
    assert!(s.resize(80, 10).is_err());
    assert!(s.is_usable());
    let mut state = RenderState::new().unwrap();
    state.update(&mut s).unwrap();
    let cursor = state.cursor();
    assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Bar, true), "the default cursor, set again");
    assert_eq!(state.colors().background, Rgb::new(0x11, 0x14, 0x19), "the default colours, set again");

    // Still the default, not a shape the redraw wrote: a program's reset goes back to it.
    s.feed(b"\x1b[2 q\x1b[0 q");
    state.update(&mut s).unwrap();
    let cursor = state.cursor();
    assert_eq!((cursor.shape, cursor.blinking), (CursorShape::Bar, true));
}

#[test]
fn a_failed_size_restore_after_a_column_switch_rebuilds_at_the_given_size() {
    let mut s = Screen::new(100, 10).unwrap();
    s.feed(b"before");
    s.fail_next_resize();
    s.feed(b"\x1b[?40h\x1b[?3h after");
    assert!(s.is_usable());
    assert_eq!(s.size(), (100, 10));
    s.feed(b" more");
    assert!(s.text().contains("after more"), "{:?}", s.text());
}

#[test]
fn an_unusable_screen_reads_blank_and_refuses_changes() {
    let mut s = Screen::new(20, 3).unwrap();
    s.feed(b"text");
    // As after a failed resize whose rebuild failed too.
    if let Some(poisoned) = s.raw.take() {
        poisoned.abandon();
    }
    assert!(!s.is_usable());
    s.feed(b"ignored");
    assert_eq!(s.rows(), ["", "", ""]);
    assert_eq!(s.size(), (20, 3));
    assert!(s.scrollback().is_empty() && s.styled().is_empty() && s.title().is_none());
    assert!(s.resize(30, 4).unwrap_err().to_string().contains("lost"));
    assert!(s.redraw_within(1 << 20).is_err());
    let mut b = Screen::new(20, 3).unwrap();
    b.feed(b"old");
    b.feed(&s.redraw());
    assert_eq!(b.rows(), ["", "", ""]);
}

/// A screenful in which every cell has a different style.
fn dense(cols: u16, rows: u16) -> Vec<u8> {
    let mut out = String::from("\x1b[H");
    for y in 0..rows {
        for x in 0..cols {
            let (r, g, b) = (x % 256, y % 256, (x + y) % 256);
            let _ = write!(
                out,
                "\x1b[{};38;2;{r};{g};{b};48;2;{b};{r};{g}m{}",
                1 + (x % 2),
                (b'a' + (x % 26) as u8) as char
            );
        }
    }
    out.push_str("\x1b[0m");
    out.into_bytes()
}

#[test]
fn a_redraw_over_its_budget_drops_the_primary_screen_then_fails() {
    let mut a = Screen::new(120, 40).unwrap();
    a.feed(&dense(120, 40));
    a.feed(b"\x1b[?1049h");
    a.feed(&dense(120, 40));
    let full = a.redraw();
    assert_eq!(a.redraw_within(full.len()).unwrap(), full);
    let visible = a.redraw_within(full.len() - 1).unwrap();
    assert!(visible.len() < full.len() / 2 + RESET.len() * 2, "{} of {}", visible.len(), full.len());
    // Without the primary screen, the visible one still comes across.
    let mut b = garbage_terminal(120, 40);
    b.feed(&visible);
    assert_same(&a, &b);
    let err = a.redraw_within(visible.len() - 1).unwrap_err().to_string();
    assert!(err.contains("too big to send"), "{err}");
}

#[test]
fn the_biggest_densest_screen_doesnt_fit_a_frame() {
    let mut a = Screen::new(MAX_COLS, MAX_ROWS).unwrap();
    a.feed(&dense(MAX_COLS, MAX_ROWS));
    let frame = 16 << 20;
    assert!(a.redraw().len() > frame, "{} bytes", a.redraw().len());
    assert!(a.redraw_within(frame).is_err());
}

/// `yori read`: the screen as plain text, its soft wraps joined into
/// the line the program wrote, wide characters whole, no
/// escape sequence; history before it as asked; none on the alternate
/// screen.
#[test]
fn plain_text_joins_wraps_keeps_wide_characters_and_has_no_escapes() {
    let mut s = Screen::new(10, 4).unwrap();
    s.feed(b"\x1b[31mred\x1b[0m line\r\n");
    s.feed("日本語テキスト".as_bytes());
    let p = s.plain(0).unwrap();
    assert_eq!(p.lines, ["red line", "日本語テキスト"]);
    assert!(p.history.is_empty());
    for i in 0..6 {
        s.feed(format!("\r\nline {i}").as_bytes());
    }
    let p = s.plain(2).unwrap();
    assert_eq!(p.lines.last().map(String::as_str), Some("line 5"));
    assert_eq!(p.history.len(), 2, "{p:?}");
    assert!(p.lines.iter().chain(&p.history).all(|l| !l.contains('\u{1b}')));
    let all = s.plain(10_000).unwrap();
    assert!(all.history.iter().any(|l| l == "red line"), "{all:?}");
    // The alternate screen has no history.
    s.feed(b"\x1b[?1049h\x1b[Hfull screen");
    let p = s.plain(50).unwrap();
    assert_eq!(p.lines, ["full screen"]);
    assert!(p.history.is_empty());
}
