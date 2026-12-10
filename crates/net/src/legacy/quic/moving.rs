//! The frames on the one stream of a connection that can move from path
//! to path (`yori-move`): each its length (4 bytes, big-endian) and then
//! the frame (postcard).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The most bytes of the protocol one frame carries.
pub const MOST_DATA: usize = 16 << 10;

/// The most bytes a frame may take: a data frame and its envelope.
pub const MOST_FRAME: usize = MOST_DATA + 64;

/// The label a connection's move [`Token`] is exported from its TLS
/// session under (16 bytes).
#[cfg(test)]
pub const TOKEN_LABEL: &[u8] = b"EXPORTER-yori-move";

/// Which connection a move is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Token(pub [u8; 16]);

/// One frame on a movable connection's stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    Data { at: u64, bytes: Vec<u8> },
    Ack(u64),
    Finish { at: u64 },
    Resume { token: Token, number: u64 },
    Resumed { delivered: u64 },
    Moved { delivered: u64 },
}

impl Frame {
    /// Write it to `to`.
    pub async fn write(&self, to: &mut (impl AsyncWrite + Unpin + ?Sized)) -> std::io::Result<()> {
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
    pub async fn read(from: &mut (impl AsyncRead + Unpin + ?Sized)) -> std::io::Result<Frame> {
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
