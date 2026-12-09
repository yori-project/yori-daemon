//! Frames on a connection: their bytes, their channels, and each peer's shape.

use crate::{ClientMsg, MAX_CHANNELS, MAX_FRAME, ServerMsg, shape};
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec, LengthDelimitedCodecError};

pub type Reader<R> = FramedRead<R, LengthDelimitedCodec>;
pub type Writer<W> = FramedWrite<W, LengthDelimitedCodec>;

pub(crate) fn codec(max: usize) -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder().max_frame_length(max).new_codec()
}

/// Frames of at most [`MAX_FRAME`]: a longer one is an error, refused from
/// its length alone, before anything is read into memory for it.
pub fn reader<R: AsyncRead>(r: R) -> Reader<R> {
    FramedRead::new(r, codec(MAX_FRAME))
}

pub fn writer<W: AsyncWrite>(w: W) -> Writer<W> {
    FramedWrite::new(w, codec(MAX_FRAME))
}

/// Send one frame of bytes as they are.
pub async fn send_frame<W: AsyncWrite + Unpin>(w: &mut Writer<W>, frame: Bytes) -> Result<()> {
    w.send(frame).await.context("sending a message")
}

/// The next frame's bytes, or `None` when the other side closed the
/// connection. Cancel-safe: usable in `select!`.
pub async fn recv_frame<R: AsyncRead + Unpin>(r: &mut Reader<R>) -> Result<Option<Bytes>> {
    match r.next().await {
        None => Ok(None),
        Some(frame) => Ok(Some(frame.context("reading a message")?.freeze())),
    }
}

/// The next frame, held to `most` bytes for it alone (a connection's
/// first, before anything is known of its peer): [`Bounded::TooLong`] if
/// its length says more, refused before anything is read for it; `None`
/// when the other side closed the connection.
pub async fn recv_frame_within<R: AsyncRead + Unpin>(r: &mut Reader<R>, most: usize) -> Result<Option<Bounded>> {
    let usual = r.decoder().max_frame_length();
    r.decoder_mut().set_max_frame_length(most);
    let next = r.next().await;
    r.decoder_mut().set_max_frame_length(usual);
    match next {
        None => Ok(None),
        Some(Ok(frame)) => Ok(Some(Bounded::Frame(frame.freeze()))),
        Some(Err(e)) if e.get_ref().is_some_and(|inner| inner.is::<LengthDelimitedCodecError>()) => {
            Ok(Some(Bounded::TooLong))
        }
        Some(Err(e)) => Err(e).context("reading a message"),
    }
}

/// A frame read within a bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bounded {
    Frame(Bytes),
    /// Its length was past the bound.
    TooLong,
}

/// Send `msg` in a frame of its own, without a channel: the holder
/// protocol's frames.
pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(w: &mut Writer<W>, msg: &T) -> Result<()> {
    let bytes = postcard::to_stdvec(msg).context("encoding a message")?;
    send_frame(w, Bytes::from(bytes)).await
}

/// The next message sent with [`send`], or `None` when the other side
/// closed the connection. Cancel-safe: usable in `select!`.
pub async fn recv<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut Reader<R>) -> Result<Option<T>> {
    match recv_frame(r).await? {
        None => Ok(None),
        Some(frame) => Ok(Some(postcard::from_bytes(&frame).context("decoding a message")?)),
    }
}

/// `msg` on `channel`, as a frame's bytes: the channel (a postcard varint),
/// then the message.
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
    let (channel, rest) = take_channel(frame)?;
    Ok((channel, decode_whole(rest, channel)?))
}

fn take_channel(frame: &[u8]) -> Result<(u16, &[u8])> {
    let (channel, rest) = postcard::take_from_bytes::<u16>(frame).context("decoding a channel")?;
    if channel > MAX_CHANNELS {
        bail!("there is no channel {channel}: channels go up to {MAX_CHANNELS}");
    }
    Ok((channel, rest))
}

fn decode_whole<T: DeserializeOwned>(bytes: &[u8], channel: u16) -> Result<T> {
    let (msg, rest) = postcard::take_from_bytes::<T>(bytes).context("decoding a message")?;
    if !rest.is_empty() {
        bail!("{} bytes after the message on channel {channel}", rest.len());
    }
    Ok(msg)
}

/// `msg` on `channel` as a frame's bytes for a client that said hello in
/// `version`: as [`encode_on`], but every field appended since that
/// version left out ([`shape`]), so a client of an older version still
/// reads who is here and who drives, its sessions and its invites
/// (protocol.md, Rules for changing the protocol). A message added since that
/// version is the caller's to keep from it ([`ServerMsg::since`]).
pub fn encode_server_on(channel: u16, msg: &ServerMsg, version: u32) -> Result<Vec<u8>> {
    shape::with_peer(version, || encode_on(channel, msg))
}

/// The channel and message in a frame from a daemon that speaks `version`:
/// as [`decode_on`], read in that version's shape, what it doesn't send
/// (`asking` before 18, `looking` before 16, `you` before 20 …) its default.
pub fn decode_server_on(frame: &[u8], version: u32) -> Result<(u16, ServerMsg)> {
    shape::with_peer(version, || decode_on(frame))
}

/// `msg` on `channel` as a frame's bytes for a daemon that speaks
/// `version`: as [`encode_on`], but every field appended since that
/// version left out ([`shape`]), so an older daemon reads a `Create`, a
/// `Start` or a `MachineAdd` as it always did.
pub fn encode_client_on(channel: u16, msg: &ClientMsg, version: u32) -> Result<Vec<u8>> {
    shape::with_peer(version, || encode_on(channel, msg))
}

/// The channel and message in a frame from a client that said hello in
/// `version`: as [`decode_on`], read in that version's shape, what an
/// older client doesn't send its default.
pub fn decode_client_on(frame: &[u8], version: u32) -> Result<(u16, ClientMsg)> {
    shape::with_peer(version, || decode_on(frame))
}

/// Send `msg` on `channel` to a daemon that speaks `version`
/// ([`encode_client_on`]).
pub async fn send_client_on<W: AsyncWrite + Unpin>(
    w: &mut Writer<W>,
    channel: u16,
    msg: &ClientMsg,
    version: u32,
) -> Result<()> {
    send_frame(w, Bytes::from(encode_client_on(channel, msg, version)?)).await
}

/// Send `msg` on `channel` to a client that said hello in `version`
/// ([`encode_server_on`]).
pub async fn send_server_on<W: AsyncWrite + Unpin>(
    w: &mut Writer<W>,
    channel: u16,
    msg: &ServerMsg,
    version: u32,
) -> Result<()> {
    send_frame(w, Bytes::from(encode_server_on(channel, msg, version)?)).await
}

/// Send `msg` on `channel`.
pub async fn send_on<W: AsyncWrite + Unpin, T: Serialize>(w: &mut Writer<W>, channel: u16, msg: &T) -> Result<()> {
    send_frame(w, Bytes::from(encode_on(channel, msg)?)).await
}

/// The next channel and message, or `None` when the other side closed the
/// connection. Cancel-safe: usable in `select!`.
pub async fn recv_on<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut Reader<R>) -> Result<Option<(u16, T)>> {
    match recv_frame(r).await? {
        None => Ok(None),
        Some(frame) => Ok(Some(decode_on(&frame)?)),
    }
}
