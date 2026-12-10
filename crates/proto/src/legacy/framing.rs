//! Frames on a client connection: each its length, then its body; after
//! the greeting, a body is a channel, then a message.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The client protocol version 0.1.1 speaks, said in its hello: legacy's
/// only one.
pub const PROTOCOL_VERSION: u32 = 39;

/// The largest frame either side accepts, after its big-endian `u32`
/// length.
pub const MAX_FRAME: usize = 16 << 20;

/// How many bytes a frame's length takes, before its body: a big-endian
/// `u32`.
pub const LENGTH_BYTES: usize = 4;

/// The most terminal channels a connection may have open at once,
/// numbered 1 to this; channel 0 is always there besides them.
pub const MAX_CHANNELS: u16 = 256;

/// `msg` on `channel`, as a frame's bytes: the channel (a postcard
/// varint), then the message.
pub fn encode_on<T: Serialize>(channel: u16, msg: &T) -> Result<Vec<u8>> {
    if channel > MAX_CHANNELS {
        bail!("there is no channel {channel}: channels go up to {MAX_CHANNELS}");
    }
    let frame = postcard::to_stdvec(&channel).context("encoding a channel")?;
    postcard::to_extend(msg, frame).context("encoding a message")
}

/// The channel and message in a frame. Refused: a channel above
/// [`MAX_CHANNELS`], a message that doesn't decode, or bytes after it.
pub fn decode_on<T: DeserializeOwned>(frame: &[u8]) -> Result<(u16, T)> {
    let (channel, rest) = postcard::take_from_bytes::<u16>(frame).context("decoding a channel")?;
    if channel > MAX_CHANNELS {
        bail!("there is no channel {channel}: channels go up to {MAX_CHANNELS}");
    }
    let (msg, rest) = postcard::take_from_bytes::<T>(rest).context("decoding a message")?;
    if !rest.is_empty() {
        bail!("{} bytes after the message on channel {channel}", rest.len());
    }
    Ok((channel, msg))
}

/// `body` as a client connection's frame: its length, then it. Refused
/// past [`MAX_FRAME`].
pub fn frame(body: &[u8]) -> Result<Vec<u8>> {
    frame_within(body, MAX_FRAME)
}

/// The body of the client connection's frame that `bytes` start with,
/// and the bytes after it. Refused: a length past [`MAX_FRAME`], or fewer
/// bytes than it says.
pub fn unframe(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    unframe_within(bytes, MAX_FRAME)
}

/// `body` as a frame of a connection whose frames are at most `max`.
pub(super) fn frame_within(body: &[u8], max: usize) -> Result<Vec<u8>> {
    if body.len() > max {
        bail!("a frame of {} bytes is past the most, {max}", body.len());
    }
    let length = u32::try_from(body.len()).context("a frame's length")?;
    Ok([&length.to_be_bytes()[..], body].concat())
}

/// The body of the frame `bytes` start with, on a connection whose
/// frames are at most `max`, and the bytes after it.
pub(super) fn unframe_within(bytes: &[u8], max: usize) -> Result<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<LENGTH_BYTES>().context("a frame's length")?;
    let length = u32::from_be_bytes(*length) as usize;
    if length > max {
        bail!("a frame of {length} bytes is past the most, {max}");
    }
    if rest.len() < length {
        bail!("a frame of {length} bytes with {} of them", rest.len());
    }
    Ok(rest.split_at(length))
}
