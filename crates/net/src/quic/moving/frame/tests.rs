//! Frames in each major: each way, where a stream ends or breaks, the
//! golden bytes major 1 writes (`golden/0.1.2/move-m1/`), which every
//! later release of the major must read alike, and what is passed over or
//! refused.

use super::*;
use crate::wire::yori::r#move::m1 as wire;
use prost::Message as _;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/move-m1"))
}

/// Every kind of frame, each with its file of major 1's bytes.
fn every_frame() -> [(&'static str, Frame); 6] {
    [
        ("data.bin", Frame::Data { at: 3, bytes: b"carried bytes".to_vec() }),
        ("ack.bin", Frame::Ack(1 << 40)),
        ("finish.bin", Frame::Finish { at: 9 }),
        ("resume.bin", Frame::Resume { token: Token([3; 16]), number: 2 }),
        ("resumed.bin", Frame::Resumed { delivered: 12 }),
        ("moved.bin", Frame::Moved { delivered: 14 }),
    ]
}

#[tokio::test]
async fn frames_read_back_as_written_and_too_big_or_broken_ones_are_refused_as_such() {
    for major in [Major::Legacy, Major::One] {
        let mut frames: Vec<Frame> = every_frame().into_iter().map(|(_, frame)| frame).collect();
        frames.push(Frame::Data { at: 3, bytes: vec![7; MOST_DATA] });
        let mut writing = Framed::new(Vec::new(), major);
        for frame in &frames {
            writing.write(frame.clone()).await.unwrap();
        }
        let mut reading = Framed::new(writing.stream.as_slice(), major);
        for frame in &frames {
            assert_eq!(reading.read().await.unwrap().as_ref(), Some(frame), "{major:?}");
        }
        let ended = reading.read().await.unwrap_err();
        assert_eq!(ended.kind(), ErrorKind::UnexpectedEof, "{major:?}: the end of the stream");

        let too_big = (MOST_FRAME as u32 + 1).to_be_bytes();
        assert_eq!(read_from(&too_big, major).await.unwrap_err().kind(), ErrorKind::InvalidData, "{major:?}");
        let not_a_frame = [0, 0, 0, 2, 0xff, 0xff];
        assert_eq!(read_from(&not_a_frame, major).await.unwrap_err().kind(), ErrorKind::InvalidData, "{major:?}");
    }
}

#[tokio::test]
async fn every_frame_of_major_1_holds_its_golden_bytes() {
    let golden = golden();
    for (file, frame) in every_frame() {
        let mut writing = Framed::new(Vec::new(), Major::One);
        writing.write(frame.clone()).await.unwrap();
        golden.check(file, &writing.stream);
        assert_eq!(read_from(&golden.read(file), Major::One).await.unwrap(), Some(frame), "{file}");
    }
    assert_eq!(golden.names("").len(), every_frame().len(), "a golden file no frame writes");
}

#[tokio::test]
async fn a_frame_of_a_kind_a_later_release_added_is_passed_over() {
    // A case of the `oneof` this build lacks: field 40, two bytes.
    let later = framed(&[0xc2, 0x02, 2, 8, 1]);
    assert_eq!(read_from(&later, Major::One).await.unwrap(), None);
}

#[tokio::test]
async fn a_data_frame_past_the_most_or_a_token_of_the_wrong_size_is_refused() {
    let data = wire::move_frame::Frame::Data(wire::Data { at: 0, bytes: vec![7; MOST_DATA + 1] });
    let token = wire::move_frame::Frame::Resume(wire::Resume { token: vec![3; 15], number: 1 });
    for case in [data, token] {
        let body = wire::MoveFrame { frame: Some(case) }.encode_to_vec();
        let refused = read_from(&framed(&body), Major::One).await.unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidData, "{refused}");
    }
}

#[test]
fn release_agrees_with_legacy_on_the_frame_sizes() {
    use crate::legacy::{quic::moving as legacy, tests::moving::CONSTANTS_FILE, tests::moving::constants};
    assert_eq!((MOST_DATA, MOST_FRAME), (legacy::MOST_DATA, legacy::MOST_FRAME), "0.1.1 sizes otherwise");
    crate::legacy::tests::golden().check(CONSTANTS_FILE, constants().as_bytes());
}

/// The first frame read from `bytes` in `major`.
async fn read_from(bytes: &[u8], major: Major) -> std::io::Result<Option<Frame>> {
    Framed::new(bytes, major).read().await
}

/// `body` in a frame of major 1: its length first.
fn framed(body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32).to_be_bytes()[..], body].concat()
}
