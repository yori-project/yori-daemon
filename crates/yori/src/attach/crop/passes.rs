//! What of the program's output still reaches a cropped window: the
//! person's look, the modes that change what their keys and mouse send, the
//! bell and clipboard writes; nothing about drawing, none of the program's
//! queries, never a clipboard read.

use super::super::scan::{Ender, Token};
use std::borrow::Cow;

/// DEC private modes that change what the person's keys and mouse send,
/// or are their look (blinking, alternate scroll): a cropped window still
/// gets them. Not the cursor's visibility: the cropped drawing sets it.
const INPUT_MODES: &[u16] =
    &[1, 8, 9, 12, 66, 67, 1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1015, 1016, 1035, 1036, 1039, 2004];

/// What of `t`, part of the program's output, still reaches a cropped
/// window: `None` for everything about drawing (the window is drawn from
/// the copy instead).
pub fn passes(t: &Token) -> Option<Cow<'_, [u8]>> {
    match t {
        Token::Control(0x07) => Some(Cow::Borrowed(t.raw())),
        Token::Control(_) | Token::Text(_) => None,
        // Keypad modes.
        Token::Esc { intermediates, last: b'=' | b'>', .. } if intermediates.is_empty() => {
            Some(Cow::Borrowed(t.raw()))
        }
        // RIS would take the window off its alternate screen: only what it
        // does to the look and the keys.
        Token::Esc { intermediates, last: b'c', .. } if intermediates.is_empty() => Some(Cow::Borrowed(
            b"\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\\x1b[0 q\x1b>\x1b[=0;1u\x1b[>4m\x1b[?1;9;66;1000;1002;1003;1004;1005;1006;1015;1016;2004l",
        )),
        Token::Esc { .. } => None,
        Token::Csi { params, intermediates, last, .. } => csi_passes(t, params, intermediates, *last),
        Token::Str { kind, cut, ended, raw, .. } => str_passes(t, *kind, *cut, ended, raw),
    }
}

/// What of a CSI sequence passes: the modes that change what the person's
/// keys and mouse send, and their look; nothing about drawing.
fn csi_passes<'t>(t: &'t Token, params: &[u8], intermediates: &[u8], last: u8) -> Option<Cow<'t, [u8]>> {
    let marker = params.first().copied().filter(|m| matches!(m, b'?' | b'>' | b'=' | b'<'));
    let pass = match (marker, intermediates, last) {
        (Some(b'?'), [], b'h' | b'l') => return private_modes(t, last),
        // Line feed/new line mode changes what Enter sends.
        (None, [], b'h' | b'l') => {
            return t
                .csi_params(0)
                .filter(|m| m.contains(&20))
                .map(|_| Cow::Owned(format!("\x1b[20{}", last as char).into_bytes()));
        }
        // Cursor shape; soft reset (it resets nothing the drawing needs).
        (None, b" ", b'q') | (None, b"!", b'p') => true,
        // Kitty keyboard flags (pushed, popped or set; not asked for).
        (Some(b'>' | b'<' | b'='), [], b'u') => true,
        // modifyOtherKeys and its reset.
        (Some(b'>'), [], b'm' | b'n') => true,
        // Pushing and popping the palette.
        (None, b"#", b'P' | b'Q') => true,
        _ => false,
    };
    pass.then(|| Cow::Borrowed(t.raw()))
}

/// The DEC private modes of a set or reset that change what the person's
/// keys and mouse send, or their look.
fn private_modes(t: &Token, last: u8) -> Option<Cow<'_, [u8]>> {
    let modes: Vec<String> = t
        .csi_params(b'?')
        .unwrap_or_default()
        .into_iter()
        .filter(|m| INPUT_MODES.contains(m))
        .map(|m| m.to_string())
        .collect();
    if modes.is_empty() {
        return None;
    }
    Some(Cow::Owned(format!("\x1b[?{}{}", modes.join(";"), last as char).into_bytes()))
}

/// What of a string sequence passes: only an OSC that isn't about drawing,
/// asking or reading the clipboard.
fn str_passes<'t>(t: &'t Token, kind: u8, cut: bool, ended: &Option<Ender>, raw: &'t [u8]) -> Option<Cow<'t, [u8]>> {
    if cut {
        return None;
    }
    // Only OSC: a DCS asks (DECRQSS, XTGETTCAP), draws (sixel) or
    // wraps something else.
    if kind != b']' {
        return None;
    }
    let (n, rest) = t.osc()?;
    osc_passes(n, rest, ended, raw)
}

/// What of OSC `n` (its arguments `rest`, all of it `raw`) passes.
fn osc_passes<'t>(n: u16, rest: &[u8], ended: &Option<Ender>, raw: &'t [u8]) -> Option<Cow<'t, [u8]>> {
    match n {
        // The title (yori shows its own, with the program's in it),
        // links and prompt marks (drawn from the copy).
        0..=3 | 8 | 133 => None,
        // Never a clipboard read.
        52 | 5522 if super::super::clipboard::is_read(n, rest) => None,
        // Colours, without what only asks for one.
        4 | 5 | 10..=19 => colours_set(n, rest).map(Cow::Owned),
        _ => Some(match ended {
            Some(_) => Cow::Borrowed(raw),
            // Cut short by the next sequence, which may not pass: end it.
            None => Cow::Owned([raw, b"\x1b\\"].concat()),
        }),
    }
}

/// What an OSC 4 or 5 (index and colour pairs) or 10–19 (a colour each,
/// from `n` on) sets, without its queries (`?`), or `None` if it only asks.
fn colours_set(n: u16, rest: &[u8]) -> Option<Vec<u8>> {
    let values: Vec<&[u8]> = rest.split(|&b| b == b';').collect();
    let mut out = Vec::new();
    match n {
        4 | 5 => {
            let pairs: Vec<&[&[u8]]> = values.chunks(2).filter(|p| p.len() == 2 && p[1] != b"?").collect();
            if !pairs.is_empty() {
                out.extend(format!("\x1b]{n}").into_bytes());
                for pair in pairs {
                    out.push(b';');
                    out.extend(pair[0]);
                    out.push(b';');
                    out.extend(pair[1]);
                }
                out.extend(b"\x1b\\");
            }
        }
        _ => {
            for (k, v) in values.iter().enumerate().filter(|(_, v)| **v != b"?") {
                out.extend(format!("\x1b]{};", usize::from(n) + k).into_bytes());
                out.extend(*v);
                out.extend(b"\x1b\\");
            }
        }
    }
    (!out.is_empty()).then_some(out)
}
