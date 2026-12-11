//! A connection's opening: the major it settles on (by its preamble on
//! this machine's socket, by its protocol name over the network) and the
//! hello it says in it; and refusing it, in that major.

use crate::speech::Speech;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use yori_proto::major::{Major, Majors};
use yori_proto::settle::answer::{Answer, answer_to, encode_answer};
use yori_proto::settle::opening::{Opening, read_opening};
use yori_proto::{self as proto, Bounded, m1};

/// How a connection's major is settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settling {
    /// By its first bytes: a preamble, answered here, or a legacy hello.
    /// This machine's socket, and a transport a test gives.
    ByPreamble,
    /// Already, by the transport: the protocol name the connection agreed
    /// on over the network.
    Agreed(Major),
}

/// A connection that said hello, in the major it settled on.
pub(crate) enum Opened<R, W> {
    Legacy { rd: proto::Reader<R>, wr: proto::Writer<W>, hello: proto::Hello },
    One { rd: proto::Reader<R>, wr: proto::Writer<W>, hello: m1::Hello },
}

/// Settle `r` and `w`'s major as `settling` says and read its hello:
/// `None` if it closed before saying one. A preamble sharing no major
/// with this build, or malformed, is answered with a refusal saying which
/// side to update, and is an error.
pub(crate) async fn open<R, W>(r: R, mut w: W, settling: Settling) -> Result<Option<Opened<R, W>>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    match settling {
        Settling::Agreed(major) => settled(r, w, major).await,
        Settling::ByPreamble => match read_opening(r).await? {
            None => Ok(None),
            Some(Opening::Legacy(rd)) => legacy(rd, proto::writer(w)).await,
            Some(Opening::Preamble { offered, r }) => {
                let major = answer_preamble(&mut w, offered).await?;
                settled(r, w, major).await
            }
        },
    }
}

/// Answer a preamble offering `offered` on `w`: the major chosen, or the
/// refusal, which ends the connection.
async fn answer_preamble<W: AsyncWrite + Unpin>(w: &mut W, offered: Majors) -> Result<Major> {
    let answer = answer_to(offered);
    w.write_all(&encode_answer(&answer)).await.context("answering the preamble")?;
    match answer {
        Answer::Chosen(number) => Major::numbered(number).context("a major this release doesn't speak was chosen"),
        Answer::Refused(why) => bail!("refused a preamble: {why}"),
    }
}

/// The hello of a connection settled on `major`.
async fn settled<R, W>(r: R, w: W, major: Major) -> Result<Option<Opened<R, W>>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (rd, wr) = (proto::reader(r), proto::writer(w));
    match major {
        Major::Legacy => legacy(rd, wr).await,
        Major::One => one(rd, wr).await,
    }
}

async fn legacy<R, W>(mut rd: proto::Reader<R>, wr: proto::Writer<W>) -> Result<Option<Opened<R, W>>>
where
    R: AsyncRead + Unpin,
{
    let Some(hello) = proto::recv_hello(&mut rd).await? else { return Ok(None) };
    Ok(Some(Opened::Legacy { rd, wr, hello }))
}

/// Major 1's hello, held to [`m1::MAX_HELLO`] bytes before it is
/// decoded: a longer one is refused, saying so, and is an error.
async fn one<R, W>(mut rd: proto::Reader<R>, mut wr: proto::Writer<W>) -> Result<Option<Opened<R, W>>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let frame = match proto::recv_frame_within(&mut rd, m1::MAX_HELLO).await? {
        None => return Ok(None),
        Some(Bounded::Frame(frame)) => frame,
        Some(Bounded::TooLong) => {
            let why = format!("a hello is at most {} bytes", m1::MAX_HELLO);
            let refusal = m1::encode_greeting(&m1::Greeting::Refused(why.clone()));
            proto::send_frame(&mut wr, Bytes::from(refusal)).await?;
            bail!(why);
        }
    };
    let hello = m1::decode_hello(&frame)?;
    Ok(Some(Opened::One { rd, wr, hello }))
}

impl<R, W: AsyncWrite + Unpin> Opened<R, W> {
    /// The name its hello says its person goes by.
    pub(crate) fn name(&self) -> &str {
        match self {
            Opened::Legacy { hello, .. } => &hello.name,
            Opened::One { hello, .. } => &hello.name,
        }
    }

    /// Its reader and writer, how it is spoken to, and the capabilities its
    /// hello listed: none in legacy, whose hello lists none.
    pub(crate) fn into_parts(self) -> (proto::Reader<R>, proto::Writer<W>, Speech, Vec<String>) {
        match self {
            Opened::Legacy { rd, wr, .. } => (rd, wr, Speech::Legacy, Vec::new()),
            Opened::One { rd, wr, hello } => (rd, wr, Speech::One, hello.capabilities),
        }
    }

    /// Refuse it, saying `why` in its major; the caller then hangs up.
    pub(crate) async fn refuse(&mut self, why: &str) -> Result<()> {
        match self {
            Opened::Legacy { wr, .. } => proto::send_greeting(wr, &proto::Greeting::Refused(why.into())).await,
            Opened::One { wr, .. } => {
                let refusal = m1::encode_greeting(&m1::Greeting::Refused(why.into()));
                proto::send_frame(wr, Bytes::from(refusal)).await
            }
        }
    }

    /// The reader it was read from.
    pub(crate) fn into_reader(self) -> proto::Reader<R> {
        match self {
            Opened::Legacy { rd, .. } | Opened::One { rd, .. } => rd,
        }
    }
}
