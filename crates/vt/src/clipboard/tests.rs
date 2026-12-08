//! The clipboard read filter against libghostty-vt's own parser.

use super::*;
use crate::Screen;

/// How many clipboard reads `bytes` makes a libghostty-vt terminal
/// ask for, ended as they are, by BEL, or by ST (a read that could
/// still be ended counts).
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

fn filtered(chunks: &[&[u8]]) -> Vec<u8> {
    let mut reads = Reads::default();
    let mut out: Vec<u8> = chunks.iter().flat_map(|c| reads.filter(c)).collect();
    out.extend_from_slice(reads.held());
    out
}

/// Reads in every form libghostty-vt acts on (the review's among them).
const READS: &[&[u8]] = &[
    b"\x1b]52;c;?\x07",
    b"\x1b]52;;?\x1b\\",
    b"\x1b]52;p;?\x1b[1m",
    b"\x1b]52;!;?\x07",
    b"\x1b]52;-;?\x1b\\",
    b"\x1b]52;\xc3;?\x07",
    b"\x1b]5\x012;c;?\x07",
    b"\x1b]52;c;\x01?\x07",
    b"\x1b]\x1f52\x19;c\x08;?\x1c\x07",
    b"\x1b\x01]52;c;?\x07",
    b"\x1b\x07\x0a]52;c;?\x07",
    b"\x1b\x9d52;c;?\x07",
    b"\x1b[\x9d52;c;?\x07",
    b"\x1b[3;4\x9d52;c;?\x07",
    b"\x1b(\x9d52;c;?\x07",
    b"\x1bP1\x9d52;c;?\x07",
    b"\x1b_Gx\x9d52;c;?\x07",
    b"\x1b]5522;type=read;dGV4dC9wbGFpbg==\x07",
    b"\x1b]5522;type=read:loc=primary;dGV4dC9wbGFpbg==\x1b\\",
    b"\x1b]5522;type=read\x07",
    // What an ESC ignores before its `]`: DEL and high bytes.
    b"\x1b\x7f]52;c;?\x07",
    b"\x1b\xa0]52;c;?\x07",
    b"\x1b\xc2]52;c;?\x1b\\",
    b"\x1b\xff]52;c;?\x07",
    b"\x1b\x7f\xa0\x01]5522;type=read;eA==\x07",
];

#[test]
fn every_read_ghostty_acts_on_is_found_and_taken_out() {
    for read in READS {
        let shown = String::from_utf8_lossy(read);
        assert!(reads(read) > 0, "not a read to libghostty-vt: {shown:?}");
        let stream = [b"a".as_slice(), read, b"b"].concat();
        let out = filtered(&[&stream]);
        assert_eq!(reads(&out), 0, "{shown:?} passed: {:?}", String::from_utf8_lossy(&out));
        for cut in 0..=stream.len() {
            let (x, y) = stream.split_at(cut);
            let out = filtered(&[x, y]);
            assert_eq!(reads(&out), 0, "{shown:?} cut at {cut}: {:?}", String::from_utf8_lossy(&out));
        }
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(reads(&filtered(&bytes)), 0, "{shown:?} a byte at a time");
    }
}

#[test]
fn what_other_terminals_may_read_is_taken_out_too() {
    // xterm's selection of several, and a query 8-bit ST might end.
    for read in [b"\x1b]52;cps01;?\x07".as_slice(), b"\x1b]52;c;?\x9c\x07"] {
        assert_eq!(filtered(&[read]), b"\x1b\x1b\\", "{:?}", String::from_utf8_lossy(read));
    }
    // Metadata too long to tell is dropped; short metadata that isn't a read passes.
    let long = [b"\x1b]5522;".as_slice(), &[b'a'; 5000], b";data\x07"].concat();
    assert_eq!(filtered(&[&long]), b"\x1b\x1b\\");
    // Kitty's own long fields (an encoded mime type, a name, an id) fit.
    let mime = "m".repeat(344);
    let write = format!("\x1b]5522;type=write:mime={mime}:name={}:id={};aGk=\x07", "n".repeat(344), "i".repeat(512));
    assert_eq!(filtered(&[write.as_bytes()]), write.as_bytes());
    assert_eq!(filtered(&[b"\x1b]5522;x=\x1b\\"]), b"\x1b]5522;x=\x1b\\");
    // Any `type=read` field, spaced or not, beside others.
    assert_eq!(filtered(&[b"\x1b]5522;id=a: type = read ;eA==\x07"]), b"\x1b\x1b\\");
}

#[test]
fn a_dropped_read_ends_whatever_came_before_it_as_the_screen_does() {
    // An unterminated title, then a read: the read's ESC ends the title.
    let stream = b"\x1b]2;kept\x1b]52;c;?\x07after";
    let out = filtered(&[stream]);
    assert_eq!(out, b"\x1b]2;kept\x1b\x1b\\after");
    let (mut screen, mut client) = (Screen::new(40, 6).unwrap(), Screen::new(40, 6).unwrap());
    screen.feed(stream);
    client.feed(&out);
    assert_eq!(client.text(), screen.text());
    assert_eq!(client.title(), screen.title());
    // Ended by the next sequence: its ESC stays.
    assert_eq!(filtered(&[b"x\x1b]52;c;?\x1b[1my"]), b"x\x1b\x1b[1my");
}

#[test]
fn a_read_opened_inside_a_string_cuts_it_short_as_on_the_screen() {
    // 0x9D cuts the APC short, so it is never run; members' terminals
    // must cut it short too (an empty OSC), not end it with ST.
    assert_eq!(filtered(&[b"\x1b_Ga=d\x9d52;c;?\x07ok"]), b"\x1b_Ga=d\x9d\x07ok");
    assert_eq!(filtered(&[b"\x1b_Ga=d\x9d52;c;?\x1b\\ok"]), b"\x1b_Ga=d\x9d\x1b\\ok");
    assert_eq!(filtered(&[b"\x1b[3\x9d52;c;?\x9c\x18ok"]), b"\x1b[3\x9d\x18ok");
    // An ESC-opened read ended by BEL becomes ST, by ESC keeps it.
    assert_eq!(filtered(&[b"\x1b]52;c;?\x07ok"]), b"\x1b\x1b\\ok");
}

#[test]
fn writes_and_everything_else_pass_unchanged_and_in_order() {
    let plain: &[u8] = b"\x1b]52;c;aGVsbG8=\x07\x1b[31mred\x1b]52;p;d29ybGQ=\x1b\\\x1b]8;;https://a.example\x1b\\\
        link\x1b]8;;\x1b\\\x1bP1$t\x1b\\\x1b]4;1;?\x07\x1b]11;?\x1b\\\x07\x1b]52;c;?x\x07\x1b]52;c;??\x07\
        \x1b]5522;type=write:mime=text/plain\x07\x1b]0;\x01t\x07\x1b]52;c\x18;?\x07\x9d52;c;?\xc2\x9d\x1bP\x9d\x1b\\\
        \x1b]5522;type=wdata;aGk=\x1b\\done";
    assert_eq!(filtered(&[plain]), plain);
    for cut in 0..=plain.len() {
        let (x, y) = plain.split_at(cut);
        assert_eq!(filtered(&[x, y]), plain, "cut at {cut}");
    }
}

#[test]
fn only_the_start_of_one_possible_read_is_held_back() {
    let mut reads = Reads::default();
    assert_eq!(reads.filter(b"x\x1b]52;c"), b"x\x1b");
    assert_eq!(reads.held(), b"]52;c");
    assert_eq!(reads.filter(b"lipboard;data\x07"), b"]52;clipboard;data\x07");
    assert!(reads.held().is_empty());
    // Ignored control bytes aren't kept, however many.
    reads.filter(b"\x1b]52;");
    reads.filter(&[0x01; 10_000]);
    assert_eq!(reads.held(), b"]52;");
    reads.filter(b"\x07");
    // Never more than one OSC's start.
    let mut most = 0;
    for read in READS {
        for &b in *read {
            reads.filter(&[b]);
            most = most.max(reads.held().len());
        }
    }
    for &b in [b"\x1b]5522;".as_slice(), &[b'm'; 1000]].concat().iter() {
        reads.filter(&[b]);
        most = most.max(reads.held().len());
    }
    assert!(most <= MAX_HELD, "{most}");
}

/// A joiner at every point of `stream`: the screen the daemon has fed
/// up to there, redrawn, then the rest as live output. It is never
/// asked for the clipboard, it shows the screen, and after the redraw
/// it gets exactly what members get.
fn join_everywhere(stream: &[u8]) {
    let mut whole = Screen::new(40, 6).unwrap();
    whole.feed(stream);
    let live = filtered(&[stream]);
    assert_eq!(reads(&live), 0);
    for cut in 0..=stream.len() {
        let (before, after) = stream.split_at(cut);
        let mut screen = Screen::new(40, 6).unwrap();
        screen.feed(before);
        let mut reads_ = Reads::default();
        let sent = reads_.filter(before);
        let mut joiner = reads_.redraw(screen.redraw(), screen.continuation().as_deref());
        let rest = reads_.filter(after);
        // Members got `sent`, then `rest`: the same as the whole stream.
        assert_eq!([sent, rest.clone()].concat()[..], live[..live.len() - reads_.held().len()], "cut at {cut}");
        joiner.extend(rest);
        joiner.extend_from_slice(reads_.held());
        assert_eq!(reads(&joiner), 0, "cut at {cut}: {:?}", String::from_utf8_lossy(&joiner));
        let mut seen = Screen::new(40, 6).unwrap();
        seen.feed(&joiner);
        assert_eq!(seen.text(), whole.text(), "cut at {cut}");
    }
}

#[test]
fn a_joiner_never_gets_a_read_from_a_redraw_and_live_output_together() {
    join_everywhere(b"$ \x1b]52;c;?\x07one \x1b]52;c;aGk=\x07two \x1b]52;p;?\x1b\\three \x1b]0;t\x1b]52;c;?\x07four");
    join_everywhere(b"$ \x1b[3\x9d52;!;?\x07one \x1b]5\x012;c;\x01?\x1b[1mtwo \x1b]5522;type=read;eA==\x07three");
    // Output stopped right after a read's ESC: the redraw ends with that
    // ESC, as members have it, and nothing more.
    join_everywhere(b"$ \x1b]52;c;?\x1b\\after");
    // What an ESC ignores before its `]` stays in the screen's unfinished
    // sequence: none of it reaches a joiner while the read is held.
    join_everywhere(b"$ \x1b\x7f]52;c;?\x07ok \x1b\xa0]52;c;?\x1b\\ok \x1b\xc2]52;c;?\x07ok");
    join_everywhere(b"$ \x1b\xff]52;c;?\x07ok \x1b\x7f\xa0]5522;type=read;eA==\x07ok");
    join_everywhere(b"$ \x1b_Ga=d\x9d52;c;?\x07ok \x1b[3\x9d52;!;?\x1b[1mok");
    let mut screen = Screen::new(40, 6).unwrap();
    let mut f = Reads::default();
    screen.feed(b"$ \x1b]52;c;?\x1b");
    assert_eq!(f.filter(b"$ \x1b]52;c;?\x1b"), b"$ \x1b\x1b");
    let redraw = f.redraw(screen.redraw(), screen.continuation().as_deref());
    assert!(redraw.ends_with(b"\x1b") && !redraw.ends_with(b"\x1b\x1b"), "{:?}", String::from_utf8_lossy(&redraw));
    // A redraw holds no read itself, however the screen got one.
    let mut screen = Screen::new(40, 6).unwrap();
    screen.feed(b"\x1b]52;c;?\x07\x1b]52;c;?\x1b\\shown");
    assert_eq!(reads(&screen.redraw()), 0);
}

#[test]
fn a_string_too_long_to_keep_cut_by_a_join_never_becomes_a_read() {
    let long = [b"$ \x1b]52;c;".as_slice(), &[b'A'; 70_000]].concat();
    let mut screen = Screen::new(40, 6).unwrap();
    screen.feed(&long);
    let mut f = Reads::default();
    f.filter(&long);
    let mut joiner = f.redraw(screen.redraw(), screen.continuation().as_deref());
    joiner.extend(f.filter(b"52;c;?\x07ok"));
    assert_eq!(reads(&joiner), 0);
    // And a read dropped while it is that long: the joiner is where members are.
    let long = [b"$ \x1b]5522;type=read;".as_slice(), &[b'A'; 70_000]].concat();
    let mut screen = Screen::new(40, 6).unwrap();
    screen.feed(&long);
    let mut f = Reads::default();
    let sent = f.filter(&long);
    assert!(sent.ends_with(b"$ \x1b"), "{:?}", String::from_utf8_lossy(&sent[sent.len().saturating_sub(10)..]));
    let joiner = f.redraw(screen.redraw(), screen.continuation().as_deref());
    assert!(joiner.ends_with(b"\x1b") && !joiner.ends_with(SWALLOW));
}

#[test]
fn a_restored_screen_primes_its_filter_with_its_unfinished_sequence() {
    let mut before = Screen::new(40, 6).unwrap();
    before.feed(b"$ \x1b]52;c;?");
    let screen = Screen::from_snapshot(&before.snapshot().unwrap()).unwrap();
    let pending = screen.continuation().unwrap();
    let mut f = Reads::after(&pending);
    let mut joiner = f.redraw(screen.redraw(), Some(&pending));
    joiner.extend(f.filter(b"\x07ok"));
    assert_eq!(reads(&joiner), 0, "{:?}", String::from_utf8_lossy(&joiner));
    // Unprimed, the joiner would have been sent the read.
    let mut fresh = Reads::default();
    let mut unprimed = fresh.redraw(screen.redraw(), Some(&pending));
    unprimed.extend(fresh.filter(b"\x07ok"));
    assert!(reads(&unprimed) > 0);
}

#[test]
fn a_parsed_osc_is_told_apart_the_same_way() {
    for (n, rest, read) in [
        (52, b"c;?".as_slice(), true),
        (52, b";?", true),
        (52, b"!;\x01?", true),
        (52, b"c;aGk=", false),
        (52, b"c;?x", false),
        (4, b"1;?", false),
        (5522, b"type=read;eA==", true),
        (5522, b"type=write", false),
    ] {
        assert_eq!(is_read(n, rest), read, "{n} {:?}", String::from_utf8_lossy(rest));
    }
}
