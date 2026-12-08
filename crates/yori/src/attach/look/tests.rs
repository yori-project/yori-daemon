//! Noting the program's changes to the person's look, and putting them back.

use super::*;

fn noted(bytes: &[u8]) -> Look {
    let mut look = Look::default();
    look.note(&Scan::default().feed(bytes));
    look
}

fn undo(bytes: &[u8]) -> String {
    String::from_utf8(noted(bytes).undo()).unwrap()
}

#[test]
fn nothing_changed_puts_nothing_back() {
    assert_eq!(undo(b"text \x1b[1;31mred\x1b[0m\x1b]2;title\x07\x1b[?1049h\x1b]4;1;?\x07\x1b]11;?\x07"), "");
    // A redraw of a program that changed none of the look.
    let mut screen = yori_vt::Screen::new(40, 6).unwrap();
    screen.feed(b"\x1b[?1h\x1b=\x1b[?2004h\x1b[?1000h\x1b[1mbold\x1b]2;vim\x07");
    assert_eq!(undo(&screen.redraw()), "");
}

#[test]
fn what_the_program_changed_goes_back_to_the_default_when_the_terminal_didnt_answer() {
    assert_eq!(undo(b"\x1b]4;1;rgb:12/34/56;7;#fff\x07"), "\x1b]104;1\x1b\\\x1b]104;7\x1b\\");
    assert_eq!(undo(b"\x1b]10;#111;#222\x1b\\"), "\x1b]110\x1b\\\x1b]111\x1b\\");
    assert_eq!(undo(b"\x1b]112\x07"), "\x1b]112\x1b\\");
    assert_eq!(undo(b"\x1b[5 q"), "\x1b[0 q");
    assert_eq!(undo(b"\x1b[?12h"), "\x1b[0 q");
    assert_eq!(undo(b"\x1b[?1;1007l"), "\x1b[?1007l");
    assert_eq!(undo(b"\x1b]104;3;4\x1b\\"), "\x1b]104;3\x1b\\\x1b]104;4\x1b\\");
    assert_eq!(undo(b"\x1b]104\x1b\\").matches("\x1b]104;").count(), 256);
    assert!(undo(b"\x1bc").contains("\x1b[0 q\x1b[?1007l"));
    assert!(undo(b"\x1b[!p").contains("\x1b]104;255\x1b\\\x1b[0 q"));
}

#[test]
fn what_the_program_changed_goes_back_to_the_persons_own() {
    let mut look = Look::default();
    let mut replies = Replies::default();
    let answers = b"\x1b]4;1;rgb:1e1e/1e1e/2e2e\x1b\\\x1b]11;rgb:0000/2b2b/3636\x07\x1b[?12;2$y\x1b[?1007;1$y\x1bP1$r5 q\x1b\\\x1b[?62;22c";
    assert_eq!(replies.filter(&answers[..10], &mut look.own), b"");
    assert!(!replies.answered());
    assert_eq!(replies.filter(&answers[10..40], &mut look.own), b"");
    assert!(replies.answered() && !replies.done());
    assert_eq!(replies.filter(&answers[40..], &mut look.own), b"");
    assert!(replies.done());
    look.note(&Scan::default().feed(b"\x1b]4;1;#ff0000\x07\x1b]4;2;#00ff00\x07\x1b]11;#000\x07\x1b[2 q\x1b[?1007l"));
    assert_eq!(
        String::from_utf8(look.undo()).unwrap(),
        "\x1b]4;1;rgb:1e1e/1e1e/2e2e\x1b\\\x1b]104;2\x1b\\\x1b]11;rgb:0000/2b2b/3636\x1b\\\x1b[5 q\x1b[?12l\x1b[?1007h"
    );
    // Undone once: nothing is left to put back.
    assert_eq!(look.undo(), b"");
}

#[test]
fn the_persons_keys_pass_and_the_answers_dont_split_anywhere() {
    let stream: &[u8] =
        b"a\x1b]4;0;rgb:00/00/00\x1b\\\x1b[A\x1b]10;rgb:ff/ff/ff\x07\x03\x1b[?1007;2$yb\x1b[?64;1c\x1b[Bafter";
    for cut in 0..stream.len() {
        let (x, y) = stream.split_at(cut);
        let mut own = Own::default();
        let mut replies = Replies::default();
        let mut keys = replies.filter(x, &mut own);
        keys.extend(replies.filter(y, &mut own));
        assert_eq!(keys, b"a\x1b[A\x03b\x1b[Bafter", "cut at {cut}");
        assert!(replies.done());
        assert_eq!(own.palette[0].as_deref(), Some("rgb:00/00/00"));
        assert_eq!(own.colours[0].as_deref(), Some("rgb:ff/ff/ff"));
        assert_eq!(own.alt_scroll, Some(false));
    }
}

/// Every answer `queries` asks for, as a terminal might give them.
fn answers() -> Vec<Vec<u8>> {
    let mut a: Vec<Vec<u8>> =
        (0..256).map(|i| format!("\x1b]4;{i};rgb:{i:02x}/{i:02x}/{i:02x}\x1b\\").into_bytes()).collect();
    a.push(b"\x1b]10;rgb:ffff/ffff/ffff\x07".to_vec());
    a.push(b"\x1b]11;rgb:0000/0000/0000\x1b\\".to_vec());
    a.push(b"\x1b]12;rgb:8080/8080/8080\x1b\\".to_vec());
    a.push(b"\x1b[?12;2$y".to_vec());
    a.push(b"\x1b[?1007;1$y".to_vec());
    a.push(b"\x1bP1$r6 q\x1b\\".to_vec());
    a.push(b"\x1b[?62;22c".to_vec());
    a
}

/// Feed `chunks` through the filter, then give up: the keys that came out.
fn filtered(chunks: &[&[u8]]) -> (Vec<u8>, Own, bool) {
    let mut own = Own::default();
    let mut replies = Replies::default();
    let mut keys: Vec<u8> = chunks.iter().flat_map(|c| replies.filter(c, &mut own)).collect();
    let done = replies.done();
    keys.extend(replies.finish());
    (keys, own, done)
}

#[test]
fn keys_typed_while_the_answers_come_arrive_exactly_and_in_order() {
    // A, Alt-Enter, B, Alt-Backspace, C, Esc, Ctrl-] d, D: each its
    // own read, with answers arriving between them.
    let keys: [&[u8]; 8] = [b"A", b"\x1b\r", b"B", b"\x1b\x7f", b"C", b"\x1b", b"\x1dd", b"D"];
    let answers = answers();
    let mut chunks: Vec<&[u8]> = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        chunks.push(&answers[i]);
        chunks.push(k);
    }
    let (got, own, done) = filtered(&chunks);
    assert_eq!(got, keys.concat());
    assert!(!done);
    assert_eq!(own.palette[7].as_deref(), Some("rgb:07/07/07"));
    // All in one read, the answers last.
    let mut all = keys.concat();
    all.extend(answers.concat());
    let (got, _, done) = filtered(&[&all]);
    assert_eq!(got, keys.concat());
    assert!(done);
}

proptest::proptest! {
    /// Keys (any bytes but the few that end an answer) interleaved
    /// with answers, the whole split anywhere: the keys come out
    /// exactly, in order, and the answers are all taken in.
    #[test]
    fn keys_come_out_exactly_whatever_answers_come_between_them(
        keys in proptest::collection::vec(
            proptest::collection::vec(
                proptest::strategy::Strategy::prop_filter(proptest::prelude::any::<u8>(), "ends an answer", |b| !b"cy\\\x07".contains(b)),
                0..12,
            ),
            0..24,
        ),
        cuts in proptest::collection::vec(proptest::prelude::any::<proptest::sample::Index>(), 0..12),
    ) {
        let answers = answers();
        let mut stream = Vec::new();
        for (i, k) in keys.iter().enumerate() {
            stream.extend(&answers[i * answers.len() / 25]);
            stream.extend(k);
        }
        stream.extend(answers.last().unwrap());
        let mut at: Vec<usize> = cuts.iter().map(|c| c.index(stream.len() + 1)).collect();
        at.push(0);
        at.push(stream.len());
        at.sort_unstable();
        let chunks: Vec<&[u8]> = at.windows(2).map(|w| &stream[w[0]..w[1]]).collect();
        let (got, _, done) = filtered(&chunks);
        proptest::prop_assert_eq!(got, keys.concat());
        proptest::prop_assert!(done);
    }
}

#[test]
fn keys_held_back_mid_sequence_come_back_when_giving_up() {
    let mut own = Own::default();
    let mut replies = Replies::default();
    assert_eq!(replies.filter(b"x\x1b", &mut own), b"x");
    assert!(!replies.answered());
    assert_eq!(replies.finish(), b"\x1b");
    // After the last answer, everything is keys, even something shaped
    // like an answer (the program asked, so it is the program's).
    let mut replies = Replies::default();
    assert_eq!(replies.filter(b"\x1b[?62c\x1b]11;rgb:1/2/3\x07", &mut own), b"\x1b]11;rgb:1/2/3\x07");
    assert_eq!(replies.filter(b"\x1b]4;1;rgb:0/0/0\x07", &mut own), b"\x1b]4;1;rgb:0/0/0\x07");
    assert_eq!(own.colours[1], None);
}

#[test]
fn an_answer_cant_smuggle_a_sequence_into_what_is_put_back() {
    let mut own = Own::default();
    own.reply(&Scan::default().feed(b"\x1b]4;1;rgb:00/00/00 \x08x\x07")[0]);
    own.reply(&Scan::default().feed(b"\x1b]4;2;?\x07")[0]);
    assert_eq!(own.palette[1], None);
    assert_eq!(own.palette[2], None);
}

#[test]
fn the_queries_ask_everything_and_end_with_device_attributes() {
    let q = String::from_utf8(queries()).unwrap();
    assert_eq!(q.matches("\x1b]4;").count(), 256);
    assert!(q.contains("\x1b]12;?\x1b\\") && q.contains("\x1b[?1007$p") && q.contains("\x1bP$q q\x1b\\"));
    assert!(q.ends_with("\x1b[c"));
}
