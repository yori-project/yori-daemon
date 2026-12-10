//! How a client's connection says and reads its frames, in the major it
//! settled on: major 1 with a daemon of this build, legacy with one of
//! 0.1.1. On a machine's socket the preamble settles it; across the
//! network, the protocol name the connection agreed on.

use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::m1::{self, Told};
use yori_proto::major::{Major, SPOKEN_AFTER_LEGACY};
use yori_proto::settle::dial::{Settled, settle};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};

/// A connection to a daemon, its major settled, nothing said on it yet.
pub(crate) struct Opened<R, W> {
    pub rd: proto::Reader<R>,
    pub wr: proto::Writer<W>,
    pub major: Major,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Opened<R, W> {
    /// `(r, w)`, whose major the connection itself settled (across the
    /// network, by its protocol name).
    pub fn agreed((r, w): (R, W), major: Major) -> Opened<R, W> {
        Opened { rd: proto::reader(r), wr: proto::writer(w), major }
    }

    /// A connection `connect` makes, its major settled by the preamble
    /// within `within`: a daemon of 0.1.1 answers none, and `connect` is
    /// asked for another connection, for legacy.
    pub async fn settled<Connect, Fut>(connect: Connect, within: Duration) -> Result<Opened<R, W>>
    where
        Connect: FnMut() -> Fut,
        Fut: Future<Output = std::io::Result<(R, W)>>,
    {
        let settled = tokio::time::timeout(within, settle(connect, SPOKEN_AFTER_LEGACY))
            .await
            .with_context(|| format!("no answer to the preamble after {}", super::secs(within)))?;
        match settled.context("settling the protocol major")? {
            Settled::Major { major, rd, wr } => Ok(Opened { rd, wr, major }),
            Settled::Legacy { rd, wr } => Ok(Opened { rd, wr, major: Major::Legacy }),
            Settled::Refused(why) => bail!("the daemon refused this client's majors: {why}"),
        }
    }
}

/// What the daemon's welcome said: the connection's member id, and what
/// the daemon can do.
pub(super) struct Welcomed {
    pub id: u64,
    pub capabilities: Vec<String>,
}

/// Say hello on `opened` as `name`, in its major, and read the daemon's
/// greeting, within `within`. (Its role there is what the grant gives at
/// most: Viewer for a grant of no sessions yet. The harness knows what it
/// granted.)
pub(super) async fn greet<R, W>(opened: &mut Opened<R, W>, name: &str, within: Duration) -> Result<Welcomed>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let greeted = async {
        match opened.major {
            Major::Legacy => greeted_in_legacy(opened, name).await,
            Major::One => greeted_in_major_one(opened, name).await,
        }
    };
    let greeting = tokio::time::timeout(within, greeted)
        .await
        .with_context(|| format!("no welcome from the daemon after {}", super::secs(within)))??;
    match greeting {
        Some(Ok(welcomed)) => Ok(welcomed),
        Some(Err(why)) => bail!("the daemon turned {name} away: {why}"),
        None => bail!("the daemon hung up on {name}"),
    }
}

/// The daemon's greeting in legacy: welcomed, or its refusal's words;
/// `None` if it hung up.
async fn greeted_in_legacy<R, W>(opened: &mut Opened<R, W>, name: &str) -> Result<Option<Result<Welcomed, String>>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    proto::send_hello(&mut opened.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await?;
    Ok(proto::recv_greeting(&mut opened.rd).await?.map(|greeting| match greeting {
        Greeting::Welcome(w) => Ok(Welcomed { id: w.client_id, capabilities: w.capabilities }),
        Greeting::Refused(why) => Err(why),
    }))
}

/// The daemon's greeting in major 1, as [`greeted_in_legacy`].
async fn greeted_in_major_one<R, W>(opened: &mut Opened<R, W>, name: &str) -> Result<Option<Result<Welcomed, String>>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let hello = m1::Hello { name: name.into(), capabilities: reads() };
    proto::send_frame(&mut opened.wr, Bytes::from(m1::encode_hello(&hello))).await?;
    let Some(frame) = proto::recv_frame(&mut opened.rd).await? else { return Ok(None) };
    Ok(Some(match m1::decode_greeting(&frame)? {
        m1::Greeting::Welcome(w) => Ok(Welcomed { id: w.client_id, capabilities: w.capabilities }),
        m1::Greeting::Refused(why) => Err(why),
    }))
}

/// What the harness's client says it reads in major 1's hello: every
/// capability of the client protocol, as it takes in every message a
/// daemon sends it.
fn reads() -> Vec<String> {
    proto::capability::CLIENT_PROTOCOL.iter().map(|c| c.to_string()).collect()
}

/// `msg` on `channel`, as a connection in `major` says it.
pub(super) fn frame(major: Major, channel: u16, msg: &ClientMsg) -> Result<Bytes> {
    let frame = match major {
        Major::Legacy => proto::encode_on(channel, msg)?,
        Major::One => {
            m1::encode_client(channel, msg).with_context(|| format!("{} isn't said in major 1", msg.kind()))?
        }
    };
    Ok(Bytes::from(frame))
}

/// The message in `frame`, and its channel, as a connection in `major`
/// reads it. In major 1 a request the daemon refused by itself, or
/// doesn't know, is that request's `Error`, as it would be in legacy;
/// anything else this harness can't read is an error, which ends the
/// connection, so a scenario never passes over it.
pub(super) fn read(major: Major, frame: &[u8]) -> Result<(u16, ServerMsg)> {
    if major == Major::Legacy {
        return proto::decode_on(frame);
    }
    match m1::decode_told(frame)? {
        Told::Message { channel, msg } => Ok((channel, msg)),
        Told::Refused(r) => Ok((0, ServerMsg::Error { id: Some(r.id), message: r.why })),
        Told::Unsupported(u) => {
            let message = format!("the daemon doesn't know this request (field {})", u.field);
            Ok((0, ServerMsg::Error { id: Some(u.id), message }))
        }
        other => bail!("the daemon said what this client can't read: {other:?}"),
    }
}
