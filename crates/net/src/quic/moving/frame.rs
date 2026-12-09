//! What goes on the one stream of a connection that can move from path to
//! path: the bytes
//! of the protocol it carries, cut into frames that say where in it they
//! are, and what each end says of them, so that a new connection on
//! another path can carry on exactly where the old one left off.
//!
//! Each frame is its length (4 bytes, big-endian) and then the frame
//! (postcard, D5). A connection's first stream starts with the protocol's
//! bytes. The stream of each connection that takes its place starts with
//! [`Frame::Resume`] from the end that dialed, answered
//! [`Frame::Resumed`], and then [`Frame::Moved`] from the end that dialed
//! once it carries on there.

use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The most bytes of the protocol one frame carries.
pub(crate) const MOST_DATA: usize = 16 << 10;

/// The most bytes a frame may take: a data frame and its envelope.
const MOST_FRAME: usize = MOST_DATA + 64;

/// Which connection a move is for: exported from the TLS session of the
/// connection it started on, so only its two ends know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Token(pub [u8; 16]);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Frame {
    /// Bytes of the protocol, the first of them at `at` in it. Bytes
    /// sent again after a move come again with where they were: the end
    /// that has them already passes them over.
    Data { at: u64, bytes: Vec<u8> },
    /// How many of the other end's bytes this end has delivered.
    Ack(u64),
    /// No more bytes come from this end: it wrote `at` of them.
    Finish { at: u64 },
    /// First on the stream of a connection that may take the place of
    /// the last, from the end that dialed: the connection it is for, and
    /// which of its moves this is (each later than the last).
    Resume { token: Token, number: u64 },
    /// The answer to [`Frame::Resume`]: how many bytes of the end that
    /// dialed this end has delivered.
    Resumed { delivered: u64 },
    /// From the end that dialed, after [`Frame::Resumed`]: it carries on
    /// here from now on, having delivered `delivered` of the other end's
    /// bytes.
    Moved { delivered: u64 },
}

impl Frame {
    /// Write it to `to`.
    pub(crate) async fn write(&self, to: &mut (impl AsyncWrite + Unpin + ?Sized)) -> std::io::Result<()> {
        let body = postcard::to_stdvec(self).map_err(Error::other)?;
        let len = u32::try_from(body.len()).map_err(Error::other)?;
        let mut framed = Vec::with_capacity(body.len() + 4);
        framed.extend_from_slice(&len.to_be_bytes());
        framed.extend_from_slice(&body);
        to.write_all(&framed).await
    }

    /// The next frame from `from`. An error of [`ErrorKind::InvalidData`]:
    /// the stream carried something that isn't a frame. Any other: the
    /// stream ended or broke.
    pub(crate) async fn read(from: &mut (impl AsyncRead + Unpin + ?Sized)) -> std::io::Result<Frame> {
        let mut len = [0u8; 4];
        from.read_exact(&mut len).await?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MOST_FRAME {
            return Err(Error::new(ErrorKind::InvalidData, format!("a frame of {len} bytes is more than one carries")));
        }
        let mut body = vec![0u8; len];
        from.read_exact(&mut body).await?;
        postcard::from_bytes(&body).map_err(|e| Error::new(ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_read_back_as_written_and_too_big_or_broken_ones_are_refused_as_such() {
        let frames = [
            Frame::Data { at: 3, bytes: vec![7; MOST_DATA] },
            Frame::Ack(1 << 40),
            Frame::Finish { at: 9 },
            Frame::Resume { token: Token([3; 16]), number: 2 },
            Frame::Resumed { delivered: 12 },
            Frame::Moved { delivered: 14 },
        ];
        let mut wire = Vec::new();
        for frame in &frames {
            frame.write(&mut wire).await.unwrap();
        }
        let mut reading = wire.as_slice();
        for frame in &frames {
            assert_eq!(&Frame::read(&mut reading).await.unwrap(), frame);
        }
        let ended = Frame::read(&mut reading).await.unwrap_err();
        assert_eq!(ended.kind(), ErrorKind::UnexpectedEof, "the end of the stream");

        let too_big = (MOST_FRAME as u32 + 1).to_be_bytes();
        assert_eq!(Frame::read(&mut too_big.as_slice()).await.unwrap_err().kind(), ErrorKind::InvalidData);
        let not_a_frame = [0, 0, 0, 2, 0xff, 0xff];
        assert_eq!(Frame::read(&mut not_a_frame.as_slice()).await.unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn release_agrees_with_legacy_on_the_frame_sizes() {
        use crate::legacy::{quic::moving as legacy, tests::moving::CONSTANTS_FILE, tests::moving::constants};
        assert_eq!((MOST_DATA, MOST_FRAME), (legacy::MOST_DATA, legacy::MOST_FRAME), "0.1.1 sizes otherwise");
        crate::legacy::tests::golden().check(CONSTANTS_FILE, constants().as_bytes());
    }
}
