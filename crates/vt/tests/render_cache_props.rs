//! The render state's caching contract:
//! a row that isn't dirty and whose id is still present may reuse what was
//! drawn for it. Whatever happens between frames (output, resizes, view
//! scrolls, selections, theme changes, redraws, snapshots), a renderer
//! that follows the contract shows exactly what a fresh render state of
//! the same screen shows. 256 cases unless PROPTEST_CASES says otherwise.

use proptest::prelude::*;
use std::collections::HashMap;
use yori_vt::{DefaultColors, RenderState, Rgb, Row, RowId, Screen, Scroll, Style, Width};

/// A cell, owned: `(text, width, style, fg, bg, selected, hyperlink)`.
type Owned = (String, Width, Style, Option<Rgb>, Option<Rgb>, bool, bool);
/// A row as drawn: its cells and its selection.
type Drawn = (Vec<Owned>, Option<(u16, u16)>);

/// What happens between frames.
#[derive(Clone, Debug)]
enum Op {
    Feed(Vec<u8>),
    Resize(u16, u16),
    Scroll(isize),
    Select((u16, u16), (u16, u16)),
    Clear,
    Colors(u8),
    Redraw,
    Snapshot,
    Frame,
}

fn piece() -> impl Strategy<Value = Vec<u8>> {
    let pieces: Vec<&'static [u8]> = vec![
        b"hello",
        b"ab",
        b"\r\n",
        b"\r",
        b"\x08",
        "日本".as_bytes(),
        "e\u{301}".as_bytes(),
        "\u{301}".as_bytes(),
        "\u{e48}".as_bytes(),
        "\u{200d}".as_bytes(),
        "\u{fe0f}".as_bytes(),
        "👍".as_bytes(),
        "\u{1f3fd}".as_bytes(),
        b"\x1b[?2027h",
        b"\x1b[?2027l",
        b"\x1b[1;31m",
        b"\x1b[44m",
        b"\x1b[m",
        b"\x1b]8;;https://e.x\x1b\\",
        b"\x1b]8;;\x1b\\",
        b"\x1b]4;1;rgb:12/34/56\x07",
        b"\x1b[K",
        b"\x1b[H",
        b"\x1b[2;3H",
        b"\x1b[2;4r",
        b"\x1b[r",
        b"\x1b[S",
        b"\x1b[L",
        b"\x1b[3P",
        b"\x1b[3@",
        b"\x1bM",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?5h",
        b"\x1b[?5l",
        b"\x1b[3 q",
        b"\x1b[b",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b[!p",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"\xcc",
        b"\x81",
    ];
    prop_oneof![
        8 => prop::sample::select(pieces).prop_map(<[u8]>::to_vec),
        1 => prop::collection::vec(any::<u8>(), 0..16),
    ]
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let feed = prop::collection::vec(piece(), 1..10).prop_map(|v| Op::Feed(v.concat()));
    let op = prop_oneof![
        8 => feed,
        1 => (1u16..30, 1u16..8).prop_map(|(c, r)| Op::Resize(c, r)),
        1 => (-5isize..5).prop_map(Op::Scroll),
        1 => ((0u16..30, 0u16..8), (0u16..30, 0u16..8)).prop_map(|(a, b)| Op::Select(a, b)),
        1 => Just(Op::Clear),
        1 => any::<u8>().prop_map(Op::Colors),
        1 => Just(Op::Redraw),
        1 => Just(Op::Snapshot),
        6 => Just(Op::Frame),
    ];
    prop::collection::vec(op, 1..40)
}

fn apply(screen: &mut Screen, op: &Op) {
    match op {
        Op::Feed(b) => screen.feed(b),
        Op::Resize(c, r) => {
            let _ = screen.resize(*c, *r);
        }
        Op::Scroll(n) => screen.scroll_viewport(Scroll::Rows(*n)),
        Op::Select(a, b) => {
            let _ = screen.select(*a, *b, false);
        }
        Op::Clear => screen.clear_selection(),
        Op::Colors(n) => {
            let c = Rgb::new(*n, n.wrapping_mul(3), 7);
            let mut palette = [Rgb::default(); 256];
            palette[1] = c;
            let colors = DefaultColors { foreground: Some(c), background: None, cursor: None, palette: Some(palette) };
            let _ = screen.set_default_colors(&colors);
        }
        Op::Redraw => {
            let _ = screen.redraw();
        }
        Op::Snapshot => {
            let _ = screen.snapshot();
        }
        Op::Frame => {}
    }
}

fn row_cells(row: &mut Row<'_>) -> Vec<Owned> {
    let mut out = Vec::new();
    let mut cells = row.cells();
    while let Some(c) = cells.next() {
        out.push((c.text.to_string(), c.width, c.style, c.fg, c.bg, c.selected, c.hyperlink));
    }
    out
}

/// One frame as the app draws it: dirty rows read afresh, the rest from
/// the cache by id.
fn draw(state: &mut RenderState, cache: &mut HashMap<RowId, Drawn>) -> Vec<Drawn> {
    let mut view = Vec::new();
    let mut fresh = HashMap::new();
    {
        let mut rows = state.rows();
        while let Some(mut row) = rows.next() {
            let id = row.id();
            let now = (row_cells(&mut row), row.selection());
            let keep = if row.is_dirty() { now } else { cache.get(&id).cloned().unwrap_or(now) };
            view.push(keep.clone());
            fresh.insert(id, keep);
        }
    }
    *cache = fresh;
    state.frame_done();
    view
}

/// Every row as a fresh render state reads it.
fn truth(screen: &mut Screen) -> Vec<Drawn> {
    let mut state = RenderState::new().unwrap();
    state.update(screen).unwrap();
    let mut out = Vec::new();
    let mut rows = state.rows();
    while let Some(mut row) = rows.next() {
        out.push((row_cells(&mut row), row.selection()));
    }
    out
}

/// A spacer head's width can read stale (a libghostty-vt gap the crate
/// docs describe, harmless: it draws nothing); compare it as narrow.
fn norm(rows: Vec<Drawn>) -> Vec<Drawn> {
    rows.into_iter()
        .map(|(cells, sel)| {
            let cells = cells
                .into_iter()
                .map(|mut c| {
                    if c.1 == Width::SpacerHead {
                        c.1 = Width::Narrow;
                    }
                    c
                })
                .collect();
            (cells, sel)
        })
        .collect()
}

fn shown(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .map(|o| match o {
            Op::Feed(b) => format!("Feed({:?})", String::from_utf8_lossy(b)),
            o => format!("{o:?}"),
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::default())]

    /// After every frame, the cached view matches a fresh read of a twin
    /// screen given the same operations: no row is ever stale. (A twin,
    /// so the ground truth never shares a terminal, or its dirty marks,
    /// with the render state under test.)
    #[test]
    fn cached_rows_are_never_stale(ops in ops()) {
        let mut a = Screen::new(20, 5).unwrap();
        let mut b = Screen::new(20, 5).unwrap();
        let mut state = RenderState::new().unwrap();
        let mut cache = HashMap::new();
        let mut ops = ops.clone();
        ops.push(Op::Frame);
        for (i, op) in ops.iter().enumerate() {
            apply(&mut a, op);
            apply(&mut b, op);
            if let Op::Frame = op {
                state.update(&mut a).unwrap();
                let view = norm(draw(&mut state, &mut cache));
                let want = norm(truth(&mut b));
                prop_assert_eq!(view, want, "after {:?}", shown(&ops[..=i]));
            }
        }
    }
}
