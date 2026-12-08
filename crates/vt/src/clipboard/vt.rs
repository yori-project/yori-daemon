//! libghostty-vt's parser states, as far as the clipboard filter follows
//! them to know when a byte opens an OSC.

use super::{CAN, ESC, SUB};

/// libghostty-vt's parser states (`parse_table.zig`), as far as the
/// filter needs them: every state, since only the state says whether a
/// byte opens an OSC.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Vt {
    /// Text, decoded as UTF-8: only ESC leaves it.
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    /// A DCS's payload, passed through or ignored: its high bytes are data.
    DcsString,
    /// SOS, PM or APC.
    SosPmApc,
    Osc,
}

/// C0 bytes that a sequence runs (or, in a string, ignores) without
/// leaving its state.
pub(super) fn quiet_c0(b: u8) -> bool {
    matches!(b, 0x00..=0x17 | 0x19 | 0x1c..=0x1f)
}

/// The state after `b` in `state` (never [`Vt::Osc`] itself: that is
/// handled by [`Reads::osc_byte`](super::Reads::osc_byte)).
pub(super) fn next(state: Vt, b: u8) -> Vt {
    use Vt::*;
    match state {
        Ground => return if b == ESC { Escape } else { Ground },
        // Their high bytes are payload; only ESC, CAN and SUB leave.
        DcsString => return after_dcs_string(b),
        Osc => unreachable!("an OSC's bytes go to osc_byte"),
        _ => {}
    }
    if let Some(to) = anywhere(b) {
        return to;
    }
    if quiet_c0(b) || b == 0x7f || b >= 0xa0 {
        return state;
    }
    in_sequence(state, b)
}

/// The state after `b` in a DCS's payload.
fn after_dcs_string(b: u8) -> Vt {
    match b {
        ESC => Vt::Escape,
        CAN | SUB => Vt::Ground,
        _ => Vt::DcsString,
    }
}

/// Where `b` takes a sequence whatever state it is in (but ground, a DCS's
/// payload and an OSC); `None` for a byte whose move depends on the state.
fn anywhere(b: u8) -> Option<Vt> {
    use Vt::*;
    match b {
        CAN | SUB | 0x80..=0x8f | 0x91..=0x97 | 0x99 | 0x9a | 0x9c => Some(Ground),
        ESC => Some(Escape),
        0x98 | 0x9e | 0x9f => Some(SosPmApc),
        0x9b => Some(CsiEntry),
        0x90 => Some(DcsEntry),
        0x9d => Some(Osc),
        _ => None,
    }
}

/// The state after `b`, from 0x20 to 0x7E, in a sequence `state`.
fn in_sequence(state: Vt, b: u8) -> Vt {
    use Vt::*;
    match state {
        escape @ (Escape | EscapeIntermediate) => in_escape(escape, b),
        csi @ (CsiEntry | CsiParam | CsiIntermediate | CsiIgnore) => in_csi(csi, b),
        dcs @ (DcsEntry | DcsParam | DcsIntermediate) => in_dcs(dcs, b),
        // The rest of an SOS, PM or APC.
        SosPmApc => SosPmApc,
        Ground | DcsString | Osc => unreachable!(),
    }
}

/// The state after `b`, from 0x20 to 0x7E, in an escape sequence `state`.
fn in_escape(state: Vt, b: u8) -> Vt {
    use Vt::*;
    match state {
        Escape => match b {
            0x20..=0x2f => EscapeIntermediate,
            b'P' => DcsEntry,
            b'X' | b'^' | b'_' => SosPmApc,
            b'[' => CsiEntry,
            b']' => Osc,
            _ => Ground,
        },
        EscapeIntermediate => match b {
            0x20..=0x2f => EscapeIntermediate,
            _ => Ground,
        },
        _ => unreachable!("only an escape sequence's states come here"),
    }
}

/// The state after `b`, from 0x20 to 0x7E, in a CSI `state`.
fn in_csi(state: Vt, b: u8) -> Vt {
    match state {
        Vt::CsiEntry => after_csi_entry(b),
        Vt::CsiParam => after_csi_param(b),
        Vt::CsiIntermediate => after_csi_intermediate(b),
        Vt::CsiIgnore => after_csi_ignore(b),
        _ => unreachable!("only a CSI's states come here"),
    }
}

/// The state after `b` just after a CSI's introducer.
fn after_csi_entry(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => CsiIntermediate,
        b':' => CsiIgnore,
        0x30..=0x3f => CsiParam,
        _ => Ground,
    }
}

/// The state after `b` in a CSI's parameters.
fn after_csi_param(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => CsiIntermediate,
        b'0'..=b'9' | b':' | b';' => CsiParam,
        0x3c..=0x3f => CsiIgnore,
        _ => Ground,
    }
}

/// The state after `b` in a CSI's intermediate bytes.
fn after_csi_intermediate(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => CsiIntermediate,
        0x30..=0x3f => CsiIgnore,
        _ => Ground,
    }
}

/// The state after `b` in a CSI being ignored.
fn after_csi_ignore(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x3f => CsiIgnore,
        _ => Ground,
    }
}

/// The state after `b`, from 0x20 to 0x7E, in a DCS `state` before its
/// payload.
fn in_dcs(state: Vt, b: u8) -> Vt {
    match state {
        Vt::DcsEntry => after_dcs_entry(b),
        Vt::DcsParam => after_dcs_param(b),
        Vt::DcsIntermediate => after_dcs_intermediate(b),
        _ => unreachable!("only a DCS's states come here"),
    }
}

/// The state after `b` just after a DCS's introducer.
fn after_dcs_entry(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => DcsIntermediate,
        b':' => DcsString,
        0x30..=0x3f => DcsParam,
        _ => DcsString,
    }
}

/// The state after `b` in a DCS's parameters.
fn after_dcs_param(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => DcsIntermediate,
        b'0'..=b'9' | b';' => DcsParam,
        b':' | 0x3c..=0x3f => DcsString,
        _ => DcsString,
    }
}

/// The state after `b` in a DCS's intermediate bytes.
fn after_dcs_intermediate(b: u8) -> Vt {
    use Vt::*;
    match b {
        0x20..=0x2f => DcsIntermediate,
        _ => DcsString,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every state's move on every byte, as runs of bytes that move it to
    /// the same state: `00-17 Escape, 18 Ground, …`.
    fn moves(state: Vt) -> String {
        let mut runs: Vec<(u8, u8, Vt)> = Vec::new();
        for b in 0..=u8::MAX {
            let to = next(state, b);
            match runs.last_mut() {
                Some((_, end, last)) if *last == to => *end = b,
                _ => runs.push((b, b, to)),
            }
        }
        let run = |&(start, end, to): &(u8, u8, Vt)| match start == end {
            true => format!("{start:02x} {to:?}"),
            false => format!("{start:02x}-{end:02x} {to:?}"),
        };
        runs.iter().map(run).collect::<Vec<_>>().join(", ")
    }

    /// The parser's every move but an OSC's, byte by byte, as
    /// libghostty-vt's `parse_table.zig` makes them.
    #[test]
    fn every_state_moves_on_every_byte_as_libghostty_vt_parses() {
        let want = [
            (Vt::Ground, "00-1a Ground, 1b Escape, 1c-ff Ground"),
            (
                Vt::Escape,
                concat!(
                    "00-17 Escape, 18 Ground, 19 Escape, 1a Ground, 1b-1f Escape, 20-2f EscapeIntermediate, ",
                    "30-4f Ground, 50 DcsEntry, 51-57 Ground, 58 SosPmApc, 59-5a Ground, 5b CsiEntry, 5c Ground, ",
                    "5d Osc, 5e-5f SosPmApc, 60-7e Ground, 7f Escape, 80-8f Ground, 90 DcsEntry, 91-97 Ground, ",
                    "98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, 9e-9f SosPmApc, a0-ff Escape",
                ),
            ),
            (
                Vt::EscapeIntermediate,
                concat!(
                    "00-17 EscapeIntermediate, 18 Ground, 19 EscapeIntermediate, 1a Ground, 1b Escape, ",
                    "1c-2f EscapeIntermediate, 30-7e Ground, 7f EscapeIntermediate, 80-8f Ground, 90 DcsEntry, ",
                    "91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, 9e-9f SosPmApc, ",
                    "a0-ff EscapeIntermediate",
                ),
            ),
            (
                Vt::CsiEntry,
                concat!(
                    "00-17 CsiEntry, 18 Ground, 19 CsiEntry, 1a Ground, 1b Escape, 1c-1f CsiEntry, ",
                    "20-2f CsiIntermediate, 30-39 CsiParam, 3a CsiIgnore, 3b-3f CsiParam, 40-7e Ground, ",
                    "7f CsiEntry, 80-8f Ground, 90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, ",
                    "9c Ground, 9d Osc, 9e-9f SosPmApc, a0-ff CsiEntry",
                ),
            ),
            (
                Vt::CsiParam,
                concat!(
                    "00-17 CsiParam, 18 Ground, 19 CsiParam, 1a Ground, 1b Escape, 1c-1f CsiParam, ",
                    "20-2f CsiIntermediate, 30-3b CsiParam, 3c-3f CsiIgnore, 40-7e Ground, 7f CsiParam, ",
                    "80-8f Ground, 90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, ",
                    "9d Osc, 9e-9f SosPmApc, a0-ff CsiParam",
                ),
            ),
            (
                Vt::CsiIntermediate,
                concat!(
                    "00-17 CsiIntermediate, 18 Ground, 19 CsiIntermediate, 1a Ground, 1b Escape, ",
                    "1c-2f CsiIntermediate, 30-3f CsiIgnore, 40-7e Ground, 7f CsiIntermediate, 80-8f Ground, ",
                    "90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, ",
                    "9e-9f SosPmApc, a0-ff CsiIntermediate",
                ),
            ),
            (
                Vt::CsiIgnore,
                concat!(
                    "00-17 CsiIgnore, 18 Ground, 19 CsiIgnore, 1a Ground, 1b Escape, 1c-3f CsiIgnore, ",
                    "40-7e Ground, 7f CsiIgnore, 80-8f Ground, 90 DcsEntry, 91-97 Ground, 98 SosPmApc, ",
                    "99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, 9e-9f SosPmApc, a0-ff CsiIgnore",
                ),
            ),
            (
                Vt::DcsEntry,
                concat!(
                    "00-17 DcsEntry, 18 Ground, 19 DcsEntry, 1a Ground, 1b Escape, 1c-1f DcsEntry, ",
                    "20-2f DcsIntermediate, 30-39 DcsParam, 3a DcsString, 3b-3f DcsParam, 40-7e DcsString, ",
                    "7f DcsEntry, 80-8f Ground, 90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, ",
                    "9c Ground, 9d Osc, 9e-9f SosPmApc, a0-ff DcsEntry",
                ),
            ),
            (
                Vt::DcsParam,
                concat!(
                    "00-17 DcsParam, 18 Ground, 19 DcsParam, 1a Ground, 1b Escape, 1c-1f DcsParam, ",
                    "20-2f DcsIntermediate, 30-39 DcsParam, 3a DcsString, 3b DcsParam, 3c-7e DcsString, ",
                    "7f DcsParam, 80-8f Ground, 90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, ",
                    "9c Ground, 9d Osc, 9e-9f SosPmApc, a0-ff DcsParam",
                ),
            ),
            (
                Vt::DcsIntermediate,
                concat!(
                    "00-17 DcsIntermediate, 18 Ground, 19 DcsIntermediate, 1a Ground, 1b Escape, ",
                    "1c-2f DcsIntermediate, 30-7e DcsString, 7f DcsIntermediate, 80-8f Ground, 90 DcsEntry, ",
                    "91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, 9e-9f SosPmApc, ",
                    "a0-ff DcsIntermediate",
                ),
            ),
            (Vt::DcsString, "00-17 DcsString, 18 Ground, 19 DcsString, 1a Ground, 1b Escape, 1c-ff DcsString"),
            (
                Vt::SosPmApc,
                concat!(
                    "00-17 SosPmApc, 18 Ground, 19 SosPmApc, 1a Ground, 1b Escape, 1c-7f SosPmApc, 80-8f Ground, ",
                    "90 DcsEntry, 91-97 Ground, 98 SosPmApc, 99-9a Ground, 9b CsiEntry, 9c Ground, 9d Osc, ",
                    "9e-ff SosPmApc",
                ),
            ),
        ];
        for (state, runs) in want {
            assert_eq!(moves(state), runs, "{state:?}");
        }
    }
}
