//! What goes on the one stream of a connection that can move from path to
//! path: the bytes
//! of the protocol it carries, cut into frames that say where in it they
//! are, and what each end says of them, so that a new connection on
//! another path can carry on exactly where the old one left off.
//!
//! Each frame is its length (4 bytes, big-endian) and then the frame, in
//! the protocol major its connection's name settled ([`Framed`]): major
//! 1's `MoveFrame` ([`m1`]) on `yori-movable/1` and `yori-move/1`, legacy's
//! frozen frames on `yori-movable` and `yori-move`. A move may settle
//! another major than the connection it carries on began in: each
//! connection's frames are in its own, and the protocol's bytes inside
//! them stay in theirs. A connection's first stream starts with the
//! protocol's bytes. The stream of each connection that takes its place
//! starts with [`Frame::Resume`] from the end that dialed, answered
//! [`Frame::Resumed`], and then [`Frame::Moved`] from the end that dialed
//! once it carries on there.

mod m1;

use crate::legacy::quic::moving::Frame as Legacy;
use std::io::{Error, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use yori_proto::major::Major;

/// The most bytes of the protocol one frame carries.
pub(crate) const MOST_DATA: usize = 16 << 10;

/// The most bytes a frame may take: a data frame and its envelope.
const MOST_FRAME: usize = MOST_DATA + 64;

/// Which connection a move is for: exported from the TLS session of the
/// connection it started on, so only its two ends know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Token(pub [u8; 16]);

#[derive(Clone, Debug, PartialEq, Eq)]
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

/// One half of a stream of frames, in the major its connection settled.
pub(crate) struct Framed<S> {
    pub stream: S,
    pub major: Major,
}

impl<S> Framed<S> {
    pub(crate) fn new(stream: S, major: Major) -> Framed<S> {
        Framed { stream, major }
    }
}

impl<S: AsyncWrite + Unpin> Framed<S> {
    /// Write `frame`, taken whole so its bytes are encoded without a copy.
    pub(crate) async fn write(&mut self, frame: Frame) -> std::io::Result<()> {
        let body = match self.major {
            Major::Legacy => return Legacy::from(frame).write(&mut self.stream).await,
            Major::One => m1::encode(frame),
        };
        let len = u32::try_from(body.len()).map_err(Error::other)?;
        let mut framed = Vec::with_capacity(body.len() + 4);
        framed.extend_from_slice(&len.to_be_bytes());
        framed.extend_from_slice(&body);
        self.stream.write_all(&framed).await
    }
}

impl<S: AsyncRead + Unpin> Framed<S> {
    /// The next frame. `None`: a frame of a kind a later release of the
    /// major added, which this build passes over. An error of
    /// [`ErrorKind::InvalidData`]: the stream carried something that isn't
    /// a frame. Any other: the stream ended or broke.
    pub(crate) async fn read(&mut self) -> std::io::Result<Option<Frame>> {
        if self.major == Major::Legacy {
            return Ok(Some(Legacy::read(&mut self.stream).await?.into()));
        }
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len).await?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MOST_FRAME {
            return Err(Error::new(ErrorKind::InvalidData, format!("a frame of {len} bytes is more than one carries")));
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body).await?;
        m1::decode(&body)
    }
}

#[cfg(test)]
mod tests;
