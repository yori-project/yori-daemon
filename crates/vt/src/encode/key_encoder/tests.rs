use super::*;

#[test]
fn control_and_function_key_characters_are_not_given_as_text() {
    assert_eq!(usable_text("a"), Some("a"));
    assert_eq!(usable_text("é"), Some("é"));
    assert_eq!(usable_text(""), None);
    assert_eq!(usable_text("\u{3}"), None);
    assert_eq!(usable_text("\u{7f}"), None);
    assert_eq!(usable_text("\u{f700}"), None);
    assert_eq!(usable_text("\u{85}"), Some("\u{85}"));
}

#[test]
fn macos_option_word_keys_map_to_esc_word_sequences() {
    let opt = |key| KeyEvent { mods: Mods::ALT, ..KeyEvent::press(key) };
    let right = Mods { alt: Some(Side::Right), ..Mods::NONE };
    assert_eq!(macos_option_word_sequence(&opt(Key::ArrowLeft)), Some(&b"\x1bb"[..]));
    assert_eq!(
        macos_option_word_sequence(&KeyEvent { action: KeyAction::Repeat, ..opt(Key::ArrowLeft) }),
        Some(&b"\x1bb"[..])
    );
    assert_eq!(
        macos_option_word_sequence(&KeyEvent { mods: right, ..KeyEvent::press(Key::ArrowRight) }),
        Some(&b"\x1bf"[..])
    );
    assert_eq!(macos_option_word_sequence(&opt(Key::Delete)), Some(&b"\x1bd"[..]));
    for ignored in [
        KeyEvent::press(Key::ArrowLeft),
        opt(Key::ArrowUp),
        opt(Key::Backspace),
        KeyEvent { mods: Mods::ALT.and(Mods::SHIFT), ..KeyEvent::press(Key::ArrowLeft) },
        KeyEvent { mods: Mods::ALT.and(Mods::CTRL), ..KeyEvent::press(Key::ArrowLeft) },
        KeyEvent { mods: Mods::ALT.and(Mods::SUPER), ..KeyEvent::press(Key::ArrowLeft) },
        KeyEvent { action: KeyAction::Release, ..opt(Key::ArrowLeft) },
        KeyEvent { composing: true, ..opt(Key::ArrowLeft) },
    ] {
        assert_eq!(macos_option_word_sequence(&ignored), None, "{ignored:?}");
    }
}
