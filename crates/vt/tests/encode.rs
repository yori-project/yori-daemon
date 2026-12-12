//! The encoders: what each common key, mouse event,
//! paste and focus change sends, in each mode a program can set. The modes
//! come from a screen fed the program's own escape sequences, as the app
//! sets them from a pane's screen.

use yori_vt::{
    Key, KeyAction, KeyEncoder, KeyEvent, KeyModes, Mods, MouseAction, MouseButton, MouseEncoder, MouseEvent,
    MouseGeometry, Screen, Side, encode_focus, encode_paste, paste_is_safe,
};

/// An encoder in the modes a program set by writing `setup`.
fn keys_after(setup: &[u8]) -> KeyEncoder {
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(setup);
    let mut keys = KeyEncoder::new().unwrap();
    keys.set_modes_from(&screen);
    keys
}

/// A key that types `text`, on a US layout (its unshifted character is
/// the lowercase one).
fn typing(key: Key, text: &'static str, mods: Mods) -> KeyEvent<'static> {
    let unshifted = text.chars().next().filter(char::is_ascii_graphic).map(|c| c.to_ascii_lowercase());
    KeyEvent { mods, text, unshifted, ..KeyEvent::press(key) }
}

fn with(key: Key, mods: Mods) -> KeyEvent<'static> {
    KeyEvent { mods, ..KeyEvent::press(key) }
}

/// Each `(event, bytes)` encodes as given.
#[track_caller]
fn table(keys: &mut KeyEncoder, cases: &[(KeyEvent, &[u8])]) {
    for (event, want) in cases {
        let got = keys.encode(event).unwrap();
        assert_eq!(got.escape_ascii().to_string(), want.escape_ascii().to_string(), "{event:?}");
    }
}

#[test]
fn arrows_and_editing_keys_in_normal_and_application_cursor_mode() {
    let normal: &[(KeyEvent, &[u8])] = &[
        (KeyEvent::press(Key::ArrowUp), b"\x1b[A"),
        (KeyEvent::press(Key::ArrowDown), b"\x1b[B"),
        (KeyEvent::press(Key::ArrowRight), b"\x1b[C"),
        (KeyEvent::press(Key::ArrowLeft), b"\x1b[D"),
        (KeyEvent::press(Key::Home), b"\x1b[H"),
        (KeyEvent::press(Key::End), b"\x1b[F"),
        (KeyEvent::press(Key::Insert), b"\x1b[2~"),
        (KeyEvent::press(Key::Delete), b"\x1b[3~"),
        (KeyEvent::press(Key::PageUp), b"\x1b[5~"),
        (KeyEvent::press(Key::PageDown), b"\x1b[6~"),
        (with(Key::ArrowUp, Mods::SHIFT), b"\x1b[1;2A"),
        (with(Key::ArrowRight, Mods::CTRL), b"\x1b[1;5C"),
        #[cfg(not(target_os = "macos"))]
        (with(Key::ArrowLeft, Mods::ALT), b"\x1b[1;3D"),
        #[cfg(target_os = "macos")]
        (with(Key::ArrowLeft, Mods::ALT), b"\x1bb"),
        #[cfg(target_os = "macos")]
        (with(Key::ArrowRight, Mods::ALT), b"\x1bf"),
        #[cfg(target_os = "macos")]
        (with(Key::Delete, Mods::ALT), b"\x1bd"),
    ];
    table(&mut keys_after(b""), normal);

    let application: &[(KeyEvent, &[u8])] = &[
        (KeyEvent::press(Key::ArrowUp), b"\x1bOA"),
        (KeyEvent::press(Key::ArrowDown), b"\x1bOB"),
        (KeyEvent::press(Key::ArrowRight), b"\x1bOC"),
        (KeyEvent::press(Key::ArrowLeft), b"\x1bOD"),
        (KeyEvent::press(Key::Home), b"\x1bOH"),
        (KeyEvent::press(Key::End), b"\x1bOF"),
        // Modified arrows are the same in both modes.
        (with(Key::ArrowUp, Mods::SHIFT), b"\x1b[1;2A"),
    ];
    let mut keys = keys_after(b"\x1b[?1h");
    table(&mut keys, application);

    // The program turning it off again is followed.
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(b"\x1b[?1h\x1b[?1l");
    keys.set_modes_from(&screen);
    table(&mut keys, &[(KeyEvent::press(Key::ArrowUp), b"\x1b[A")]);
}

#[test]
fn the_keypad_in_normal_and_application_mode() {
    let num_lock = Mods { num_lock: true, ..Mods::NONE };
    // Normal mode: the keypad types.
    table(
        &mut keys_after(b""),
        &[
            (typing(Key::Numpad1, "1", num_lock), b"1"),
            (typing(Key::NumpadAdd, "+", num_lock), b"+"),
            (KeyEvent { mods: num_lock, ..KeyEvent::press(Key::NumpadEnter) }, b"\r"),
        ],
    );
    // Application keypad (DECKPAM), with mode 1035 off so Num Lock doesn't
    // turn it back into digits.
    let mut keys = keys_after(b"\x1b=\x1b[?1035l");
    table(
        &mut keys,
        &[
            (typing(Key::Numpad1, "1", num_lock), b"\x1bOq"),
            (typing(Key::Numpad5, "5", num_lock), b"\x1bOu"),
            (typing(Key::NumpadAdd, "+", num_lock), b"\x1bOk"),
            (typing(Key::NumpadSubtract, "-", num_lock), b"\x1bOm"),
            (typing(Key::NumpadMultiply, "*", num_lock), b"\x1bOj"),
            (typing(Key::NumpadDivide, "/", num_lock), b"\x1bOo"),
            (typing(Key::NumpadDecimal, ".", num_lock), b"\x1bOn"),
            (KeyEvent { mods: num_lock, ..KeyEvent::press(Key::NumpadEnter) }, b"\x1bOM"),
        ],
    );
    // A fresh screen has mode 1035 on: with Num Lock on, digits again.
    table(&mut keys_after(b"\x1b="), &[(typing(Key::Numpad1, "1", num_lock), b"1")]);
    // The same key on the main keyboard is never the keypad.
    table(&mut keys_after(b"\x1b=\x1b[?1035l"), &[(typing(Key::Digit1, "1", Mods::NONE), b"1")]);
}

#[test]
fn alt_and_ctrl_letters() {
    let mut keys = keys_after(b"");
    let right_alt = Mods { alt: Some(Side::Right), ..Mods::NONE };
    // Only Linux adds more (below).
    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut cases: Vec<(KeyEvent, &[u8])> = vec![
        (typing(Key::A, "a", Mods::NONE), b"a"),
        (typing(Key::A, "A", Mods::SHIFT), b"A"),
        (typing(Key::C, "c", Mods::CTRL), b"\x03"),
        (typing(Key::D, "d", Mods::CTRL), b"\x04"),
        (typing(Key::Z, "z", Mods::CTRL), b"\x1a"),
        (typing(Key::Backslash, "\\", Mods::CTRL), b"\x1c"),
        (typing(Key::BracketRight, "]", Mods::CTRL), b"\x1d"),
        (typing(Key::Space, " ", Mods::CTRL), b"\x00"),
        (typing(Key::A, "a", Mods::CTRL.and(Mods::ALT)), b"\x1b\x01"),
    ];
    // Off the Mac, Alt is always Alt: ESC, then the key.
    #[cfg(not(target_os = "macos"))]
    cases.extend_from_slice(&[
        (typing(Key::B, "b", Mods::ALT), b"\x1bb"),
        (typing(Key::F, "f", Mods::ALT), b"\x1bf"),
        (typing(Key::B, "B", Mods::ALT.and(Mods::SHIFT)), b"\x1bB"),
        (typing(Key::B, "b", right_alt), b"\x1bb"),
    ]);
    let _ = right_alt;
    table(&mut keys, &cases);
    // Without mode 1036 Alt sends no ESC.
    table(&mut keys_after(b"\x1b[?1036l"), &[(typing(Key::B, "b", Mods::ALT), b"b")]);
}

/// Option as Alt is the Mac's: off, Option+B types what
/// the layout gives; with `left`, only the left Option is Alt.
#[cfg(target_os = "macos")]
#[test]
fn option_as_alt_on_the_mac() {
    use yori_vt::OptionAsAlt;
    let left = Mods::ALT;
    let right = Mods { alt: Some(Side::Right), ..Mods::NONE };
    let option_b =
        |mods| KeyEvent { mods, consumed: Mods::ALT, text: "∫", unshifted: Some('b'), ..KeyEvent::press(Key::B) };
    let mut keys = keys_after(b"");
    table(&mut keys, &[(option_b(left), "∫".as_bytes()), (option_b(right), "∫".as_bytes())]);
    keys.set_option_as_alt(OptionAsAlt::Left);
    table(&mut keys, &[(option_b(left), b"\x1bb"), (option_b(right), "∫".as_bytes())]);
    keys.set_option_as_alt(OptionAsAlt::Both);
    table(&mut keys, &[(option_b(left), b"\x1bb"), (option_b(right), b"\x1bb")]);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_option_word_keys_follow_the_protocol_when_asked() {
    let cases: &[(KeyEvent, &[u8])] = &[
        (with(Key::ArrowLeft, Mods::ALT), b"\x1b[1;3D"),
        (with(Key::ArrowRight, Mods::ALT), b"\x1b[1;3C"),
        (with(Key::Delete, Mods::ALT), b"\x1b[3;3~"),
    ];
    table(&mut keys_after(b"\x1b[>1u"), cases);
    table(&mut keys_after(b"\x1b[>4;2m"), cases);
    table(&mut keys_after(b""), &[(with(Key::ArrowLeft, Mods::ALT.and(Mods::SHIFT)), b"\x1b[1;4D")]);
}

#[test]
fn enter_tab_backspace_and_escape() {
    table(
        &mut keys_after(b""),
        &[
            (KeyEvent::press(Key::Enter), b"\r"),
            (KeyEvent::press(Key::Tab), b"\t"),
            (with(Key::Tab, Mods::SHIFT), b"\x1b[Z"),
            (KeyEvent::press(Key::Backspace), b"\x7f"),
            (with(Key::Backspace, Mods::ALT), b"\x1b\x7f"),
            (KeyEvent::press(Key::Escape), b"\x1b"),
        ],
    );
    // DECBKM: Backspace sends BS.
    table(&mut keys_after(b"\x1b[?67h"), &[(KeyEvent::press(Key::Backspace), b"\x08")]);
}

#[test]
fn function_keys() {
    table(
        &mut keys_after(b""),
        &[
            (KeyEvent::press(Key::F1), b"\x1bOP"),
            (KeyEvent::press(Key::F2), b"\x1bOQ"),
            (KeyEvent::press(Key::F3), b"\x1bOR"),
            (KeyEvent::press(Key::F4), b"\x1bOS"),
            (KeyEvent::press(Key::F5), b"\x1b[15~"),
            (KeyEvent::press(Key::F6), b"\x1b[17~"),
            (KeyEvent::press(Key::F7), b"\x1b[18~"),
            (KeyEvent::press(Key::F8), b"\x1b[19~"),
            (KeyEvent::press(Key::F9), b"\x1b[20~"),
            (KeyEvent::press(Key::F10), b"\x1b[21~"),
            (KeyEvent::press(Key::F11), b"\x1b[23~"),
            (KeyEvent::press(Key::F12), b"\x1b[24~"),
            (with(Key::F1, Mods::SHIFT), b"\x1b[1;2P"),
            (with(Key::F5, Mods::CTRL), b"\x1b[15;5~"),
        ],
    );
}

/// The keys a classic terminal sends as control bytes, which
/// libghostty-vt alone would send as escape codes (traditional bytes unless the
/// program asks).
fn classic_keys() -> Vec<(&'static str, KeyEvent<'static>)> {
    let ctrl_shift = Mods::CTRL.and(Mods::SHIFT);
    vec![
        ("Ctrl+[", typing(Key::BracketLeft, "[", Mods::CTRL)),
        ("Ctrl+I", typing(Key::I, "i", Mods::CTRL)),
        ("Ctrl+M", typing(Key::M, "m", Mods::CTRL)),
        ("Ctrl+Shift+A", typing(Key::A, "A", ctrl_shift)),
        ("Ctrl+Shift+C", typing(Key::C, "C", ctrl_shift)),
        ("Ctrl+Shift+I", typing(Key::I, "I", ctrl_shift)),
        ("Ctrl+Shift+Z", typing(Key::Z, "Z", ctrl_shift)),
        (
            "Ctrl+Shift+2 (@)",
            KeyEvent { mods: ctrl_shift, text: "@", unshifted: Some('2'), ..KeyEvent::press(Key::Digit2) },
        ),
        ("Ctrl+Enter", with(Key::Enter, Mods::CTRL)),
        ("Shift+Enter", with(Key::Enter, Mods::SHIFT)),
        ("Ctrl+Tab", with(Key::Tab, Mods::CTRL)),
    ]
}

/// What each of [`classic_keys`] sends outside the protocol.
const CLASSIC_BYTES: &[&[u8]] =
    &[b"\x1b", b"\t", b"\r", b"\x01", b"\x03", b"\t", b"\x1a", b"\x00", b"\r", b"\r", b"\t"];

#[test]
fn outside_the_protocol_the_classic_keys_send_their_traditional_bytes() {
    let mut keys = keys_after(b"");
    for ((name, event), want) in classic_keys().iter().zip(CLASSIC_BYTES) {
        assert_eq!(keys.encode(event).unwrap(), *want, "{name}");
        let repeat = KeyEvent { action: KeyAction::Repeat, ..*event };
        assert_eq!(keys.encode(&repeat).unwrap(), *want, "{name}, repeated");
    }
    // A Cyrillic layout's Ctrl+Shift+С is the C key's control byte.
    let cyrillic =
        KeyEvent { mods: Mods::CTRL.and(Mods::SHIFT), text: "С", unshifted: Some('с'), ..KeyEvent::press(Key::C) };
    assert_eq!(keys.encode(&cyrillic).unwrap(), b"\x03");
    // And the program turning the protocol off again brings them back.
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(b"\x1b[>1u\x1b[<u");
    keys.set_modes_from(&screen);
    assert_eq!(keys.encode(&typing(Key::BracketLeft, "[", Mods::CTRL)).unwrap(), b"\x1b");
}

#[test]
fn when_a_program_asks_the_classic_keys_send_its_codes() {
    // The progressive protocol (disambiguate): libghostty-vt's codes.
    let mut keys = keys_after(b"\x1b[>1u");
    let protocol: &[&[u8]] =
        &[b"\x1b[91;5u", b"\x1b[105;5u", b"\x1b[109;5u", b"\x1b[97;6u", b"\x1b[99;6u", b"\x1b[105;6u", b"\x1b[122;6u"];
    for ((name, event), want) in classic_keys().iter().zip(protocol) {
        assert_eq!(keys.encode(event).unwrap().escape_ascii().to_string(), want.escape_ascii().to_string(), "{name}");
    }
    for (name, event) in classic_keys() {
        assert!(keys.encode(&event).unwrap().starts_with(b"\x1b["), "{name} is an escape code");
    }
    // modifyOtherKeys 2: its codes too.
    let mut keys = keys_after(b"\x1b[>4;2m");
    assert_eq!(keys.encode(&typing(Key::BracketLeft, "[", Mods::CTRL)).unwrap(), b"\x1b[27;5;91~");
    assert_eq!(keys.encode(&typing(Key::A, "A", Mods::CTRL.and(Mods::SHIFT))).unwrap(), b"\x1b[27;6;65~");
    // By hand, the same.
    let mut keys = KeyEncoder::new().unwrap();
    keys.set_modes(KeyModes { modify_other_keys_2: true, ..KeyModes::default() });
    assert_eq!(keys.encode(&typing(Key::I, "i", Mods::CTRL)).unwrap(), b"\x1b[27;5;105~");
}

#[test]
fn other_keys_keep_libghostty_vts_encoding() {
    let mut keys = keys_after(b"");
    table(
        &mut keys,
        &[
            // Not in the list: Ctrl+Shift+Tab, a Ctrl+Shift non-letter,
            // and anything with Alt as well.
            (with(Key::Tab, Mods::CTRL.and(Mods::SHIFT)), b"\x1b[27;6;9~"),
            (typing(Key::Minus, "_", Mods::CTRL.and(Mods::SHIFT)), b"\x1f"),
            (typing(Key::A, "A", Mods::CTRL.and(Mods::SHIFT).and(Mods::ALT)), b"\x1b[97;8u"),
            (typing(Key::A, "a", Mods::CTRL), b"\x01"),
            (with(Key::Enter, Mods::ALT), b"\x1b\r"),
            (KeyEvent::press(Key::Enter), b"\r"),
            (KeyEvent { action: KeyAction::Release, ..with(Key::Enter, Mods::CTRL) }, b""),
            (KeyEvent { composing: true, ..typing(Key::I, "i", Mods::CTRL) }, b""),
        ],
    );
}

#[test]
fn the_progressive_keyboard_protocol_follows_the_programs_flags() {
    // Flag 1, disambiguate: Escape and Ctrl+letters become escape codes,
    // plain text stays text.
    let mut keys = keys_after(b"\x1b[>1u");
    table(
        &mut keys,
        &[
            (KeyEvent::press(Key::Escape), b"\x1b[27u"),
            (typing(Key::C, "c", Mods::CTRL), b"\x1b[99;5u"),
            (typing(Key::B, "b", Mods::ALT), b"\x1b[98;3u"),
            (typing(Key::A, "a", Mods::NONE), b"a"),
            (KeyEvent::press(Key::Enter), b"\r"),
            (KeyEvent::press(Key::ArrowUp), b"\x1b[A"),
        ],
    );
    // Flags 1|2|8: releases are reported and every key is an escape code.
    let mut keys = keys_after(b"\x1b[>11u");
    table(
        &mut keys,
        &[
            (typing(Key::A, "a", Mods::NONE), b"\x1b[97u"),
            (KeyEvent { action: KeyAction::Release, ..typing(Key::A, "a", Mods::NONE) }, b"\x1b[97;1:3u"),
            (KeyEvent { action: KeyAction::Repeat, ..typing(Key::A, "a", Mods::NONE) }, b"\x1b[97;1:2u"),
            (KeyEvent::press(Key::Enter), b"\x1b[13u"),
        ],
    );
    // Popping the flags goes back to legacy keys.
    table(&mut keys_after(b"\x1b[>1u\x1b[<u"), &[(KeyEvent::press(Key::Escape), b"\x1b")]);
    // Without the protocol a release sends nothing.
    table(&mut keys_after(b""), &[(KeyEvent { action: KeyAction::Release, ..KeyEvent::press(Key::A) }, b"")]);
}

#[test]
fn modifiers_alone_and_composition_send_nothing() {
    let mut keys = keys_after(b"");
    table(
        &mut keys,
        &[
            (with(Key::ShiftLeft, Mods::SHIFT), b""),
            (with(Key::ControlRight, Mods { ctrl: Some(Side::Right), ..Mods::NONE }), b""),
            (KeyEvent { composing: true, ..typing(Key::E, "e", Mods::NONE) }, b""),
        ],
    );
}

#[test]
fn text_a_layout_types_is_sent_as_is() {
    let mut keys = keys_after(b"");
    // A UK layout's Shift+3; AltGr+Q on a German one (on Linux AltGr is
    // its own level, reported as no modifier); a dead key's result.
    let pound = KeyEvent {
        mods: Mods::SHIFT,
        consumed: Mods::SHIFT,
        text: "£",
        unshifted: Some('3'),
        ..KeyEvent::press(Key::Digit3)
    };
    let at = KeyEvent { text: "@", unshifted: Some('q'), ..KeyEvent::press(Key::Q) };
    let e_acute = KeyEvent { text: "é", unshifted: Some('e'), ..KeyEvent::press(Key::E) };
    table(&mut keys, &[(pound, "£".as_bytes()), (at, b"@"), (e_acute, "é".as_bytes())]);
}

fn mouse_after(setup: &[u8]) -> MouseEncoder {
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(setup);
    let mut mouse = MouseEncoder::new().unwrap();
    mouse.set_modes_from(&screen);
    // Cells of 10 × 20 pixels, an 80 × 24 pane, no padding.
    mouse.set_geometry(MouseGeometry {
        width: 800,
        height: 480,
        cell_width: 10,
        cell_height: 20,
        ..Default::default()
    });
    mouse
}

/// A mouse event over the middle of cell `(col, row)`.
fn at(action: MouseAction, button: Option<MouseButton>, col: u16, row: u16) -> MouseEvent {
    MouseEvent { action, button, x: f32::from(col) * 10.0 + 5.0, y: f32::from(row) * 20.0 + 10.0, ..Default::default() }
}

#[test]
fn mouse_reports_follow_the_programs_modes() {
    let press = at(MouseAction::Press, Some(MouseButton::Left), 4, 2);
    let release = at(MouseAction::Release, Some(MouseButton::Left), 4, 2);
    // No tracking: nothing.
    assert_eq!(mouse_after(b"").encode(&press).unwrap(), b"");
    // Normal tracking, SGR format: 1-based column and row.
    let mut mouse = mouse_after(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(mouse.encode(&press).unwrap(), b"\x1b[<0;5;3M");
    assert_eq!(mouse.encode(&release).unwrap(), b"\x1b[<0;5;3m");
    let right = at(MouseAction::Press, Some(MouseButton::Right), 0, 0);
    assert_eq!(mouse.encode(&right).unwrap(), b"\x1b[<2;1;1M");
    let wheel = at(MouseAction::Press, Some(MouseButton::WHEEL_UP), 0, 0);
    assert_eq!(mouse.encode(&wheel).unwrap(), b"\x1b[<64;1;1M");
    let ctrl = MouseEvent { mods: Mods::CTRL, ..press };
    assert_eq!(mouse.encode(&ctrl).unwrap(), b"\x1b[<16;5;3M");
    // Normal tracking doesn't report motion.
    assert_eq!(mouse.encode(&at(MouseAction::Motion, None, 6, 2)).unwrap(), b"");
    // Any-event tracking does, once per cell.
    let mut mouse = mouse_after(b"\x1b[?1003h\x1b[?1006h");
    assert_eq!(mouse.encode(&at(MouseAction::Motion, None, 6, 2)).unwrap(), b"\x1b[<35;7;3M");
    // The X10 format: bytes of 32 plus the button and the 1-based position.
    let mut mouse = mouse_after(b"\x1b[?1000h");
    assert_eq!(mouse.encode(&press).unwrap(), [0x1b, b'[', b'M', 32, 32 + 5, 32 + 3]);
    assert_eq!(mouse.encode(&release).unwrap(), [0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 3]);
}

#[test]
fn a_bad_mouse_position_or_geometry_is_harmless() {
    let mut mouse = mouse_after(b"\x1b[?1003h\x1b[?1006h");
    mouse.set_geometry(MouseGeometry::default());
    for (x, y) in [(f32::NAN, 0.0), (f32::INFINITY, f32::NEG_INFINITY), (-50.0, -50.0), (1e30, 1e30)] {
        let event = MouseEvent { action: MouseAction::Motion, x, y, ..Default::default() };
        mouse.encode(&event).unwrap();
    }
}

#[test]
fn a_paste_is_bracketed_when_the_program_asks() {
    let mut screen = Screen::new(80, 24).unwrap();
    assert_eq!(screen.encode_paste("ls\nrm"), b"ls\rrm");
    // Windows line ends: one CR each, not two. Bracketed, kept as they are.
    assert_eq!(screen.encode_paste("a\r\nb\r\n"), b"a\rb\r");
    assert_eq!(encode_paste("a\r\nb", true), b"\x1b[200~a\r\nb\x1b[201~");
    screen.feed(b"\x1b[?2004h");
    assert_eq!(screen.encode_paste("ls\nrm"), b"\x1b[200~ls\nrm\x1b[201~");
    // Unsafe control bytes are replaced, so a paste can't end the bracket.
    assert_eq!(screen.encode_paste("a\x1b[201~b"), b"\x1b[200~a [201~b\x1b[201~");
    screen.feed(b"\x1b[?2004l");
    assert_eq!(screen.encode_paste("x"), b"x");
    assert_eq!(encode_paste("", true), b"\x1b[200~\x1b[201~");
    assert!(paste_is_safe("echo hi"));
    assert!(!paste_is_safe("echo hi\n"));
    assert!(!paste_is_safe("x\x1b[201~"));
    // A long paste needs a bigger buffer than the first.
    let long = "y".repeat(100_000);
    assert_eq!(encode_paste(&long, false).len(), long.len());
}

#[test]
fn focus_reports_only_when_the_program_asks() {
    let mut screen = Screen::new(80, 24).unwrap();
    assert_eq!(screen.focus_report(true), None);
    screen.feed(b"\x1b[?1004h");
    assert_eq!(screen.focus_report(true).as_deref(), Some(&b"\x1b[I"[..]));
    assert_eq!(screen.focus_report(false).as_deref(), Some(&b"\x1b[O"[..]));
    assert_eq!(encode_focus(true), b"\x1b[I");
}

#[test]
fn the_screen_says_whether_the_program_wants_the_mouse() {
    let mut screen = Screen::new(80, 24).unwrap();
    assert!(!screen.mouse_tracking());
    screen.feed(b"\x1b[?1002h");
    assert!(screen.mouse_tracking());
    screen.feed(b"\x1b[?1002l");
    assert!(!screen.mouse_tracking());
}

/// Alternate scroll (mode 1007): on the alternate screen the wheel is
/// cursor keys, in the program's cursor-key mode and bounded, unless the
/// program turned the mode off or asked for mouse reports; on the primary
/// screen it's never the program's.
#[test]
fn the_wheel_is_cursor_keys_on_the_alternate_screen() {
    let mut screen = Screen::new(80, 24).unwrap();
    assert_eq!(screen.alternate_scroll(3, 10), None, "the primary screen scrolls the view");
    screen.feed(b"\x1b[?1049h");
    assert_eq!(screen.alternate_scroll(3, 10).as_deref(), Some(&b"\x1b[B\x1b[B\x1b[B"[..]), "on by default");
    assert_eq!(screen.alternate_scroll(-2, 10).as_deref(), Some(&b"\x1b[A\x1b[A"[..]));
    assert_eq!(screen.alternate_scroll(-500, 4).as_deref(), Some(&b"\x1b[A\x1b[A\x1b[A\x1b[A"[..]), "at most 4");
    assert_eq!(screen.alternate_scroll(0, 10).as_deref(), Some(&b""[..]));
    screen.feed(b"\x1b[?1h");
    assert_eq!(screen.alternate_scroll(1, 10).as_deref(), Some(&b"\x1bOB"[..]), "application cursor keys");
    assert_eq!(screen.alternate_scroll(-1, 10).as_deref(), Some(&b"\x1bOA"[..]));
    screen.feed(b"\x1b[?1000h");
    assert_eq!(screen.alternate_scroll(1, 10), None, "the program has the mouse: the wheel is reports");
    screen.feed(b"\x1b[?1000l\x1b[?1007l");
    assert_eq!(screen.alternate_scroll(1, 10), None, "the program turned alternate scroll off");
    screen.feed(b"\x1b[?1007h");
    assert!(screen.alternate_scroll(1, 10).is_some());
    screen.feed(b"\x1b[?1049l");
    assert_eq!(screen.alternate_scroll(1, 10), None, "back on the primary screen");
}

/// A program that turned alternate scroll off keeps it off on a screen
/// rebuilt from its redraw (the app's pane after attaching).
#[test]
fn alternate_scroll_off_survives_a_redraw() {
    let mut screen = Screen::new(80, 24).unwrap();
    screen.feed(b"\x1b[?1049h\x1b[?1007lless");
    let mut rebuilt = Screen::new(80, 24).unwrap();
    rebuilt.feed(&screen.redraw());
    assert!(rebuilt.alternate_screen());
    assert_eq!(rebuilt.alternate_scroll(1, 10), None);
}

/// Ctrl with a key that typed a non-ASCII character, outside the
/// protocol: the character as typed, never an
/// escape code or the control byte of the key's US place; on a letter key
/// (a Russian layout's С) the letter's control byte, as every terminal.
/// Inside the protocol, its codes.
#[test]
fn ctrl_with_a_non_ascii_character_sends_it_as_typed() {
    let ctrl = |key: Key, text: &'static str| KeyEvent {
        mods: Mods::CTRL,
        text,
        unshifted: text.chars().next(),
        ..KeyEvent::press(key)
    };
    let ctrl_alt_a_umlaut = KeyEvent { mods: Mods::CTRL.and(Mods::ALT), ..ctrl(Key::Quote, "ä") };
    table(
        &mut keys_after(b""),
        &[
            (ctrl(Key::Quote, "ä"), "ä".as_bytes()),
            (ctrl(Key::BracketLeft, "ü"), "ü".as_bytes()),
            (ctrl(Key::Semicolon, "ö"), "ö".as_bytes()),
            (ctrl(Key::Digit2, "é"), "é".as_bytes()),
            (ctrl(Key::C, "с"), b"\x03"),
            (ctrl(Key::C, "c"), b"\x03"),
            (KeyEvent { action: KeyAction::Release, ..ctrl(Key::Quote, "ä") }, b""),
            // With Alt too, the library's encoding stands.
            (ctrl_alt_a_umlaut, b"\x1b[228;7u"),
        ],
    );
    table(
        &mut keys_after(b"\x1b[>1u"),
        &[(ctrl(Key::Quote, "ä"), b"\x1b[228;5u"), (ctrl(Key::C, "с"), b"\x1b[1089;5u")],
    );
}

/// The lock keys are the progressive protocol's lock bits (64 Caps Lock,
/// 128 Num Lock), as its specification says: on every key that isn't
/// text from flag 1 on (Up, Escape, F1), and on text keys too once the
/// program asks for every key as an escape code (flag 8); legacy keys
/// never carry them.
#[test]
fn the_lock_keys_are_the_protocols_lock_bits() {
    let caps = Mods { caps_lock: true, ..Mods::NONE };
    let num = Mods { num_lock: true, ..Mods::NONE };
    let a_caps = KeyEvent { mods: caps, text: "A", unshifted: Some('a'), ..KeyEvent::press(Key::A) };
    let ctrl_c_caps =
        KeyEvent { mods: Mods::CTRL.and(caps), text: "c", unshifted: Some('c'), ..KeyEvent::press(Key::C) };
    let up_num = KeyEvent { mods: num, ..KeyEvent::press(Key::ArrowUp) };
    let kp1_num = KeyEvent { mods: num, text: "1", unshifted: Some('1'), ..KeyEvent::press(Key::Numpad1) };
    table(&mut keys_after(b""), &[(a_caps, b"A"), (ctrl_c_caps, b"\x03"), (up_num, b"\x1b[A"), (kp1_num, b"1")]);
    table(
        &mut keys_after(b"\x1b[>1u"),
        &[
            (a_caps, b"A"),
            (ctrl_c_caps, b"\x1b[99;69u"),
            (up_num, b"\x1b[1;129A"),
            (KeyEvent { mods: num, ..KeyEvent::press(Key::Escape) }, b"\x1b[27;129u"),
            (KeyEvent { mods: num, ..KeyEvent::press(Key::F1) }, b"\x1b[1;129P"),
            (KeyEvent { mods: num, text: "a", unshifted: Some('a'), ..KeyEvent::press(Key::A) }, b"a"),
        ],
    );
    table(
        &mut keys_after(b"\x1b[>9u"),
        &[
            (a_caps, b"\x1b[97;65u"),
            (KeyEvent { mods: num, text: "a", unshifted: Some('a'), ..KeyEvent::press(Key::A) }, b"\x1b[97;129u"),
            (kp1_num, b"\x1b[57400;129u"),
            (KeyEvent::press(Key::NumpadEnd), b"\x1b[57424u"),
        ],
    );
}

/// The keypad: with Num Lock on its keys type
/// their digits, in application keypad mode (DECKPAM) too, as mode 1035
/// (on by default) says; with Num Lock off the window system reports its
/// other keys, which send End, the arrows and the rest. A program that
/// turns 1035 off gets application keypad sequences for the digits and
/// signs (`ESC O q`, `ESC O k`); the keypad's other keys (Num Lock off)
/// still send what End, the arrows and the rest send, in the cursor-key
/// mode the program set (`ESC O F` under DECCKM).
#[test]
fn the_keypad_types_digits_while_num_lock_is_on() {
    let num = Mods { num_lock: true, ..Mods::NONE };
    let digit = |key: Key, text: &'static str| KeyEvent {
        mods: num,
        text,
        unshifted: text.chars().next(),
        ..KeyEvent::press(key)
    };
    for setup in [&b""[..], b"\x1b=", b"\x1b[?66h"] {
        table(
            &mut keys_after(setup),
            &[
                (digit(Key::Numpad1, "1"), b"1"),
                (digit(Key::Numpad5, "5"), b"5"),
                (digit(Key::NumpadDecimal, "."), b"."),
                (digit(Key::NumpadAdd, "+"), b"+"),
                (KeyEvent::press(Key::NumpadEnd), b"\x1b[F"),
                (KeyEvent::press(Key::NumpadUp), b"\x1b[A"),
                (KeyEvent::press(Key::NumpadBegin), b"\x1b[E"),
                (KeyEvent::press(Key::NumpadDelete), b"\x1b[3~"),
            ],
        );
    }
    table(
        &mut keys_after(b"\x1b=\x1b[?1035l"),
        &[
            (digit(Key::Numpad1, "1"), b"\x1bOq"),
            (digit(Key::NumpadAdd, "+"), b"\x1bOk"),
            (KeyEvent::press(Key::NumpadEnd), b"\x1b[F"),
            (KeyEvent::press(Key::NumpadUp), b"\x1b[A"),
            (KeyEvent::press(Key::NumpadDelete), b"\x1b[3~"),
        ],
    );
    table(
        &mut keys_after(b"\x1b=\x1b[?1035l\x1b[?1h"),
        &[(KeyEvent::press(Key::NumpadEnd), b"\x1bOF"), (KeyEvent::press(Key::NumpadUp), b"\x1bOA")],
    );
}

#[test]
fn modes_set_by_hand() {
    let mut keys = KeyEncoder::new().unwrap();
    keys.set_modes(KeyModes { cursor_keys_application: true, ..KeyModes::default() });
    table(&mut keys, &[(KeyEvent::press(Key::ArrowUp), b"\x1bOA")]);
    keys.set_modes(KeyModes { progressive_flags: 1, ..KeyModes::default() });
    table(&mut keys, &[(KeyEvent::press(Key::Escape), b"\x1b[27u"), (KeyEvent::press(Key::ArrowUp), b"\x1b[A")]);
}
