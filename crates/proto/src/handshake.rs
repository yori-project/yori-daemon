//! A legacy connection's first two frames: the client's hello and the
//! daemon's greeting, said through the frozen [`legacy`] types.

use crate::{Reader, Role, Writer, legacy, recv_frame, send_frame};
use anyhow::Result;
use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite};

/// A legacy connection's first frame: the protocol version the client
/// speaks and the name its person goes by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// The protocol version the client speaks: [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION).
    pub version: u32,
    /// The name its person goes by in sessions, for others to see; never
    /// an identity or a role.
    pub name: String,
}

/// The daemon's answer to [`Hello`], without a channel: the last frame
/// before channels begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Greeting {
    Welcome(Welcome),
    /// The connection is refused, in words for a person; the daemon then
    /// hangs up.
    Refused(String),
}

/// The connection is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    /// This connection's member id in every session it joins.
    pub client_id: u64,
    /// The most the connection's grant gives (Owner for the machine's
    /// owner), for the client to show; the daemon decides every request
    /// by the grant itself.
    pub role: Role,
    /// What this daemon can do ([`CAPABILITIES`](crate::CAPABILITIES)).
    pub capabilities: Vec<String>,
}

/// Send the first frame of a connection, as legacy says it.
pub async fn send_hello<W: AsyncWrite + Unpin>(w: &mut Writer<W>, hello: &Hello) -> Result<()> {
    send_frame(w, Bytes::from(legacy::encode_hello(&hello.clone().into())?)).await
}

/// A connection's first frame: the client's legacy hello. `None` if it
/// hung up first; an error if the frame isn't a hello.
pub async fn recv_hello<R: AsyncRead + Unpin>(r: &mut Reader<R>) -> Result<Option<Hello>> {
    let Some(frame) = recv_frame(r).await? else { return Ok(None) };
    Ok(Some(legacy::decode_hello(&frame)?.into()))
}

/// A [`Greeting`] as its frame's bytes, as legacy says it.
pub fn encode_greeting(greeting: &Greeting) -> Result<Vec<u8>> {
    legacy::encode_greeting(&greeting.clone().into())
}

/// The [`Greeting`] in a frame, from a daemon of this build or of 0.1.1.
pub fn decode_greeting(frame: &[u8]) -> Result<Greeting> {
    Ok(legacy::decode_greeting(frame)?.into())
}

/// Send the daemon's answer to a hello.
pub async fn send_greeting<W: AsyncWrite + Unpin>(w: &mut Writer<W>, greeting: &Greeting) -> Result<()> {
    send_frame(w, Bytes::from(encode_greeting(greeting)?)).await
}

/// The daemon's answer to a hello, or `None` if it hung up first.
pub async fn recv_greeting<R: AsyncRead + Unpin>(r: &mut Reader<R>) -> Result<Option<Greeting>> {
    match recv_frame(r).await? {
        None => Ok(None),
        Some(frame) => Ok(Some(decode_greeting(&frame)?)),
    }
}

#[cfg(test)]
mod tests;
