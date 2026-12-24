use super::*;

#[test]
fn every_partial_delimiter_blocks_checked_input_independently_of_open_state() {
    for open in [false, true] {
        for delimiter in [PASTE_START, PASTE_END] {
            for split in 1..delimiter.len() {
                let mut framing = PasteScan { open, tail: vec![] };
                framing.feed(&delimiter[..split]);
                assert!(!framing.idle(), "open={open}, split={split}, delimiter={delimiter:?}");
                framing.feed(&delimiter[split..]);
                assert_eq!(framing.idle(), delimiter == PASTE_END);
            }
        }
    }
}

#[test]
fn chunking_and_unrelated_escape_sequences_do_not_change_framing() {
    let input = b"\x1b[A\x1b\x1b[200~ordinary\x1b\x1b[201~";
    for split in 0..=input.len() {
        let mut framing = PasteScan::default();
        framing.feed(&input[..split]);
        framing.feed(&input[split..]);
        assert!(framing.idle(), "split={split}");
    }
}
