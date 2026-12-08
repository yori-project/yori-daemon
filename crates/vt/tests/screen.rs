//! What a program's output does to a terminal, through the public API:
//! parsing, resizing with reflow, reading text, cursor, title, directory
//! and scrollback, and program-set events.

use yori_vt::{DEFAULT_SCROLLBACK, Event, MAX_COLS, MAX_PENDING_EVENTS, MAX_ROWS, Screen, check_size};

fn term(cols: u16, rows: u16) -> Screen {
    Screen::new(cols, rows).unwrap()
}

#[test]
fn utf8_and_escape_sequences_split_across_feeds_are_parsed() {
    let mut t = term(40, 5);
    // a, 中 split 1+2, ESC [ 3 1 m byte by byte, R, 😀 split 2+2, an OSC 2
    // title split mid-string and mid-terminator, SGR 0, é as e + a combining
    // accent split mid-character.
    let parts: [&[u8]; 19] = [
        b"a",
        b"\xe4",
        b"\xb8\xad",
        b"\x1b",
        b"[",
        b"3",
        b"1",
        b"m",
        b"R",
        b"\xf0\x9f",
        b"\x98\x80",
        b"\x1b]2;sp",
        b"lit ti",
        b"tle\x1b",
        b"\\",
        b"\x1b[",
        b"0m",
        b"e\xcc",
        b"\x81",
    ];
    for part in parts {
        t.feed(part);
    }
    assert_eq!(t.rows()[0], "a中R😀e\u{301}");
    assert_eq!(t.title().as_deref(), Some("split title"));
    // a=1, 中=2, R=1, 😀=2, é=1 cells.
    assert_eq!(t.cursor(), (7, 0));
    // Only R is red.
    let styled = String::from_utf8(t.styled()).unwrap();
    assert!(styled.contains("38;5;1mR"), "{styled:?}");
}

#[test]
fn bytes_fed_one_at_a_time_read_the_same_as_all_at_once() {
    let input = "\x1b[1;32mgreen\x1b[0m wide 日本語 \x1b]0;t\x07\r\n\x1b[2;5Hmoved \u{1f44d}\u{1f3fd} done".as_bytes();
    let mut whole = term(30, 4);
    whole.feed(input);
    let mut bytewise = term(30, 4);
    for b in input {
        bytewise.feed(std::slice::from_ref(b));
    }
    assert_eq!(whole.rows(), bytewise.rows());
    assert_eq!(whole.styled(), bytewise.styled());
    assert_eq!(whole.cursor(), bytewise.cursor());
    assert_eq!(whole.title(), bytewise.title());
}

#[test]
fn malformed_input_is_shown_or_ignored_never_fatal() {
    let mut t = term(20, 3);
    t.feed(b"\xff\xfe bad utf8 \x1b[999999999999;-1;;;H \x1b]\x07 \x1bP\x9c \xc3");
    t.feed(b"ok");
    assert!(t.text().contains("ok"), "{:?}", t.text());
    assert_eq!(t.size(), (20, 3));
}

#[test]
fn narrowing_rewraps_a_long_line_into_more_rows() {
    let mut t = term(20, 6);
    let line = "0123456789abcdefghijABCDEFGHIJklmnopqrstUVWXY";
    t.feed(format!("$ {line}\r\nnext").as_bytes());
    assert_eq!(t.rows()[..4], ["$ 0123456789abcdefgh", "ijABCDEFGHIJklmnopqr", "stUVWXY", "next"]);

    t.resize(10, 6).unwrap();
    // 47 characters over 5 rows of 10, then "next"; the top row went into
    // the scrollback.
    let all: Vec<String> = t.scrollback().into_iter().chain(t.rows()).collect();
    assert_eq!(all.concat(), format!("$ {line}next"), "{all:?}");
    assert_eq!(all.iter().filter(|r| !r.is_empty()).count(), 6, "{all:?}");
    assert_eq!(t.size(), (10, 6));
}

#[test]
fn widening_rejoins_wrapped_rows() {
    let mut t = term(20, 6);
    let line = "0123456789abcdefghijABCDEFGHIJklmnopqrstUVWXY";
    t.feed(format!("$ {line}\r\nnext").as_bytes());
    t.resize(50, 6).unwrap();
    assert_eq!(t.rows()[..2], [format!("$ {line}"), "next".to_string()]);
    assert_eq!(t.cursor(), (4, 1));
}

#[test]
fn narrowing_then_widening_gives_the_screen_back() {
    let mut t = term(30, 5);
    t.feed(b"one two three four five six seven eight nine ten\r\nshort\r\n$ ");
    let before = t.rows();
    t.resize(7, 5).unwrap();
    t.resize(30, 5).unwrap();
    assert_eq!(t.rows(), before);
}

#[test]
fn a_zero_size_is_refused() {
    assert!(Screen::new(0, 10).is_err());
    assert!(Screen::new(10, 0).is_err());
    let mut t = term(10, 10);
    let err = t.resize(0, 5).unwrap_err().to_string();
    assert!(err.contains("at least one column"), "{err}");
    assert_eq!(t.size(), (10, 10));
}

#[test]
fn a_size_above_the_ceiling_is_refused_and_changes_nothing() {
    assert!(Screen::new(MAX_COLS + 1, 10).is_err());
    assert!(Screen::with_scrollback(10, MAX_ROWS + 1, 0).is_err());
    assert!(check_size(MAX_COLS, MAX_ROWS).is_ok());
    let mut t = Screen::new(MAX_COLS, MAX_ROWS).unwrap();
    t.resize(80, 24).unwrap();
    t.feed(b"kept");
    let err = t.resize(MAX_COLS + 1, 24).unwrap_err().to_string();
    assert!(err.contains("can't be wider than 1000 columns"), "{err}");
    let err = t.resize(80, u16::MAX).unwrap_err().to_string();
    assert!(err.contains("can't be taller than 500 rows"), "{err}");
    assert_eq!(t.size(), (80, 24));
    assert_eq!(t.rows()[0], "kept");
}

#[test]
fn rows_text_and_cursor_describe_the_visible_screen() {
    let mut t = term(20, 4);
    t.feed(b"\r\n  indented   \r\n\x1b[1mbold\x1b[0m");
    assert_eq!(t.rows(), ["", "  indented", "bold", ""]);
    assert_eq!(t.text(), "\n  indented\nbold\n");
    assert_eq!(t.cursor(), (4, 2));
    assert!(t.cursor_visible());
    t.feed(b"\x1b[?25l");
    assert!(!t.cursor_visible());
}

#[test]
fn the_scrollback_holds_lines_above_the_screen_oldest_first() {
    let mut t = term(30, 5);
    for i in 0..30 {
        t.feed(format!("line {i:02}\r\n").as_bytes());
    }
    t.feed(b"prompt> ");
    let scrollback = t.scrollback();
    assert_eq!(scrollback.len(), 26);
    assert_eq!(scrollback[0], "line 00");
    assert_eq!(scrollback[25], "line 25");
    assert_eq!(t.rows(), ["line 26", "line 27", "line 28", "line 29", "prompt>"]);
    assert_eq!(t.cursor(), (8, 4));
}

#[test]
fn the_alternate_screen_has_no_scrollback_and_gives_the_screen_back() {
    let mut t = term(20, 3);
    t.feed(b"a\r\nb\r\nc\r\nd\r\n$ ");
    t.feed(b"\x1b[?1049h\x1b[Hfull screen program");
    assert!(t.alternate_screen());
    assert_eq!(t.rows()[0], "full screen program");
    assert!(t.scrollback().is_empty());
    t.feed(b"\x1b[?1049l");
    assert!(!t.alternate_screen());
    assert_eq!(t.rows(), ["c", "d", "$"]);
    assert_eq!(t.scrollback(), ["a", "b"]);
}

#[test]
fn at_least_the_default_scrollback_is_kept_at_any_width() {
    for cols in [8, 80, 211, 300] {
        let mut t = term(cols, 24);
        let mut chunk = String::new();
        for i in 0..(DEFAULT_SCROLLBACK + 5_000) {
            chunk.push_str(&format!("\x1b[3{}m{i}\x1b[0m\r\n", i % 8));
        }
        t.feed(chunk.as_bytes());
        let kept = t.scrollback().len();
        // Pages are dropped whole, so a few hundred extra rows may stay.
        assert!(kept >= DEFAULT_SCROLLBACK, "{cols} columns kept {kept}");
        assert!(kept < DEFAULT_SCROLLBACK + 5_000, "{cols} columns kept everything ({kept})");
        let newest = t.scrollback().last().cloned().unwrap();
        assert_eq!(newest, (DEFAULT_SCROLLBACK + 5_000 - 24).to_string(), "{cols} columns");
    }
}

#[test]
fn scrollback_can_be_smaller_or_off() {
    let mut t = Screen::with_scrollback(40, 5, 100).unwrap();
    for i in 0..5_000 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    let kept = t.scrollback().len();
    assert!((100..5_000).contains(&kept), "kept {kept}");

    let mut none = Screen::with_scrollback(40, 5, 0).unwrap();
    for i in 0..50 {
        none.feed(format!("{i}\r\n").as_bytes());
    }
    assert!(none.scrollback().is_empty(), "{:?}", none.scrollback());
    assert_eq!(none.rows()[3], "49");
}

#[test]
fn title_and_cwd_are_what_the_program_set() {
    let mut t = term(20, 3);
    assert_eq!(t.title(), None);
    assert_eq!(t.cwd(), None);
    t.feed(b"\x1b]0;zero title\x07");
    assert_eq!(t.title().as_deref(), Some("zero title"));
    t.feed(b"\x1b]2;two title\x1b\\");
    assert_eq!(t.title().as_deref(), Some("two title"));
    t.feed(b"\x1b]7;file://myhost/home/me/src%20dir\x1b\\");
    assert_eq!(t.cwd().as_deref(), Some("/home/me/src dir"));
    t.feed(b"\x1b]2;\x07\x1b]7;\x07");
    assert_eq!(t.title(), None);
    assert_eq!(t.cwd(), None);
}

#[test]
fn program_set_facts_arrive_as_events_in_order() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]2;building\x07\x07\x1b]7;file://h/tmp\x1b\\x\x07\x1b]2;done\x07");
    assert_eq!(
        t.take_events(),
        [
            Event::Title("building".into()),
            Event::Bell,
            Event::Cwd("/tmp".into()),
            Event::Bell,
            Event::Title("done".into())
        ]
    );
    assert_eq!(t.take_events(), []);
}

/// A program's clipboard write reaches the app only while
/// it allows writes; a read is never answered (a screen has nothing to
/// answer with), and other destinations are refused.
#[test]
fn clipboard_writes_arrive_only_while_allowed() {
    let mut t = term(20, 3);
    // "hello" in base64, for the standard clipboard.
    t.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(t.take_events(), [], "off by default");
    t.set_clipboard_writes(true);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;c;?\x07\x1b]52;p;aGVsbG8=\x07");
    assert_eq!(t.take_events(), [Event::ClipboardWrite("hello".into())]);
    // Split across feeds, as output arrives.
    t.feed(b"\x1b]52;c;d29y");
    t.feed(b"bGQ=\x1b\\");
    assert_eq!(t.take_events(), [Event::ClipboardWrite("world".into())]);
    t.set_clipboard_writes(false);
    t.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(t.take_events(), []);
    assert_eq!(t.rows()[0], "", "nothing drawn");
}

#[test]
fn events_waiting_to_be_taken_are_bounded() {
    let mut t = term(20, 3);
    t.feed(&vec![0x07; MAX_PENDING_EVENTS + 500]);
    t.feed(b"\x1b]2;last\x07");
    let events = t.take_events();
    assert_eq!(events.len(), MAX_PENDING_EVENTS);
    assert_eq!(events.last(), Some(&Event::Title("last".into())));
}

#[test]
fn a_program_cant_change_the_size() {
    let mut t = term(100, 10);
    // Allow 80/132 column switching, then ask for 132 columns.
    t.feed(b"before\x1b[?40h\x1b[?3h after");
    assert_eq!(t.size(), (100, 10));
    t.feed(b"\x1b[8;50;200t\x1b[?3l");
    assert_eq!(t.size(), (100, 10));
    t.feed(b"still here");
    assert!(t.text().contains("still here"), "{:?}", t.text());
}

#[test]
fn a_terminal_moves_to_another_thread() {
    let mut t = term(20, 3);
    t.feed(b"made here");
    let t = std::thread::spawn(move || {
        let mut t = t;
        t.feed(b" and there");
        t
    })
    .join()
    .unwrap();
    assert_eq!(t.rows()[0], "made here and there");
}

#[test]
fn a_redraw_shows_the_same_screen_on_a_fresh_terminal() {
    let mut a = term(30, 4);
    a.feed("\x1b]2;the title\x07\x1b[1;34mhello\x1b[0m\r\nworld 日本\x1b[2;3H".as_bytes());
    let mut b = term(30, 4);
    b.feed(&a.redraw());
    assert_eq!(b.rows(), a.rows());
    assert_eq!(b.styled(), a.styled());
    assert_eq!(b.cursor(), a.cursor());
    assert_eq!(b.title(), a.title());
}

/// Everything a person could tell apart, compared between two screens.
fn assert_same(a: &Screen, b: &Screen) {
    assert_eq!(b.size(), a.size());
    assert_eq!(b.rows(), a.rows());
    assert_eq!(b.scrollback(), a.scrollback());
    assert_eq!(b.styled(), a.styled());
    assert_eq!(b.cursor(), a.cursor());
    assert_eq!(b.cursor_visible(), a.cursor_visible());
    assert_eq!(b.alternate_screen(), a.alternate_screen());
    assert_eq!(b.title(), a.title());
    assert_eq!(b.cwd(), a.cwd());
    // The redraw also carries the palette, default colours, cursor shape,
    // modes and the primary screen behind an alternate one.
    assert_eq!(b.redraw(), a.redraw());
}

#[test]
fn a_snapshot_restores_the_whole_screen_scrollback_included() {
    let mut a = term(40, 6);
    a.feed(b"\x1b]2;snap title\x07\x1b]7;file://host/home/snap%20dir\x07");
    a.feed(b"\x1b]4;1;rgb:12/34/56\x07\x1b]10;rgb:aa/bb/cc\x07\x1b[5 q");
    for n in 0..120 {
        a.feed(format!("\x1b[3{}mline {n}\x1b[0m\r\n", n % 8).as_bytes());
    }
    a.feed("bold \x1b[1mtext\x1b[0m 日本\x1b[3;7H".as_bytes());
    assert!(a.scrollback().len() > 100, "{}", a.scrollback().len());

    let b = Screen::from_snapshot(&a.snapshot().unwrap()).unwrap();
    assert_same(&a, &b);
    assert_eq!(b.scrollback()[0], "line 0");

    // On the alternate screen, with the primary (and its scrollback) behind it.
    a.feed(b"\x1b[?1049h\x1b[Hfull screen app\x1b[?25l");
    let mut c = Screen::from_snapshot(&a.snapshot().unwrap()).unwrap();
    assert_same(&a, &c);
    // Both carry on alike: leaving the alternate screen brings the same
    // primary screen and scrollback back, and the restored one keeps working.
    a.feed(b"\x1b[?1049l\x1b[?25hafter");
    c.feed(b"\x1b[?1049l\x1b[?25hafter");
    assert_same(&a, &c);
    assert_eq!(c.scrollback()[0], "line 0");
}

#[test]
fn a_snapshot_taken_mid_sequence_finishes_it_after_restoring() {
    let mut a = term(20, 3);
    a.feed(b"x\x1b[3");
    let mut b = Screen::from_snapshot(&a.snapshot().unwrap()).unwrap();
    a.feed(b"1mred");
    b.feed(b"1mred");
    assert_same(&a, &b);
}

#[test]
fn a_damaged_truncated_or_foreign_snapshot_is_an_error() {
    let mut a = term(20, 3);
    a.feed(b"hello\r\nworld");
    let good = a.snapshot().unwrap();
    assert_eq!(yori_vt::snapshot_format(&good), Some(1));
    assert!(!yori_vt::GHOSTTY_COMMIT.is_empty());
    let mut flipped = good.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 0x55;
    let mut wrong_version = good.clone();
    wrong_version[8] = 0xee;
    let bad: [&[u8]; 6] =
        [b"", b"GHOSTSNP", b"not a snapshot at all", &good[..good.len() - 1], &flipped, &wrong_version];
    for bad in bad {
        assert!(Screen::from_snapshot(bad).is_err(), "{} bytes were accepted", bad.len());
    }
    assert_eq!(yori_vt::snapshot_format(b"garbage"), None);
    let too_big = vec![0u8; yori_vt::MAX_SNAPSHOT + 1];
    let why = Screen::from_snapshot(&too_big).err().unwrap().to_string();
    assert!(why.contains("bigger than"), "{why}");
}

#[test]
fn a_snapshot_says_its_size_and_one_too_big_is_refused_before_it_is_decoded() {
    let good = term(20, 3).snapshot().unwrap();
    assert_eq!(yori_vt::snapshot_size(&good), Some((20, 3)));
    // The columns in the terminal header (just after the envelope and the
    // record header), made too many: refused by the size, not by the
    // decoder (whose checksum no longer matches).
    let mut wide = good.clone();
    wide[20..22].copy_from_slice(&60_000u16.to_le_bytes());
    assert_eq!(yori_vt::snapshot_size(&wide), Some((60_000, 3)));
    let why = format!("{:#}", Screen::from_snapshot(&wide).err().unwrap());
    assert!(why.contains("wider than"), "{why}");
    for bad in [&b""[..], b"GHOSTSNP\x01\x00", b"GHOSTSNP\x01\x00\x01\x00\xff\xff\xff\xff"] {
        assert_eq!(yori_vt::snapshot_size(bad), None);
    }
}
