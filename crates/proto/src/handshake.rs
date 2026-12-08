//! A connection's first two frames: the client's hello and the daemon's greeting.

use crate::{Reader, Role, Writer, recv_frame, send, send_frame};
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

/// The client's first frame, on every connection: the protocol it speaks
/// and the name its person goes by. Its encoding never changes (variant 0,
/// then the two fields, as `ClientMsg::Hello` was in versions 1 to 3), so a
/// daemon of any build reads which version a client speaks.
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
    /// The daemon doesn't speak the client's version (`protocol 3 is not
    /// supported (this daemon speaks 5)`), or the hello was wrong. It then
    /// hangs up. Encoded as versions 1 to 3 encoded `ServerMsg::Error`
    /// (variant 10, then the text), so a build that old reads it too, and a
    /// build this new reads an older daemon's refusal.
    Refused(String),
}

/// The connection is accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// How [`Hello`] is encoded: variant 0 of an enum, as `ClientMsg::Hello`
/// was in versions 1 to 3.
#[derive(Serialize, Deserialize)]
enum HelloFrame {
    Hello { version: u32, name: String },
}

/// The variant number versions 1 to 3 gave `ServerMsg::Error`, which a
/// refusal keeps.
const REFUSED: u8 = 10;

/// Send the first frame of a connection.
pub async fn send_hello<W: AsyncWrite + Unpin>(w: &mut Writer<W>, hello: &Hello) -> Result<()> {
    send(w, &HelloFrame::Hello { version: hello.version, name: hello.name.clone() }).await
}

/// A connection's first frame: the client's hello. `None` if it hung up
/// first; an error if the frame isn't a hello.
pub async fn recv_hello<R: AsyncRead + Unpin>(r: &mut Reader<R>) -> Result<Option<Hello>> {
    let Some(frame) = recv_frame(r).await? else { return Ok(None) };
    match postcard::from_bytes::<HelloFrame>(&frame) {
        Ok(HelloFrame::Hello { version, name }) => Ok(Some(Hello { version, name })),
        Err(_) => bail!("the client didn't start with Hello"),
    }
}

/// A [`Greeting`] as its frame's bytes.
pub fn encode_greeting(greeting: &Greeting) -> Result<Vec<u8>> {
    let (tag, body) = match greeting {
        Greeting::Welcome(w) => (0, postcard::to_stdvec(w)),
        Greeting::Refused(why) => (REFUSED, postcard::to_stdvec(why)),
    };
    let mut frame = vec![tag];
    frame.extend(body.context("encoding the greeting")?);
    Ok(frame)
}

/// The [`Greeting`] in a frame, from a daemon of this build or an older one.
pub fn decode_greeting(frame: &[u8]) -> Result<Greeting> {
    match frame.split_first() {
        Some((0, rest)) => Ok(Greeting::Welcome(postcard::from_bytes(rest).context("decoding the welcome")?)),
        Some((&REFUSED, rest)) => Ok(Greeting::Refused(postcard::from_bytes(rest).context("decoding the refusal")?)),
        _ => bail!("the daemon didn't answer the hello"),
    }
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
