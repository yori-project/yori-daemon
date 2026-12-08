//! Property tests for the app's additions (engineering/daemon-testing.md, "VT
//! parser input"): whatever a program writes, rendering it never panics
//! and the render state's text is the screen's, however the updates fall;
//! and no key, mouse event, paste or selection panics. 256 cases unless
//! PROPTEST_CASES says otherwise; every input is bounded.

use proptest::prelude::*;
use yori_vt::{
    Key, KeyAction, KeyEncoder, KeyEvent, Mods, MouseAction, MouseButton, MouseEncoder, MouseEvent, MouseGeometry,
    RenderState, Screen, Scroll, Side,
};

/// Output that exercises what a renderer reads: wide and combining
/// characters, styles and colours, links, scrolling and scroll regions,
/// the alternate screen, palette changes, erases, synchronized output.
fn piece() -> impl Strategy<Value = Vec<u8>> {
    let pieces: Vec<&'static [u8]> = vec![
        b"hello",
        b"\r\n",
        b"\n",
        b"\r",
        b"\t",
        b"\x08",
        "日本語".as_bytes(),
        "e\u{301}".as_bytes(),
        "👍🏽".as_bytes(),
        "\u{200d}".as_bytes(),
        b"\x1b[?2027h",
        b"\x1b[1;31m",
        b"\x1b[38;2;1;2;3;48;5;200m",
        b"\x1b[4:3;58;5;9m",
        b"\x1b[7;8;9;53m",
        b"\x1b[m",
        b"\x1b]8;;https://example.com\x1b\\",
        b"\x1b]8;;\x1b\\",
        b"\x1b]4;1;rgb:12/34/56\x07",
        b"\x1b]11;#102030\x07",
        b"\x1b]104\x07",
        b"\x1b[?5h",
        b"\x1b[?5l",
        b"\x1b[2J",
        b"\x1b[3J",
        b"\x1b[K",
        b"\x1b[44m\x1b[2K",
        b"\x1b[H",
        b"\x1b[5;3H",
        b"\x1b[999;999H",
        b"\x1b[2;4r",
        b"\x1b[r",
        b"\x1b[S",
        b"\x1b[T",
        b"\x1b[L",
        b"\x1b[M",
        b"\x1b[3@",
        b"\x1b[3P",
        b"\x1bM",
        b"\x1bD",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?25l",
        b"\x1b[?25h",
        b"\x1b[3 q",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1bc",
        b"\x1b[",
        b"\x1b]",
        b"\xe6\x97",
    ];
    prop_oneof![
        4 => prop::sample::select(pieces).prop_map(<[u8]>::to_vec),
        1 => prop::collection::vec(any::<u8>(), 0..64),
    ]
}

fn output() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(piece(), 0..40).prop_map(|v| v.concat())
}

/// What happens between frames.
#[derive(Clone, Debug)]
enum Step {
    Feed(Vec<u8>),
    Resize(u16, u16),
    Scroll(isize),
    Update { draw: bool },
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        6 => output().prop_map(Step::Feed),
        1 => (1u16..100, 1u16..30).prop_map(|(c, r)| Step::Resize(c, r)),
        1 => (-20isize..20).prop_map(Step::Scroll),
        4 => any::<bool>().prop_map(|draw| Step::Update { draw }),
    ];
    prop::collection::vec(step, 1..24)
}

/// Read everything a renderer reads, so any panic or bad read shows.
fn read_all(state: &mut RenderState) -> usize {
    let _ = (state.size(), state.dirty(), state.cursor(), state.colors());
    let mut seen = 0;
    let mut rows = state.rows();
    while let Some(mut row) = rows.next() {
        let _ = (row.id(), row.y(), row.is_dirty(), row.wraps(), row.selection());
        let mut cells = row.cells();
        while let Some(cell) = cells.next() {
            seen += cell.text.len() + usize::from(cell.col) % 2;
            let _ = (cell.width, cell.style, cell.fg, cell.bg, cell.selected, cell.hyperlink);
        }
    }
    seen
}

proptest! {
    #![proptest_config(ProptestConfig::default())]

    /// After any output, resizes and scrolling, updated at any points, the
    /// render state shows the screen's text (the view back at the bottom),
    /// and reading every row and cell never panics.
    #[test]
    fn rendering_any_output_shows_the_screen(cols in 1u16..100, rows in 1u16..30, steps in steps()) {
        let mut screen = Screen::new(cols, rows).unwrap();
        let mut state = RenderState::new().unwrap();
        for step in &steps {
            match step {
                Step::Feed(bytes) => screen.feed(bytes),
                Step::Resize(c, r) => screen.resize(*c, *r).unwrap(),
                Step::Scroll(n) => screen.scroll_viewport(Scroll::Rows(*n)),
                Step::Update { draw } => {
                    state.update(&mut screen).unwrap();
                    read_all(&mut state);
                    if *draw {
                        state.frame_done();
                    }
                }
            }
        }
        screen.scroll_viewport(Scroll::Bottom);
        state.update(&mut screen).unwrap();
        read_all(&mut state);
        let shown = steps.iter().map(|s| match s {
            Step::Feed(b) => String::from_utf8_lossy(b).into_owned(),
            other => format!("{other:?}"),
        }).collect::<Vec<_>>();
        prop_assert_eq!(state.text(), screen.rows(), "after {:?}", shown);
        prop_assert_eq!(state.size(), screen.size());
    }

    /// Rows a render state doesn't mark dirty really are unchanged: a
    /// renderer that redraws only dirty rows shows the same as one that
    /// redraws everything.
    #[test]
    fn rows_not_marked_dirty_are_unchanged(cols in 1u16..60, rows in 1u16..20, chunks in prop::collection::vec(output(), 1..8)) {
        let mut screen = Screen::new(cols, rows).unwrap();
        let mut state = RenderState::new().unwrap();
        let mut drawn: Vec<String> = Vec::new();
        for chunk in &chunks {
            screen.feed(chunk);
            state.update(&mut screen).unwrap();
            let mut fresh = Vec::new();
            {
                let mut it = state.rows();
                while let Some(mut row) = it.next() {
                    let y = usize::from(row.y());
                    let dirty = row.is_dirty();
                    let text = row.text();
                    if !dirty && y < drawn.len() {
                        prop_assert_eq!(&drawn[y], &text, "row {} changed without a mark", y);
                    }
                    fresh.push(text);
                }
            }
            drawn = fresh;
            state.frame_done();
        }
    }

    /// With render holds on, any output (holds that begin, end or never
    /// end) never panics, and once the app ends a hold the render state
    /// shows the screen.
    #[test]
    fn render_holds_never_panic(chunks in prop::collection::vec(output(), 1..8)) {
        let mut screen = Screen::new(40, 10).unwrap();
        screen.set_render_holds(true).unwrap();
        let mut state = RenderState::new().unwrap();
        for chunk in &chunks {
            screen.feed(chunk);
            state.update(&mut screen).unwrap();
            read_all(&mut state);
            state.frame_done();
        }
        screen.end_render_hold();
        screen.scroll_viewport(Scroll::Bottom);
        state.update(&mut screen).unwrap();
        prop_assert_eq!(state.text(), screen.rows());
    }

    /// Selecting anywhere, after any output, never panics.
    #[test]
    fn selecting_anywhere_never_panics(
        out in output(),
        a in (0u16..60, 0u16..20),
        b in (0u16..60, 0u16..20),
        rectangle in any::<bool>(),
    ) {
        let mut screen = Screen::new(40, 10).unwrap();
        screen.feed(&out);
        let _ = screen.select(a, b, rectangle);
        let _ = screen.selection_text();
        let _ = screen.select_word(a);
        let _ = screen.select_line(b);
        let _ = screen.hyperlink_at(a.0, a.1);
        let _ = screen.select_all();
        let mut state = RenderState::new().unwrap();
        state.update(&mut screen).unwrap();
        read_all(&mut state);
        screen.clear_selection();
        prop_assert_eq!(screen.selection_text(), None);
    }
}

const KEYS: &[Key] = &[
    Key::Unidentified,
    Key::A,
    Key::C,
    Key::Z,
    Key::Digit1,
    Key::BracketLeft,
    Key::Space,
    Key::Enter,
    Key::Tab,
    Key::Backspace,
    Key::Escape,
    Key::ArrowUp,
    Key::Home,
    Key::PageDown,
    Key::Delete,
    Key::F1,
    Key::F5,
    Key::F12,
    Key::F25,
    Key::Numpad1,
    Key::NumpadEnter,
    Key::NumpadAdd,
    Key::NumpadDecimal,
    Key::ShiftLeft,
    Key::AltRight,
    Key::MetaLeft,
    Key::CapsLock,
    Key::Paste,
    Key::IntlRo,
];

fn mods() -> impl Strategy<Value = Mods> {
    let side = prop::option::of(prop_oneof![Just(Side::Left), Just(Side::Right)]);
    (side.clone(), side.clone(), side.clone(), side, any::<bool>(), any::<bool>()).prop_map(
        |(shift, ctrl, alt, super_, caps_lock, num_lock)| Mods { shift, ctrl, alt, super_, caps_lock, num_lock },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::default())]

    /// Any key event, with any text, in any modes a program can set,
    /// encodes without panicking.
    #[test]
    fn any_key_event_encodes(
        setup in output(),
        key in prop::sample::select(KEYS),
        action in prop_oneof![Just(KeyAction::Press), Just(KeyAction::Repeat), Just(KeyAction::Release)],
        mods in mods(),
        consumed in mods(),
        text in prop_oneof![Just(String::new()), any::<String>(), "[a-zA-Z0-9]{1,2}"],
        unshifted in any::<Option<char>>(),
        composing in any::<bool>(),
        kitty in prop::option::of(0u8..32),
    ) {
        let mut screen = Screen::new(20, 5).unwrap();
        screen.feed(&setup);
        if let Some(flags) = kitty {
            screen.feed(format!("\x1b[={flags};1u").as_bytes());
        }
        let mut keys = KeyEncoder::new().unwrap();
        keys.set_modes_from(&screen);
        let event = KeyEvent { action, key, mods, consumed, text: &text, unshifted, composing };
        let bytes = keys.encode(&event).unwrap();
        // While composing only a modifier key alone is ever reported.
        let modifier = matches!(key, Key::ShiftLeft | Key::AltRight | Key::MetaLeft | Key::CapsLock);
        if composing && !modifier {
            prop_assert!(bytes.is_empty(), "nothing is sent while composing: {:?}", bytes);
        }
    }

    /// Any mouse event, at any position and size, encodes without
    /// panicking.
    #[test]
    fn any_mouse_event_encodes(
        setup in output(),
        modes in prop::sample::select(vec![&b""[..], b"\x1b[?1000h", b"\x1b[?1002h\x1b[?1006h", b"\x1b[?1003h\x1b[?1015h", b"\x1b[?1000h\x1b[?1016h", b"\x1b[?9h\x1b[?1005h"]),
        action in prop_oneof![Just(MouseAction::Press), Just(MouseAction::Release), Just(MouseAction::Motion)],
        button in prop::option::of(prop::sample::select(vec![MouseButton::Left, MouseButton::Middle, MouseButton::Right, MouseButton::Four, MouseButton::Seven, MouseButton::Eleven])),
        mods in mods(),
        x in any::<f32>(),
        y in any::<f32>(),
        geometry in (0u32..4000, 0u32..4000, 0u32..40, 0u32..40, 0u32..20),
    ) {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.feed(&setup);
        screen.feed(modes);
        let mut mouse = MouseEncoder::new().unwrap();
        mouse.set_modes_from(&screen);
        let (width, height, cell_width, cell_height, pad) = geometry;
        mouse.set_geometry(MouseGeometry { width, height, cell_width, cell_height, padding_top: pad, padding_left: pad, ..Default::default() });
        mouse.set_any_button_pressed(button.is_some());
        mouse.encode(&MouseEvent { action, button, mods, x, y }).unwrap();
    }

    /// Any paste encodes, never carrying an ESC of its own inside the
    /// brackets.
    #[test]
    fn any_paste_encodes(text in any::<String>(), bracketed in any::<bool>()) {
        let bytes = yori_vt::encode_paste(&text, bracketed);
        let inner = if bracketed {
            prop_assert!(bytes.starts_with(b"\x1b[200~") && bytes.ends_with(b"\x1b[201~"));
            &bytes[6..bytes.len() - 6]
        } else {
            &bytes[..]
        };
        prop_assert!(!inner.contains(&0x1b), "{:?}", inner);
    }
}
