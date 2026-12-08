use crate::Screen;

/// The protocol's bounds (`yori_proto::MAX_HISTORY_LINES`, `MAX_HISTORY_BYTES`).
const MAX_HISTORY_LINES: usize = 10_000;
const MAX_HISTORY_BYTES: usize = 4 << 20;

/// `lines` numbered lines, every third one coloured.
fn output(lines: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..lines {
        if i % 3 == 0 {
            out.extend(format!("\x1b[1;31mline {i}\x1b[0m\r\n").into_bytes());
        } else {
            out.extend(format!("line {i}\r\n").into_bytes());
        }
    }
    out
}

/// A fresh screen the size of `from`, given `from`'s history as a pane is
/// (the rows, the end, then the redraw).
fn receiver(from: &Screen, lines: usize, max_bytes: usize) -> Screen {
    let (cols, rows) = from.size();
    let mut to = Screen::new(cols, rows).unwrap();
    to.feed(&from.history(lines, max_bytes).unwrap().bytes);
    to.end_history();
    to.feed(&from.redraw());
    to
}

#[test]
fn the_receiver_scrolls_back_to_every_row_and_shows_the_same_screen() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(&output(200));
    a.feed(b"$ ");
    let history = a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap();
    assert_eq!(history.rows, a.scrollback().len());
    assert!(history.bytes.windows(2).any(|w| w == b"\x1b["), "colours come along");
    let b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
    assert_eq!(b.scrollback(), a.scrollback());
    assert_eq!(b.rows(), a.rows());
    assert_eq!(b.cursor(), a.cursor());
}

#[test]
fn a_short_history_leaves_no_blank_rows_behind() {
    for lines in [1, 2, 5, 6, 7] {
        let mut a = Screen::new(30, 6).unwrap();
        a.feed(&output(lines + 5));
        let b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
        assert_eq!(b.scrollback(), a.scrollback(), "{lines}");
        assert_eq!(b.rows(), a.rows(), "{lines}");
    }
}

#[test]
fn no_scrollback_is_no_history() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(b"one\r\ntwo");
    assert_eq!(a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap(), super::History::default());
    let b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
    assert!(b.scrollback().is_empty());
    assert_eq!(b.rows(), a.rows());
}

#[test]
fn only_the_newest_lines_asked_for_come() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(&output(200));
    let history = a.history(10, MAX_HISTORY_BYTES).unwrap();
    assert_eq!(history.rows, 10);
    let b = receiver(&a, 10, MAX_HISTORY_BYTES);
    let all = a.scrollback();
    assert_eq!(b.scrollback(), all[all.len() - 10..]);
}

#[test]
fn past_the_byte_bound_the_oldest_rows_are_left_out() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(&output(2000));
    let whole = a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap();
    let max = whole.bytes.len() / 3;
    let cut = a.history(MAX_HISTORY_LINES, max).unwrap();
    assert!(cut.bytes.len() <= max && cut.rows < whole.rows && cut.rows > 0, "{} of {}", cut.rows, whole.rows);
    let b = receiver(&a, MAX_HISTORY_LINES, max);
    let all = a.scrollback();
    assert_eq!(b.scrollback(), all[all.len() - cut.rows..]);
    assert_eq!(a.history(MAX_HISTORY_LINES, 3).unwrap(), super::History::default(), "not even one row fits");
}

#[test]
fn rows_past_the_byte_bound_are_written_out_once_and_never_checked() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(&output(2000));
    let whole = a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap();
    super::WORK.with(|w| w.set((0, 0)));
    let cut = a.history(MAX_HISTORY_LINES, whole.bytes.len() / 3).unwrap();
    assert!(cut.rows > 0);
    // Too long: written out, and fewer tried. Then the rows that fit,
    // checked once (they land the same, so they're written out no more).
    let (formats, checks) = super::WORK.with(|w| w.get());
    assert_eq!(checks, 1, "{formats} formats, {checks} checks");
    assert!((2..=3).contains(&formats), "{formats} formats, {checks} checks");
}

#[test]
fn behind_the_alternate_screen_the_shells_history_comes() {
    let mut a = Screen::new(30, 6).unwrap();
    a.feed(&output(50));
    a.feed(b"$ vim\r\n\x1b[?1049h\x1b[Hediting");
    let history = a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap();
    assert!(history.rows > 40, "{}", history.rows);
    let mut b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
    assert_eq!(b.rows(), a.rows());
    a.feed(b"\x1b[?1049l");
    b.feed(b"\x1b[?1049l");
    assert_eq!(b.scrollback(), a.scrollback());
    assert_eq!(b.rows(), a.rows());
}

#[test]
fn soft_wrapped_lines_reflow_on_the_receiver() {
    let mut a = Screen::new(20, 4).unwrap();
    for i in 0..30 {
        a.feed(format!("{i:02} {}\r\n", "x".repeat(30)).as_bytes());
    }
    // Where the history meets the screen, a line wrapped across the two is
    // broken there: short lines on the screen.
    a.feed(b"one\r\ntwo\r\nthree\r\n");
    let mut b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
    assert_eq!(b.scrollback(), a.scrollback());
    a.resize(60, 4).unwrap();
    b.resize(60, 4).unwrap();
    assert_eq!(b.scrollback(), a.scrollback());
    assert!(a.scrollback().iter().any(|row| row.len() == 33), "rejoined: {:?}", a.scrollback());
}

#[test]
fn a_wrapped_row_starting_with_erased_cells_still_lands() {
    let mut a = Screen::new(10, 3).unwrap();
    for i in 0..20 {
        // A wrapped line whose second row starts with erased cells:
        // printed past the edge, then the start of that row erased.
        a.feed(format!("{i:02}xxxxxxxxyyyy\x1b[1K\r\n").as_bytes());
    }
    let b = receiver(&a, MAX_HISTORY_LINES, MAX_HISTORY_BYTES);
    assert_eq!(b.scrollback(), a.scrollback());
}

/// How long the biggest history takes to write out, and to feed: `cargo
/// test -p yori-vt --lib -- --ignored time_the_biggest_history
/// --nocapture`. The daemon writes it out off the terminal's lock, from a
/// snapshot taken under it (below).
#[test]
#[ignore = "a timing to read by hand, not a check: --ignored --nocapture"]
fn time_the_biggest_history() {
    for cols in [80u16, 200] {
        let mut a = Screen::new(cols, 50).unwrap();
        let mut out = Vec::new();
        for i in 0..12_000 {
            let text: String = (0..usize::from(cols) - 10).map(|c| char::from(b'a' + (c % 26) as u8)).collect();
            out.extend(format!("\x1b[3{}m{i:05}\x1b[0m {text}\r\n", i % 8).into_bytes());
        }
        a.feed(&out);
        let started = std::time::Instant::now();
        let history = a.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap();
        let took = started.elapsed();
        println!("{cols} columns: {} rows, {} bytes, {took:?}", history.rows, history.bytes.len());
        // What the daemon does under the terminal's lock instead: a
        // snapshot, from which the history is built elsewhere.
        let started = std::time::Instant::now();
        let snapshot = a.snapshot().unwrap();
        println!("  snapshot of {} bytes in {:?}", snapshot.len(), started.elapsed());
        let started = std::time::Instant::now();
        let copy = Screen::from_snapshot(&snapshot).unwrap();
        assert_eq!(copy.history(MAX_HISTORY_LINES, MAX_HISTORY_BYTES).unwrap(), history);
        println!("  read back and written out in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let mut b = Screen::new(cols, 50).unwrap();
        b.feed(&history.bytes);
        b.end_history();
        println!("  fed in {:?}", started.elapsed());
    }
}
