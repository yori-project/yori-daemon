//! Greeting a holder of major 1: the preamble settles the major, then the
//! hellos each way, in envelopes.

use super::Speaks;
use super::connect::{Greeted, Unspoken, introduced};
use anyhow::{Result, bail};
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::holder::m1::{Received, decode_from_holder, decode_hello_from_holder, encode_hello_to_holder};
use yori_proto::holder::settling::{self, Settled};
use yori_proto::holder::{self as hp, FromHolder, Held, Hello};
use yori_proto::{recv_frame, send_frame};

/// Settle the major with a holder its record or major file says speaks
/// one, say this daemon's hello and read the holder's hello and first
/// message, its list of terminals gathered whole. An error: it hung up,
/// said something unreadable, or didn't answer the preamble.
pub(super) async fn greet_one<R, W>(r: R, w: W, mine: &Hello) -> Result<Result<Greeted<R, W>, Unspoken>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (mut rd, mut wr) = match settling::dial(r, w).await? {
        Settled::Major { rd, wr } => (rd, wr),
        Settled::Refused(why) => return Ok(Err(Unspoken::never(format!("it refused this daemon's preamble: {why}")))),
    };
    send_frame(&mut wr, encode_hello_to_holder(mine).into()).await?;
    let Some(frame) = recv_frame(&mut rd).await? else {
        return Ok(Err(Unspoken::never("it hung up without saying hello".into())));
    };
    let hello = decode_hello_from_holder(&frame)?;
    let first = match first_message(&mut rd).await? {
        First::Said(first) => Some(first),
        First::HungUp => None,
        First::Refused { why, never } => {
            return Ok(Err(Unspoken { introduced: Some(introduced(hello, Speaks::One)), why, never }));
        }
    };
    Ok(Ok(Greeted { hello, speaks: Speaks::One, first, rd, wr }))
}

/// What a holder says first after its hello.
enum First {
    /// Its terminals, gathered whole from their pieces, or `Busy`, or
    /// something else, which the link refuses.
    Said(FromHolder),
    /// It hung up before saying anything.
    HungUp,
    /// Its list refused, saying why, `never` as [`Unspoken`]'s: it hung up
    /// within it, or passed [`hp::MAX_LIST`] bytes. The greeting's wait
    /// bounds how long gathering takes.
    Refused { why: String, never: bool },
}

/// The holder's first message after its hello, its list of terminals
/// gathered whole.
async fn first_message<R: AsyncRead + Unpin>(rd: &mut hp::Reader<R>) -> Result<First> {
    let Some(frame) = recv_frame(rd).await? else { return Ok(First::HungUp) };
    match decoded(&frame)? {
        FromHolder::Terminals { held, more: true } => gather(rd, held, frame.len()).await,
        first => Ok(First::Said(first)),
    }
}

/// The rest of a list of terminals whose pieces so far are `held`, in
/// `gathered` bytes of frames: up to the piece that says no more follow.
async fn gather<R: AsyncRead + Unpin>(
    rd: &mut hp::Reader<R>,
    mut held: Vec<Held>,
    mut gathered: usize,
) -> Result<First> {
    loop {
        let Some(frame) = recv_frame(rd).await? else {
            // As legacy's hang-up between its terminals and where they
            // started: reached again, never adopted with part of its list.
            return Ok(First::Refused { why: "it hung up partway through its list of terminals".into(), never: false });
        };
        gathered += frame.len();
        if gathered > hp::MAX_LIST {
            let why =
                format!("its list of terminals is longer than the {} MiB this daemon gathers", hp::MAX_LIST >> 20);
            return Ok(First::Refused { why, never: true });
        }
        match decoded(&frame)? {
            FromHolder::Terminals { held: piece, more } => {
                held.extend(piece);
                if !more {
                    return Ok(First::Said(FromHolder::Terminals { held, more }));
                }
            }
            _ => bail!("it sent another message partway through its list of terminals"),
        }
    }
}

/// A frame of the holder's first message, which this daemon must know.
fn decoded(frame: &[u8]) -> Result<FromHolder> {
    match decode_from_holder(frame)? {
        Received::Message(msg) => Ok(msg),
        Received::Unknown => bail!("it started with a message this daemon doesn't know"),
        Received::Refused(why) => bail!("its first message was refused: {why}"),
    }
}

#[cfg(test)]
mod tests;
