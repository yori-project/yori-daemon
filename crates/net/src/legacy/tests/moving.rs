//! Moving: every frame on a `yori-move` stream, as it goes there (its
//! length, then the frame), the sizes a frame is held to, and the label a
//! move's token is exported under. 0.1.1 keeps those private: its own module's tests check them against
//! legacy's and capture [`CONSTANTS_FILE`].

use super::{bytes, golden};
use crate::legacy::quic::moving::{Frame, MOST_DATA, MOST_FRAME, TOKEN_LABEL};
use crate::quic::moving::frame::Framed;
use yori_golden::listed;
use yori_golden::{samples_of_variant, variant_names};
use yori_proto::major::Major;

/// Each frame's golden file, under its variant's name.
const GROUP: &str = "moving/Frame";

/// The sizes, as [`constants`] lists them.
pub(crate) const CONSTANTS_FILE: &str = "moving/constants.txt";

#[test]
fn legacy_holds_the_frame_sizes() {
    assert_eq!(String::from_utf8(golden().read(CONSTANTS_FILE)).expect("text"), constants(), "legacy says otherwise");
}

#[tokio::test]
async fn legacy_holds_every_frame() {
    let golden = golden();
    let names = variant_names::<Frame>();
    for (number, name) in names.iter().enumerate() {
        let samples: Vec<Frame> = samples_of_variant(number);
        let file = format!("{GROUP}/{name}.bin");
        let kept = golden.read(&file);
        assert_eq!(written(&samples).await, kept, "{file}: legacy writes otherwise");
        let mut reading = kept.as_slice();
        for sample in samples {
            assert_eq!(Frame::read(&mut reading).await.expect(&file), sample, "{file}: legacy reads otherwise");
        }
        assert!(reading.is_empty(), "{file}: bytes after its frames");
    }
    assert_eq!(golden.names(GROUP).len(), names.len(), "{GROUP} holds files for frames legacy lacks");
}

/// This build writes moving's frames in legacy through legacy's own
/// framing: every frame legacy holds converts to this build's and back
/// unchanged, and this build writes it in legacy's bytes and reads those
/// back to it. Read-only: nothing here writes a golden file.
#[tokio::test]
async fn this_build_writes_every_frame_in_legacys_bytes() {
    let golden = golden();
    for name in variant_names::<Frame>() {
        let file = format!("{GROUP}/{name}.bin");
        let kept = golden.read(&file);
        let own: Vec<Own> = legacy_read(&kept, &file).await.into_iter().map(Own::from).collect();
        let back: Vec<Frame> = own.iter().cloned().map(Frame::from).collect();
        assert_eq!(written(&back).await, kept, "{file}: converts otherwise");
        let mut writing = Framed::new(Vec::new(), Major::Legacy);
        for frame in &own {
            writing.write(frame.clone()).await.expect("writing");
        }
        assert_eq!(writing.stream, kept, "{file}: this build writes otherwise");
        let mut reading = Framed::new(kept.as_slice(), Major::Legacy);
        for frame in &own {
            assert_eq!(reading.read().await.expect(&file).as_ref(), Some(frame), "{file}: reads otherwise");
        }
    }
}

type Own = crate::quic::moving::frame::Frame;

/// Legacy's frames in `bytes`, to their end.
async fn legacy_read(mut bytes: &[u8], file: &str) -> Vec<Frame> {
    let mut read = Vec::new();
    while !bytes.is_empty() {
        read.push(Frame::read(&mut bytes).await.expect(file));
    }
    read
}

/// `frames` as legacy writes them on the stream, one after another.
async fn written(frames: &[Frame]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        frame.write(&mut bytes).await.expect("writing");
    }
    bytes
}

/// Legacy's, as [`CONSTANTS_FILE`] keeps them.
pub(crate) fn constants() -> String {
    listed(&[
        ("MOST_DATA", MOST_DATA.to_string()),
        ("MOST_FRAME", MOST_FRAME.to_string()),
        ("TOKEN_LABEL", bytes(TOKEN_LABEL)),
    ])
}
