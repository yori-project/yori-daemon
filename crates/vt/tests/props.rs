//! Property tests (engineering/daemon-testing.md, "VT parser input"): arbitrary
//! bytes never panic, and the screen size never changes unless resized.

use proptest::prelude::*;
use yori_vt::Screen;

/// Bytes biased towards what makes parsers interesting: escape sequence
/// introducers and terminators, UTF-8 lead and continuation bytes, and
/// digits and separators for parameters.
fn hostile_bytes() -> impl Strategy<Value = Vec<u8>> {
    let interesting = prop::sample::select(vec![
        0x1b, b'[', b']', b'P', b'_', b'^', b'\\', 0x07, 0x9b, 0x9d, 0x90, 0x9c, 0x18, 0x1a, b'?', b';', b':', b'0',
        b'1', b'3', b'9', b'h', b'l', b'm', b'H', b'J', b'K', b'r', b't', b'q', b' ', b'\r', b'\n', b'\t', 0x08, 0xc3,
        0xa9, 0xe6, 0x97, 0xa5, 0xf0, 0x9f, 0x98, 0x80, 0xff,
    ]);
    prop::collection::vec(prop_oneof![3 => interesting, 1 => any::<u8>()], 0..2048)
}

/// Sequences that change modes, screens and sizes, mixed into the input.
fn sequences() -> impl Strategy<Value = Vec<u8>> {
    let seqs: Vec<&'static [u8]> = vec![
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?47h",
        b"\x1b[?1047l",
        b"\x1b[?40h",
        b"\x1b[?3h",
        b"\x1b[?3l",
        b"\x1b[?7l",
        b"\x1b[?6h",
        b"\x1b[2;5r",
        b"\x1b[4h",
        b"\x1b[8;99;999t",
        b"\x1b#8",
        b"\x1bc",
        b"\x1b[3J",
        b"\x1b[?69h",
        b"\x1b[3;9s",
        b"\x1b]2;title\x07",
        b"\x1b]7;file://h/x\x07",
        b"\x1b[5 q",
        b"\x1b[=31;1u",
        b"\x1b]4;1;rgb:1/2/3\x07",
        b"\x1b]10;#123\x07",
        b"\x1b[38;2;1;2;3m",
        b"\x1b[999;999H",
        b"\x1b[999@",
        "日本語👍🏽e\u{301}".as_bytes(),
    ];
    prop::collection::vec(prop::sample::select(seqs), 0..32).prop_map(|v| v.concat())
}

fn input() -> impl Strategy<Value = Vec<Vec<u8>>> {
    prop::collection::vec(prop_oneof![hostile_bytes(), sequences(), any::<Vec<u8>>()], 1..8)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, .. ProptestConfig::default() })]

    #[test]
    fn arbitrary_bytes_never_panic_or_change_the_size(cols in 1u16..200, rows in 1u16..60, chunks in input()) {
        let mut t = Screen::new(cols, rows).unwrap();
        for chunk in &chunks {
            t.feed(chunk);
            prop_assert_eq!(t.size(), (cols, rows));
        }
        // Every reader copes with whatever state the bytes left.
        prop_assert_eq!(t.rows().len(), usize::from(rows));
        let (x, y) = t.cursor();
        prop_assert!(x < cols && y < rows, "cursor {:?} outside {}x{}", (x, y), cols, rows);
        let _ = (t.text(), t.scrollback(), t.styled(), t.title(), t.cwd(), t.take_events());
        // A redraw of it is itself safe input that keeps the size.
        let mut b = Screen::new(cols, rows).unwrap();
        b.feed(&t.redraw());
        prop_assert_eq!(b.size(), (cols, rows));
    }

    #[test]
    fn the_size_changes_only_by_resizing(
        start in (1u16..120, 1u16..40),
        steps in prop::collection::vec((prop::option::of((1u16..150, 1u16..50)), hostile_bytes()), 1..6),
    ) {
        let mut t = Screen::new(start.0, start.1).unwrap();
        let mut size = start;
        for (resize, bytes) in steps {
            if let Some((cols, rows)) = resize {
                t.resize(cols, rows).unwrap();
                size = (cols, rows);
            }
            t.feed(&bytes);
            prop_assert_eq!(t.size(), size);
            prop_assert_eq!(t.rows().len(), usize::from(size.1));
        }
    }

    /// From 2 columns: in a 1-column terminal a 2-cell character can't
    /// be shown at all, and the formatter writes such a row differently.
    #[test]
    fn a_redraw_of_plain_text_matches_on_a_fresh_terminal(
        cols in 2u16..80,
        rows in 1u16..20,
        lines in prop::collection::vec("[a-zA-Z0-9 日本👍é]{0,100}", 0..30),
    ) {
        let mut a = Screen::new(cols, rows).unwrap();
        a.feed(lines.join("\r\n").as_bytes());
        let mut b = Screen::new(cols, rows).unwrap();
        b.feed(&a.redraw());
        prop_assert_eq!(b.rows(), a.rows());
        prop_assert_eq!(b.cursor(), a.cursor());
        prop_assert_eq!(b.styled(), a.styled());
    }

    /// Snapshots are read from files a crash, a disk or another build may
    /// have damaged: no bytes may panic, whether random or a real snapshot
    /// with bytes changed or cut off.
    #[test]
    fn arbitrary_bytes_never_panic_as_a_snapshot(
        junk in hostile_bytes(),
        lines in prop::collection::vec("[a-z0-9 ]{0,60}", 0..40),
        flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
        cut in any::<prop::sample::Index>(),
    ) {
        let _ = Screen::from_snapshot(&junk);
        let mut prefixed = b"GHOSTSNP\x01\x00".to_vec();
        prefixed.extend(&junk);
        let _ = Screen::from_snapshot(&prefixed);

        let mut a = Screen::new(40, 6).unwrap();
        a.feed(lines.join("\r\n").as_bytes());
        let real = a.snapshot().unwrap();
        let mut damaged = real.clone();
        for (at, byte) in flips {
            let i = at.index(damaged.len());
            damaged[i] ^= byte | 1;
        }
        if let Ok(b) = Screen::from_snapshot(&damaged) {
            // Whatever decodes is a working screen of an allowed size.
            let (cols, rows) = b.size();
            prop_assert!(yori_vt::check_size(cols, rows).is_ok());
            let _ = b.redraw();
        }
        let truncated = &real[..cut.index(real.len())];
        prop_assert!(Screen::from_snapshot(truncated).is_err(), "a truncated snapshot can't be complete");
    }
}

/// One piece of a program's output: text (wide and combining characters
/// too), control characters, cursor movement, editing, scroll regions,
/// tab stops, styles and the modes that change where text lands (insert,
/// origin, autowrap). Not the saved cursor (DECSC): a redraw doesn't carry
/// it (docs/sessions.md, "What a redraw carries").
fn vt_piece() -> impl Strategy<Value = Vec<u8>> {
    let fixed: Vec<&'static [u8]> = vec![
        b"\r",
        b"\n",
        b"\t",
        b"\x08",
        b"\r\n",
        b"\x1bH",
        b"\x1b[g",
        b"\x1b[3g",
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b[?6h",
        b"\x1b[?6l",
        b"\x1b[?7h",
        b"\x1b[?7l",
        b"\x1b[r",
        b"\x1bD",
        b"\x1bM",
        b"\x1bE",
        b"\x1b[K",
        b"\x1b[1K",
        b"\x1b[2K",
        b"\x1b[J",
        b"\x1b[1J",
        b"\x1b[2J",
        b"\x1b[0m",
        b"\x1b[1;31m",
        b"\x1b[7m",
        b"\x1b[44m",
        b"\x1b[38;5;208m",
        b"\x1b[4:3m",
        "日本".as_bytes(),
        "👍🏽".as_bytes(),
        "e\u{301}".as_bytes(),
        "é".as_bytes(),
    ];
    // Not REP (`b`): the character it repeats is the last one printed,
    // which a redraw doesn't carry either.
    let finals = vec!['H', 'f', 'A', 'B', 'C', 'D', 'G', 'd', '@', 'P', 'X', 'L', 'M', 'S', 'T', 'I', 'Z'];
    let numbered = (prop::sample::select(finals), 0u16..30, 0u16..50).prop_map(|(f, a, b)| match f {
        'H' | 'f' => format!("\x1b[{a};{b}{f}").into_bytes(),
        _ => format!("\x1b[{a}{f}").into_bytes(),
    });
    let region = (1u16..15, 1u16..15).prop_map(|(top, bottom)| format!("\x1b[{top};{bottom}r").into_bytes());
    prop_oneof![
        4 => "[a-z ]{1,12}".prop_map(String::into_bytes),
        4 => prop::sample::select(fixed).prop_map(<[u8]>::to_vec),
        3 => numbered,
        1 => region,
    ]
}

fn vt_output(max: usize) -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(vt_piece(), 0..max).prop_map(|v| v.concat())
}

proptest! {
    // 256 cases unless PROPTEST_CASES says otherwise.
    #![proptest_config(ProptestConfig::default())]

    /// A late joiner's screen: the redraw of what a program wrote shows the
    /// same text and cursor, and keeps doing so when the same output
    /// follows (so the modes, scroll region, tab stops and wrap state came
    /// across too). Styles are checked cell by cell in `src/tests.rs`;
    /// here they would differ in ways nobody can see (a space with no style
    /// against an empty cell).
    #[test]
    fn a_redraw_matches_and_keeps_matching_after_any_output(
        cols in 2u16..40,
        rows in 1u16..12,
        alternate in any::<bool>(),
        before in vt_output(60),
        after in vt_output(30),
    ) {
        let mut a = Screen::new(cols, rows).unwrap();
        if alternate {
            a.feed(b"shell\r\n\x1b[?1049h");
        }
        a.feed(&before);
        let mut b = Screen::new(cols, rows).unwrap();
        b.feed(&a.redraw());
        let shown = String::from_utf8_lossy(&before).into_owned();
        prop_assert_eq!(b.rows(), a.rows(), "after the redraw of {:?}", shown);
        prop_assert_eq!(b.cursor(), a.cursor(), "after the redraw of {:?}", shown);
        a.feed(&after);
        b.feed(&after);
        let then = String::from_utf8_lossy(&after).into_owned();
        prop_assert_eq!(b.rows(), a.rows(), "{:?} then {:?}", shown, then);
        prop_assert_eq!(b.cursor(), a.cursor(), "{:?} then {:?}", shown, then);
    }
}

/// A piece of output that keeps the cursor busy around the right edge and
/// the bottom of a `cols`×`rows` screen: text long enough to soft-wrap,
/// every horizontal move (CUF, CUB, CHT, CBT, CHA, HT, BS, CR) and CUP with
/// counts up to past the edge, tab stops, combining and wide characters,
/// autowrap, origin mode, scroll regions and left and right margins. Some
/// moves keep a pending wrap (a back tab from the right edge does), and a
/// right margin sets one away from the edge.
fn wrap_piece(cols: u16, rows: u16) -> impl Strategy<Value = Vec<u8>> {
    let fixed: Vec<&'static [u8]> = vec![
        b"\t",
        b"\x08",
        b"\r",
        b"\n",
        b"\r\n",
        b"\x1bH",
        b"\x1b[g",
        b"\x1b[3g",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b[?6h",
        b"\x1b[?6l",
        b"\x1b[?69h",
        b"\x1b[?69l",
        b"\x1b[r",
        b"\x1b[1;7m",
        b"\x1b[0m",
        "\u{301}".as_bytes(),
        "日本".as_bytes(),
    ];
    let moves = (prop::sample::select(vec!['C', 'D', 'I', 'Z', 'G']), 0..=cols + 1)
        .prop_map(|(f, n)| format!("\x1b[{n}{f}").into_bytes());
    let cup = (0..=rows + 1, 0..=cols + 1).prop_map(|(r, c)| format!("\x1b[{r};{c}H").into_bytes());
    let margins = (1..=cols, 1..=cols).prop_map(|(l, r)| format!("\x1b[{l};{r}s").into_bytes());
    let region = (1..=rows, 1..=rows).prop_map(|(t, b)| format!("\x1b[{t};{b}r").into_bytes());
    let text = prop::string::string_regex(&format!("[a-z ]{{1,{}}}", 2 * usize::from(cols) + 2)).unwrap();
    prop_oneof![
        4 => text.prop_map(String::into_bytes),
        4 => moves,
        2 => cup,
        3 => prop::sample::select(fixed).prop_map(<[u8]>::to_vec),
        1 => margins,
        1 => region,
    ]
}

/// A screen size and output for it: `before` the redraw, `after` it.
fn wrap_case() -> impl Strategy<Value = (u16, u16, Vec<u8>, Vec<u8>)> {
    (2u16..24, 1u16..6).prop_flat_map(|(cols, rows)| {
        let output = move |max| prop::collection::vec(wrap_piece(cols, rows), 0..max).prop_map(|v| v.concat());
        (Just(cols), Just(rows), output(40), output(12))
    })
}

proptest! {
    // 256 cases unless PROPTEST_CASES says otherwise.
    #![proptest_config(ProptestConfig::default())]

    /// The wrap state comes across whatever moved the cursor: after the
    /// redraw, the same output (and then a combining mark and text, which
    /// land where a pending wrap says) leaves both screens alike. On the
    /// alternate screen too, which a program never leaves here: a pending
    /// wrap saved by mode 1049 away from the right edge isn't carried
    /// (docs/sessions.md, "What a redraw carries").
    #[test]
    fn a_redraw_keeps_the_wrap_state_whatever_moved_the_cursor(
        (cols, rows, before, after) in wrap_case(),
        alternate in any::<bool>(),
    ) {
        let mut a = Screen::new(cols, rows).unwrap();
        if alternate {
            a.feed(b"shell\r\n\x1b[?1049h");
        }
        a.feed(&before);
        let mut b = Screen::new(cols, rows).unwrap();
        b.feed(&a.redraw());
        let shown = String::from_utf8_lossy(&before).into_owned();
        prop_assert_eq!(b.rows(), a.rows(), "after the redraw of {:?}", shown);
        prop_assert_eq!(b.cursor(), a.cursor(), "after the redraw of {:?}", shown);
        // What followed the redraw so far, for the failure message.
        let mut then = String::new();
        for more in [&after[..], "\u{301}xy".as_bytes()] {
            a.feed(more);
            b.feed(more);
            then.push_str(&String::from_utf8_lossy(more));
            prop_assert_eq!(b.rows(), a.rows(), "{:?} then {:?}", shown, then);
            prop_assert_eq!(b.cursor(), a.cursor(), "{:?} then {:?}", shown, then);
        }
    }
}
