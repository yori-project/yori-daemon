//! A client settling the major with the daemon on its machine's socket.

use super::answer::{Answer, Heard, read_answer};
use super::preamble::encode_preamble;
use crate::major::{Major, Majors};
use crate::{Reader, Writer, reader, writer};
use anyhow::{Result, bail};
#[cfg(unix)]
use std::path::Path;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(unix)]
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// What settling came to.
pub enum Settled<R, W> {
    /// The daemon chose `major`, one after legacy: its frames begin, the
    /// client's hello first.
    Major { major: Major, rd: Reader<R>, wr: Writer<W> },
    /// A daemon of 0.1.1: a new connection, nothing said on it yet, for
    /// the client's legacy hello, where it hears that daemon's refusal in
    /// legacy if there was one.
    Legacy { rd: Reader<R>, wr: Writer<W> },
    /// Refused, in the daemon's words, which name the side to update.
    Refused(String),
}

/// Settle the major with a daemon on connections `connect` makes:
/// write the preamble offering `offered` (majors after legacy) on the
/// first, and read the answer. An answer that doesn't begin `YORI`, or
/// none (the end, a reset, a broken pipe), is a daemon of 0.1.1: a second
/// connection is made for legacy. A major chosen that wasn't offered is
/// an error.
pub async fn settle<R, W, Connect, Fut>(mut connect: Connect, offered: Majors) -> Result<Settled<R, W>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    Connect: FnMut() -> Fut,
    Fut: Future<Output = std::io::Result<(R, W)>>,
{
    let (mut r, mut w) = connect().await?;
    let heard = match w.write_all(&encode_preamble(offered)).await {
        Ok(()) => read_answer(&mut r).await?,
        Err(_) => Heard::NotAnAnswer,
    };
    match heard {
        Heard::Answer(Answer::Chosen(number)) => {
            let major = Major::numbered(number).filter(|_| (offered.lowest..=offered.highest).contains(&number));
            let Some(major) = major else { bail!("the daemon chose major {number}, which this client didn't offer") };
            Ok(Settled::Major { major, rd: reader(r), wr: writer(w) })
        }
        Heard::Answer(Answer::Refused(why)) => Ok(Settled::Refused(why)),
        Heard::NotAnAnswer => {
            drop((r, w));
            let (r, w) = connect().await?;
            Ok(Settled::Legacy { rd: reader(r), wr: writer(w) })
        }
    }
}

/// [`settle`] with the daemon on this machine's socket at `socket`:
/// `stream`, a connection to it with nothing said on it yet, first, and a
/// new connection there for legacy.
#[cfg(unix)]
pub async fn settle_on_socket(
    stream: UnixStream,
    socket: &Path,
    offered: Majors,
) -> Result<Settled<OwnedReadHalf, OwnedWriteHalf>> {
    let mut given = Some(stream);
    let connect = move || {
        let given = given.take();
        async move {
            let stream = match given {
                Some(stream) => stream,
                None => UnixStream::connect(socket).await?,
            };
            Ok(stream.into_split())
        }
    };
    settle(connect, offered).await
}
