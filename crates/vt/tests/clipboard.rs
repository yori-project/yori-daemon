//! Property tests for the clipboard filter (`yori_vt::clipboard`): whatever
//! reads are mixed into a program's output, and however it is split, what the
//! filter lets through never makes a libghostty-vt terminal ask for the
//! clipboard, for members or for someone joining at any point.

use proptest::prelude::*;
use yori_vt::Screen;
use yori_vt::clipboard::Reads;

/// How many clipboard reads `bytes` makes a terminal ask for, ended as they
/// are, by BEL or by ST (a read that could still be ended counts).
fn reads(bytes: &[u8]) -> u64 {
    [b"".as_slice(), b"\x07", b"\x1b\\"]
        .iter()
        .map(|end| {
            let mut s = Screen::counting_clipboard_reads(40, 6).unwrap();
            s.feed(bytes);
            s.feed(end);
            s.clipboard_reads()
        })
        .max()
        .unwrap_or(0)
}

/// The C0 bytes an OSC ignores, a few of them.
fn ignored() -> impl Strategy<Value = u8> {
    prop::sample::select(vec![0x00, 0x01, 0x06, 0x08, 0x0e, 0x17, 0x19, 0x1c, 0x1f])
}

/// A clipboard read in one of the forms libghostty-vt acts on.
fn a_read() -> impl Strategy<Value = Vec<u8>> {
    let opener = prop::sample::select(vec![
        b"\x1b]".as_slice(),
        b"\x1b\x01]",
        b"\x1b\x0a]",
        b"\x1b\x7f]",
        b"\x1b\xa0]",
        b"\x1b\xc2]",
        b"\x1b\xff]",
        b"\x1b\x7f\xa0\x01]",
        b"\x1b\x9d",
        b"\x1b[\x9d",
        b"\x1b[3;\x9d",
        b"\x1b[?1\x9d",
        b"\x1b(\x9d",
        b"\x1bP1\x9d",
        b"\x1b_Gx\x9d",
    ]);
    let selection = prop::option::of(any::<u8>().prop_filter("a selection byte", |b| {
        !matches!(b, b';' | 0x07 | 0x18 | 0x1a | 0x1b) && !matches!(b, 0x00..=0x1f)
    }));
    let body = prop_oneof![
        selection.prop_map(|s| [b"52;".as_slice(), s.as_slice(), b";?"].concat()),
        Just(b"5522;type=read;dGV4dC9wbGFpbg==".to_vec()),
        Just(b"5522;type=read:loc=primary".to_vec()),
    ];
    let end = prop::sample::select(vec![b"\x07".as_slice(), b"\x1b\\", b"\x1b[1m"]);
    (opener, body, prop::collection::vec((0..64usize, ignored()), 0..3), end).prop_map(|(o, body, noise, e)| {
        // Ignored bytes anywhere in the content.
        let mut body = body;
        for (at, b) in noise {
            let at = at % (body.len() + 1);
            body.insert(at, b);
        }
        [o, &body, e].concat()
    })
}

/// Output that isn't a read: text, sequences, writes and look-alikes.
fn not_a_read() -> impl Strategy<Value = Vec<u8>> {
    let seqs: Vec<&'static [u8]> = vec![
        b"hello ",
        "日本語 ".as_bytes(),
        b"\r\n",
        b"\x1b[31m",
        b"\x1b[2J\x1b[H",
        b"\x1b]2;title\x07",
        b"\x1b]0;open",
        b"\x1b]52;c;aGk=\x07",
        b"\x1b]52;c;?x\x07",
        b"\x1b]52;c\x18;?\x07",
        b"\x1b]5522;type=write:mime=text/plain\x07",
        b"\x1b]4;1;?\x07",
        b"\x1bP1$t\x1b\\",
        b"\x1b_Gq=1\x1b\\",
        b"\x9d52;c;?\x07",
        b"\xc2\x9d52;c;?\x07",
        b"\x1b",
        b"\x1b[",
        b"\x1b]",
        b"\x07",
    ];
    prop::sample::select(seqs).prop_map(<[u8]>::to_vec)
}

/// Bytes that make parsers interesting.
fn hostile() -> impl Strategy<Value = Vec<u8>> {
    let interesting = prop::sample::select(vec![
        0x1b, b'[', b']', b'P', b'_', b'\\', 0x07, 0x9b, 0x9d, 0x90, 0x9c, 0x18, 0x1a, b'?', b';', b'5', b'2', b'c',
        0x01, 0x7f, 0xc3,
    ]);
    prop::collection::vec(interesting, 0..24)
}

/// A program's output: reads among everything else, and how it is split.
fn output() -> impl Strategy<Value = (Vec<u8>, Vec<usize>)> {
    let chunk = prop_oneof![3 => a_read(), 4 => not_a_read(), 1 => hostile()];
    (prop::collection::vec(chunk, 1..16), prop::collection::vec(any::<usize>(), 0..6)).prop_map(|(chunks, cuts)| {
        let stream = chunks.concat();
        let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c % (stream.len() + 1)).collect();
        cuts.sort_unstable();
        (stream, cuts)
    })
}

/// `stream` through one filter, split at `cuts`, and what it still holds.
fn through(reads: &mut Reads, stream: &[u8], cuts: &[usize]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut from = 0;
    for &cut in cuts.iter().chain([stream.len()].iter()) {
        out.extend(reads.filter(&stream[from..cut]));
        from = cut;
    }
    out
}

proptest! {
    // 256 cases, or `PROPTEST_CASES`.
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(256),
        .. ProptestConfig::default()
    })]

    #[test]
    fn what_passes_never_reads_the_clipboard((stream, cuts) in output()) {
        let mut f = Reads::default();
        let out = through(&mut f, &stream, &cuts);
        prop_assert_eq!(reads(&out), 0, "{:?}", String::from_utf8_lossy(&out));
        // However it is split, the same bytes pass.
        let mut whole = Reads::default();
        prop_assert_eq!(out, whole.filter(&stream));
    }

    #[test]
    fn the_reads_mixed_in_are_reads(read in a_read()) {
        // The generator makes what libghostty-vt really reads.
        prop_assert!(reads(&read) > 0, "not a read: {:?}", String::from_utf8_lossy(&read));
    }

    #[test]
    fn a_joiner_at_any_point_never_reads_the_clipboard((stream, cuts) in output(), at in any::<usize>()) {
        let at = at % (stream.len() + 1);
        let (before, after) = stream.split_at(at);
        let mut screen = Screen::new(40, 6).unwrap();
        screen.feed(before);
        let mut f = Reads::default();
        through(&mut f, before, &[]);
        let mut joiner = f.redraw(screen.redraw(), screen.continuation().as_deref());
        let cuts: Vec<usize> = cuts.iter().map(|c| c % (after.len() + 1)).collect();
        let mut cuts = cuts;
        cuts.sort_unstable();
        joiner.extend(through(&mut f, after, &cuts));
        prop_assert_eq!(reads(&joiner), 0, "joined at {}: {:?}", at, String::from_utf8_lossy(&joiner));
    }
}
