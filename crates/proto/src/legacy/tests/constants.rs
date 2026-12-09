//! The numbers both ends of 0.1.1's connections must agree on, which no
//! message's bytes show: the versions, how big a frame may be and how its
//! length is written, the channels, and the credit a terminal's channel
//! is given.

use super::golden;
use crate::legacy::{self, holder};
use std::io::Cursor;
use yori_golden::listed;

const CONSTANTS_FILE: &str = "constants.txt";

#[test]
fn legacy_holds_the_constants() {
    assert_eq!(constants(), String::from_utf8(golden().read(CONSTANTS_FILE)).expect("text"));
}

#[test]
fn legacy_refuses_a_frame_past_the_most() {
    for (most, frame, unframe) in legacy_framings() {
        assert!(frame(&vec![0; most + 1]).is_err(), "a frame past {most} bytes is made");
        assert!(unframe(&length_of(most + 1)).is_err(), "a frame past {most} bytes is read");
        let body = vec![7; most];
        let framed = frame(&body).expect("a frame of the most");
        assert_eq!(unframe(&framed).expect("a frame of the most"), (&body[..], &[][..]));
    }
}

#[test]
fn release_agrees_on_the_constants() {
    let release = [
        crate::PROTOCOL_VERSION,
        crate::MAX_CHANNELS.into(),
        crate::CHANNEL_CREDIT,
        crate::holder::GENERATION,
        crate::holder::REVISION,
    ];
    let legacy = [
        legacy::PROTOCOL_VERSION,
        legacy::MAX_CHANNELS.into(),
        legacy::CHANNEL_CREDIT,
        holder::GENERATION,
        holder::REVISION,
    ];
    assert_eq!(release, legacy, "0.1.1 numbers otherwise");
    let sizes = [crate::MAX_FRAME, crate::holder::MAX_FRAME, crate::MESSAGE_CREDIT];
    assert_eq!(sizes, [legacy::MAX_FRAME, holder::MAX_FRAME, legacy::MESSAGE_CREDIT], "0.1.1 sizes otherwise");
    for bytes in CREDITED {
        assert_eq!(crate::credit_for(bytes), legacy::credit_for(bytes), "0.1.1 credits {bytes} bytes otherwise");
    }
    golden().check(CONSTANTS_FILE, constants().as_bytes());
}

#[tokio::test]
async fn release_refuses_a_frame_past_the_most() {
    use futures_util::{SinkExt as _, StreamExt as _};
    for (most, writer, reader) in release_framings() {
        let past = bytes::Bytes::from(vec![0; most + 1]);
        assert!(writer(Vec::new()).send(past).await.is_err(), "a frame past {most} bytes is sent");
        let past = length_of(most + 1);
        assert!(reader(Cursor::new(past)).next().await.expect("a frame").is_err(), "a frame past {most} bytes is read");
        let framed = [&length_of(most)[..], &vec![7; most]].concat();
        let read = reader(Cursor::new(framed)).next().await.expect("a frame").expect("a frame of the most");
        assert_eq!(read.len(), most);
    }
}

/// How many bytes `credit_for` is checked at: none, some, and so many it
/// would overflow.
const CREDITED: [usize; 3] = [0, 1000, usize::MAX];

/// Legacy's constants as the golden text file keeps them.
fn constants() -> String {
    let mut constants = vec![
        ("PROTOCOL_VERSION", legacy::PROTOCOL_VERSION.to_string()),
        ("LENGTH_BYTES", legacy::LENGTH_BYTES.to_string()),
        ("MAX_FRAME", legacy::MAX_FRAME.to_string()),
        ("MAX_CHANNELS", legacy::MAX_CHANNELS.to_string()),
        ("CHANNEL_CREDIT", legacy::CHANNEL_CREDIT.to_string()),
        ("MESSAGE_CREDIT", legacy::MESSAGE_CREDIT.to_string()),
        ("holder::GENERATION", holder::GENERATION.to_string()),
        ("holder::REVISION", holder::REVISION.to_string()),
        ("holder::MAX_FRAME", holder::MAX_FRAME.to_string()),
    ];
    let credits = CREDITED.map(|bytes| (format!("credit_for({bytes})"), legacy::credit_for(bytes).to_string()));
    constants.extend(credits.iter().map(|(name, credit)| (name.as_str(), credit.clone())));
    listed(&constants)
}

/// Legacy's client and holder framings, each with its most.
type Framing = (usize, fn(&[u8]) -> anyhow::Result<Vec<u8>>, fn(&[u8]) -> anyhow::Result<(&[u8], &[u8])>);

fn legacy_framings() -> [Framing; 2] {
    [(legacy::MAX_FRAME, legacy::frame, legacy::unframe), (holder::MAX_FRAME, holder::frame, holder::unframe)]
}

/// 0.1.1's own client and holder framings, each with its most.
type ReleaseFraming =
    (usize, fn(Vec<u8>) -> crate::Writer<Vec<u8>>, fn(Cursor<Vec<u8>>) -> crate::Reader<Cursor<Vec<u8>>>);

fn release_framings() -> [ReleaseFraming; 2] {
    [
        (crate::MAX_FRAME, crate::writer, crate::reader),
        (crate::holder::MAX_FRAME, crate::holder::writer, crate::holder::reader),
    ]
}

/// A frame's length `length`, as its first bytes.
fn length_of(length: usize) -> Vec<u8> {
    u32::try_from(length).expect("a frame's length").to_be_bytes().to_vec()
}
