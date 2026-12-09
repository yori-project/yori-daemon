//! Moving: every frame on a `yori-move` stream, as it goes there (its
//! length, then the frame), the sizes a frame is held to, and the label a
//! move's token is exported under. 0.1.1 keeps those private: its own module's tests check them against
//! legacy's and capture [`CONSTANTS_FILE`].

use super::{bytes, golden};
use crate::legacy::quic::moving::{Frame, MOST_DATA, MOST_FRAME, TOKEN_LABEL};
use yori_golden::listed;
use yori_golden::{debug, samples_of_variant, variant_names};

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

#[tokio::test]
async fn release_agrees_on_every_frame() {
    let golden = golden();
    for (number, name) in variant_names::<Frame>().iter().enumerate() {
        let file = format!("{GROUP}/{name}.bin");
        let legacy = written(&samples_of_variant(number)).await;
        let release = release_read(&legacy, &file).await;
        let mut bytes = Vec::new();
        for frame in &release {
            frame.write(&mut bytes).await.expect("writing");
        }
        assert_eq!(bytes, legacy, "{file}: 0.1.1 writes otherwise");
        golden.check(&file, &bytes);
        let release_samples: Vec<ReleaseFrame> = samples_of_variant(number);
        legacy_reads_the_release(&release_samples, &file).await;
    }
}

type ReleaseFrame = crate::quic::moving::frame::Frame;

/// 0.1.1's frames in `bytes`, shown as legacy's are.
async fn release_read(bytes: &[u8], file: &str) -> Vec<ReleaseFrame> {
    let legacy_frames = legacy_read(bytes, file).await;
    let mut reading = bytes;
    let mut read = Vec::new();
    for legacy in legacy_frames {
        let frame = ReleaseFrame::read(&mut reading).await.expect(file);
        assert_eq!(debug(&frame), debug(&legacy), "{file}: 0.1.1 reads legacy's bytes otherwise");
        read.push(frame);
    }
    read
}

/// Legacy reads 0.1.1's own samples to the same frames, and writes them
/// back alike.
async fn legacy_reads_the_release(release: &[ReleaseFrame], file: &str) {
    let mut bytes = Vec::new();
    for frame in release {
        frame.write(&mut bytes).await.expect("writing");
    }
    let read = legacy_read(&bytes, file).await;
    let shown = |frames: &[_]| frames.iter().map(debug).collect::<Vec<_>>();
    assert_eq!(read.iter().map(debug).collect::<Vec<_>>(), shown(release), "{file}: legacy reads 0.1.1's otherwise");
    assert_eq!(written(&read).await, bytes, "{file}: legacy writes 0.1.1's otherwise");
}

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
