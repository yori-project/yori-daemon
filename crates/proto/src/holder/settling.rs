//! Settling the major on a holder's socket before its first frame, in
//! the layouts every protocol's local sockets share ([`crate::settle`]):
//! the daemon writes the preamble, and the holder answers it. A holder
//! speaks major 1 alone, so the daemon writes a preamble only to a holder
//! its records or the holder's major file say speaks one; a holder of
//! legacy is said its legacy hello instead, and a holder of major 1 that
//! is said a legacy hello (a daemon of 0.1.1 going by the socket's name)
//! hangs up without a word.

use super::{Reader, SPOKEN, Writer, reader, writer};
use crate::settle::answer::{Answer, Heard, Parties, answer_between, encode_answer, read_answer};
use crate::settle::opening::{Opening, read_opening};
use crate::settle::preamble::encode_preamble;
use anyhow::{Result, bail};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};

/// A daemon's preamble to one of this build's holders.
pub const DAEMON_TO_HOLDER: Parties = Parties { listener: "the holder", connector: "the daemon", speaks: SPOKEN };

/// How a connection to a holder settled.
// Boxing the connection would only move it to the heap: there is one of
// these a connection, taken apart at once.
#[allow(clippy::large_enum_variant)]
pub enum Settled<R, W> {
    /// The holder chose one of [`SPOKEN`]: its frames begin, the daemon's
    /// hello first.
    Major { rd: Reader<R>, wr: Writer<W> },
    /// Refused, in the holder's words.
    Refused(String),
}

/// The daemon's side: write the preamble offering [`SPOKEN`], and read
/// the holder's answer. A holder that doesn't
/// answer with one (it ends the connection, or says something else) is an
/// error: a holder of a major always answers.
pub async fn dial<R, W>(mut r: R, mut w: W) -> Result<Settled<R, W>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    w.write_all(&encode_preamble(SPOKEN)).await?;
    match read_answer(&mut r).await? {
        Heard::Answer(Answer::Chosen(number)) if SPOKEN.contains(number) => {
            Ok(Settled::Major { rd: reader(r), wr: writer(w) })
        }
        Heard::Answer(Answer::Chosen(number)) => bail!("it chose major {number}, which this daemon didn't offer"),
        Heard::Answer(Answer::Refused(why)) => Ok(Settled::Refused(why)),
        Heard::NotAnAnswer => bail!("it didn't answer the preamble"),
    }
}

/// What a holder made of a connection's first bytes.
// Boxing the connection would only move it to the heap: there is one of
// these a connection, taken apart at once.
#[allow(clippy::large_enum_variant)]
pub enum Answered<R, W> {
    /// It chose a major after the daemon's preamble: its frames begin.
    Major { rd: Reader<R>, wr: Writer<W> },
    /// It refused the preamble, `why`, and said so; the connection is done.
    Refused(String),
    /// Not a preamble: a daemon of 0.1.1's legacy hello. The connection is
    /// done, with nothing said.
    Legacy,
    /// The connection closed before a preamble.
    Closed,
}

/// The holder's side: read the daemon's preamble and answer it.
pub async fn answer<R, W>(r: R, mut w: W) -> Result<Answered<R, W>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (offered, r) = match read_opening(r).await? {
        Some(Opening::Preamble { offered, r }) => (offered, r),
        Some(Opening::Legacy(_)) => return Ok(Answered::Legacy),
        None => return Ok(Answered::Closed),
    };
    let answer = answer_between(&DAEMON_TO_HOLDER, offered);
    w.write_all(&encode_answer(&answer)).await?;
    Ok(match answer {
        Answer::Chosen(_) => Answered::Major { rd: reader(r), wr: writer(w) },
        Answer::Refused(why) => Answered::Refused(why),
    })
}
