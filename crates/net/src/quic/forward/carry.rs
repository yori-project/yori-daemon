//! Carrying one TCP connection over its stream, both ways at once: each
//! end's finish is the other's (a TCP half-close is the stream's finish,
//! and the stream's finish a half-close), and a reset at either end resets
//! the other, so a TCP connection refused or cut at the machine is
//! refused or cut here at once.

use super::stream::{Answer, ForwardStream, NotOpened, RESET, not_written, read_frame};
use crate::quic::Ended;
use crate::wire::yori::forward::m1 as wire;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::net::tcp::{ReadHalf, WriteHalf};

/// The most bytes read from the TCP connection at once, and the most taken
/// off the stream at once: what one TCP connection holds beside its
/// windows.
const CHUNK: usize = 16 << 10;

/// What one TCP connection carried, in bytes, whether it ended or was cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Carried {
    /// From the TCP connection onto the stream.
    pub sent: u64,
    /// From the stream into the TCP connection.
    pub received: u64,
}

/// Why a TCP connection ended before both ways finished: both ends are
/// reset.
enum Cut {
    /// The machine carried no TCP connection on the stream, as it said.
    NotOpened(NotOpened),
    /// The stream was refused or lost as bytes went onto it: before the
    /// machine's answer was read, that is the answer.
    Writing(NotOpened),
    /// Either end was reset or lost once carrying.
    Carrying,
    /// The forward connection ended.
    Lost(Ended),
}

/// Copy `tcp` and `stream` into each other until both ways have finished,
/// or either end is reset or lost, or the forward connection ends, which
/// resets the other: the TCP connection with no lingering, so its program
/// is told at once. On the dialer's end the machine's answer is read
/// first, while the TCP connection's own bytes already go: a refusal resets
/// the TCP connection before any byte reaches it, and is what this
/// returns. Dropped before it returns (its forward stopped), it resets
/// both too: a TCP connection cut short never looks finished.
pub async fn carry(tcp: TcpStream, stream: ForwardStream) -> Result<Carried, NotOpened> {
    let ForwardStream { send, recv, mut answer, connection } = stream;
    let mut ends = Ends { tcp, send, recv, whole: false };
    let mut carried = Carried::default();
    let ended = {
        let Ends { tcp, send, recv, .. } = &mut ends;
        let (mut from_tcp, mut to_tcp) = tcp.split();
        let up = up(&mut from_tcp, send, &mut carried.sent);
        let down = down(recv, &mut answer, &mut to_tcp, &mut carried.received);
        tokio::select! {
            both = async { tokio::try_join!(up, down) } => both.map(|_| ()),
            lost = connection.closed() => Err(Cut::Lost(Ended::of(&lost, false))),
        }
    };
    let Err(cut) = ended else {
        ends.whole = true;
        return Ok(carried);
    };
    match cut {
        Cut::NotOpened(why) => Err(why),
        Cut::Writing(why) if answer.is_awaited() => {
            let refused = Err(why);
            answer.read(&refused);
            refused
        }
        Cut::Lost(ended) if answer.is_awaited() => Err(NotOpened::Ended(ended)),
        Cut::Writing(_) | Cut::Lost(_) | Cut::Carrying => Ok(carried),
    }
}

/// The two ends of one TCP connection's carrying: reset as they are
/// dropped, unless both ways finished whole.
struct Ends {
    tcp: TcpStream,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    whole: bool,
}

impl Drop for Ends {
    fn drop(&mut self) {
        if self.whole {
            return;
        }
        let _ = self.send.reset(quinn::VarInt::from_u32(RESET));
        let _ = self.recv.stop(quinn::VarInt::from_u32(RESET));
        let _ = self.tcp.set_zero_linger();
    }
}

/// The TCP connection's bytes onto the stream, then its end as the
/// stream's finish.
async fn up(tcp: &mut ReadHalf<'_>, send: &mut quinn::SendStream, sent: &mut u64) -> Result<(), Cut> {
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = tcp.read(&mut buffer).await.map_err(|_| Cut::Carrying)?;
        if read == 0 {
            return send.finish().map_err(|_| Cut::Carrying);
        }
        send.write_all(&buffer[..read]).await.map_err(|e| Cut::Writing(not_written(e)))?;
        *sent += read as u64;
    }
}

/// The stream's bytes into the TCP connection, after the machine's
/// answer where it is awaited, then the stream's finish as its half-close.
async fn down(
    recv: &mut quinn::RecvStream,
    answer: &mut Answer,
    tcp: &mut WriteHalf<'_>,
    received: &mut u64,
) -> Result<(), Cut> {
    if answer.is_awaited() {
        let read = read_frame::<wire::Opened>(recv).await;
        answer.read(&read);
        read.map_err(Cut::NotOpened)?;
    }
    loop {
        match recv.read_chunk(CHUNK, true).await {
            Ok(Some(chunk)) => {
                tcp.write_all(&chunk.bytes).await.map_err(|_| Cut::Carrying)?;
                *received += chunk.bytes.len() as u64;
            }
            Ok(None) => return tcp.shutdown().await.map_err(|_| Cut::Carrying),
            Err(_) => return Err(Cut::Carrying),
        }
    }
}
