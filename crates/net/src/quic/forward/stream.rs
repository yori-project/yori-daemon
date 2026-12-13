//! One stream of a forward connection: the frame each end says first,
//! and why a stream carried no TCP connection.

use crate::quic::Ended;
use crate::wire::yori::forward::m1 as wire;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::TcpStream;

/// The most bytes of the frame each end says first: a port, or nothing.
const MAX_FRAME: u32 = 64;

/// How long a program on the machine has to close a TCP connection that
/// [`ForwardStream::hang_up`] ended, as any program closes one whose
/// client has finished: then it is reset.
const HANG_UP_WITHIN: Duration = Duration::from_secs(10);

/// The most bytes [`ForwardStream::hang_up`] reads of what the machine's
/// program sends before it closes: a greeting (an SSH server's version and
/// key exchange offer, a mail server's `220` line) is a few hundred bytes
/// to a few KiB. Past that the port streams as soon as it is connected (a
/// camera's, a log's), and reading on would spend the link on bytes nobody
/// wants for up to [`HANG_UP_WITHIN`]: it is reset then.
const HANG_UP_HEARS_AT_MOST: usize = 16 << 10;

/// The stream's reset codes. `RESET`: its TCP connection was reset, or the
/// stream is given up, so the other end resets its own.
pub(super) const RESET: u32 = 0;
const NOT_LISTENING: u32 = 1;
const UNREACHED: u32 = 2;
const MALFORMED: u32 = 3;

/// Why the machine carried no TCP connection on a stream, as the code it
/// reset the stream with says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing listens at that port on the machine's loopback: refused at
    /// `127.0.0.1` and at `::1`, or at one where the other isn't there.
    NotListening,
    /// Neither loopback address could be reached for another reason.
    Unreached,
    /// The stream didn't begin with a port it could read.
    Malformed,
    /// The stream was given up before anything was said.
    Reset,
}

impl Refusal {
    fn of(code: quinn::VarInt) -> Refusal {
        match u32::try_from(code.into_inner()) {
            Ok(NOT_LISTENING) => Refusal::NotListening,
            Ok(UNREACHED) => Refusal::Unreached,
            Ok(MALFORMED) => Refusal::Malformed,
            _ => Refusal::Reset,
        }
    }

    fn code(self) -> quinn::VarInt {
        quinn::VarInt::from_u32(match self {
            Refusal::NotListening => NOT_LISTENING,
            Refusal::Unreached => UNREACHED,
            Refusal::Malformed => MALFORMED,
            Refusal::Reset => RESET,
        })
    }
}

/// Why a stream asked for carries no TCP connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotOpened {
    /// The machine refused it, as this says.
    Refused(Refusal),
    /// The forward connection ended, so.
    Ended(Ended),
}

impl std::fmt::Display for NotOpened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotOpened::Refused(Refusal::NotListening) => f.write_str("nothing listens at that port"),
            NotOpened::Refused(Refusal::Unreached) => f.write_str("that port couldn't be reached"),
            NotOpened::Refused(Refusal::Malformed) => f.write_str("the machine couldn't read which port"),
            NotOpened::Refused(Refusal::Reset) => f.write_str("the stream was given up"),
            NotOpened::Ended(ended) => write!(f, "{ended}"),
        }
    }
}

/// A stream that carries, or is to carry, one TCP connection, and the
/// forward connection it is on, whose end ends it.
pub struct ForwardStream {
    pub(super) send: quinn::SendStream,
    pub(super) recv: quinn::RecvStream,
    pub(super) answer: Answer,
    pub(super) connection: quinn::Connection,
}

/// Whether the machine's first frame is still to be read off the stream.
pub(super) enum Answer {
    /// The dialer's end, before the machine said it took the connection:
    /// who hears its answer, if anyone ([`ForwardStream::telling_its_answer`]).
    Awaited(Option<Hears>),
    /// Said, or this is the machine's end.
    Given,
}

/// Who hears the machine's answer: `Ok` once it took the TCP connection,
/// or why it refused it.
type Hears = Box<dyn FnOnce(Result<(), Refusal>) + Send>;

impl Answer {
    pub(super) fn is_awaited(&self) -> bool {
        matches!(self, Answer::Awaited(_))
    }

    /// `read` came off the stream while the answer is awaited: the
    /// machine's `Opened`, or how the stream ended. Either answer is told
    /// to who hears it, once, as it comes; `Opened` gives it. A stream
    /// lost with its connection is no answer.
    pub(super) fn read<T>(&mut self, read: &Result<T, NotOpened>) {
        let Answer::Awaited(hears) = self else { return };
        let said = match read {
            Ok(_) => Ok(()),
            Err(NotOpened::Refused(refusal)) => Err(*refusal),
            Err(NotOpened::Ended(_)) => return,
        };
        if let Some(hears) = hears.take() {
            hears(said);
        }
        if said.is_ok() {
            *self = Answer::Given;
        }
    }
}

impl ForwardStream {
    /// The dialer's end: ask for `port` on the machine's loopback.
    pub(super) async fn asking(
        (mut send, recv): (quinn::SendStream, quinn::RecvStream),
        connection: &quinn::Connection,
        port: u16,
    ) -> Result<ForwardStream, NotOpened> {
        let open = framed(&wire::Open { port: port.into() });
        send.write_all(&open).await.map_err(not_written)?;
        Ok(ForwardStream { send, recv, answer: Answer::Awaited(None), connection: connection.clone() })
    }

    /// The dialer's end: `hears` is told the machine's answer the moment
    /// it is read ([`ForwardStream::answered`], or [`carry`](super::carry)
    /// as it carries): whether the machine took the TCP connection or why
    /// it refused it, never more than once, and not at all if the forward
    /// connection ends first. So answers are heard in the order they come,
    /// however long each TCP connection lasts after.
    pub fn telling_its_answer(mut self, hears: impl FnOnce(Result<(), Refusal>) + Send + 'static) -> ForwardStream {
        if self.answer.is_awaited() {
            self.answer = Answer::Awaited(Some(Box::new(hears)));
        }
        self
    }

    /// Whether the machine took the TCP connection: read off the stream
    /// once, before any byte from the machine.
    pub async fn answered(&mut self) -> Result<(), NotOpened> {
        if !self.answer.is_awaited() {
            return Ok(());
        }
        let read = read_frame::<wire::Opened>(&mut self.recv).await;
        self.answer.read(&read);
        read.map(|_| ())
    }

    /// End it as a TCP client with nothing to say ends its connection:
    /// this end finished, so the machine half-closes its TCP connection,
    /// and what the machine's program sends read and let go until it
    /// closes too. The program sees an ordinary close, never a reset (one
    /// some programs log, or die of writing to); one that hasn't closed
    /// within [`HANG_UP_WITHIN`], or sends more than
    /// [`HANG_UP_HEARS_AT_MOST`], is reset then.
    pub async fn hang_up(mut self) {
        if self.send.finish().is_err() {
            return self.close();
        }
        let heard_out = tokio::time::timeout(HANG_UP_WITHIN, self.heard_out()).await;
        if !matches!(heard_out, Ok(true)) {
            self.close();
        }
    }

    /// Whether the machine's end closed, or was reset, before it sent more
    /// than [`HANG_UP_HEARS_AT_MOST`]: what it sent until then read and let
    /// go.
    async fn heard_out(&mut self) -> bool {
        let mut heard = 0;
        while heard <= HANG_UP_HEARS_AT_MOST {
            let remaining = HANG_UP_HEARS_AT_MOST + 1 - heard;
            match self.recv.read_chunk(remaining, true).await {
                Ok(Some(chunk)) => heard += chunk.bytes.len(),
                Ok(None) | Err(_) => return true,
            }
        }
        false
    }

    /// Give it up, both ways: the machine ends the TCP connection it made.
    pub fn close(mut self) {
        let _ = self.send.reset(quinn::VarInt::from_u32(RESET));
        let _ = self.recv.stop(quinn::VarInt::from_u32(RESET));
    }
}

/// The machine's end of a stream its dialer opened, before it is read.
pub struct Opening {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    connection: quinn::Connection,
}

impl Opening {
    pub(super) fn new(send: quinn::SendStream, recv: quinn::RecvStream, connection: quinn::Connection) -> Opening {
        Opening { send, recv, connection }
    }

    /// Read the port it is for and connect to it on this machine's
    /// loopback, `127.0.0.1` and then `::1`: the TCP connection and the
    /// stream to carry it on, said taken; or the stream reset at once with
    /// why, so the dialer's own TCP connection is refused at once too.
    pub async fn connect(mut self) -> Result<(TcpStream, ForwardStream), Refusal> {
        let port = match read_frame::<wire::Open>(&mut self.recv).await {
            Ok(open) => u16::try_from(open.port).ok().filter(|port| *port != 0).ok_or(Refusal::Malformed),
            Err(NotOpened::Refused(refusal)) => Err(refusal),
            Err(NotOpened::Ended(_)) => Err(Refusal::Reset),
        };
        let tcp = match port {
            Ok(port) => loopback(port).await,
            Err(refusal) => Err(refusal),
        };
        let tcp = match tcp {
            Ok(tcp) => tcp,
            Err(refusal) => return Err(self.refuse(refusal)),
        };
        if self.send.write_all(&framed(&wire::Opened {})).await.is_err() {
            return Err(self.refuse(Refusal::Reset));
        }
        let Opening { send, recv, connection } = self;
        Ok((tcp, ForwardStream { send, recv, answer: Answer::Given, connection }))
    }

    fn refuse(mut self, refusal: Refusal) -> Refusal {
        let _ = self.send.reset(refusal.code());
        let _ = self.recv.stop(refusal.code());
        refusal
    }
}

/// A TCP connection to `port` on this machine's loopback: `127.0.0.1`,
/// then `::1`.
async fn loopback(port: u16) -> Result<TcpStream, Refusal> {
    let mut refused = false;
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        match TcpStream::connect(SocketAddr::new(ip, port)).await {
            Ok(tcp) => return Ok(tcp),
            Err(e) => refused |= e.kind() == std::io::ErrorKind::ConnectionRefused,
        }
    }
    Err(if refused { Refusal::NotListening } else { Refusal::Unreached })
}

/// `msg` in its frame: a big-endian `u32` length, then the message.
fn framed(msg: &impl prost::Message) -> Vec<u8> {
    let body = msg.encode_to_vec();
    let mut frame = u32::try_from(body.len()).expect("a frame of a few bytes").to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    frame
}

/// The frame `recv` begins with, as a `T`.
pub(super) async fn read_frame<T: prost::Message + Default>(recv: &mut quinn::RecvStream) -> Result<T, NotOpened> {
    let mut length = [0; 4];
    recv.read_exact(&mut length).await.map_err(not_read)?;
    let length = u32::from_be_bytes(length);
    if length > MAX_FRAME {
        return Err(NotOpened::Refused(Refusal::Malformed));
    }
    let mut body = vec![0; length as usize];
    recv.read_exact(&mut body).await.map_err(not_read)?;
    T::decode(body.as_slice()).map_err(|_| NotOpened::Refused(Refusal::Malformed))
}

fn not_read(e: quinn::ReadExactError) -> NotOpened {
    match e {
        quinn::ReadExactError::FinishedEarly(_) => NotOpened::Refused(Refusal::Malformed),
        quinn::ReadExactError::ReadError(quinn::ReadError::Reset(code)) => NotOpened::Refused(Refusal::of(code)),
        quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(e)) => NotOpened::Ended(Ended::of(&e, false)),
        quinn::ReadExactError::ReadError(_) => NotOpened::Refused(Refusal::Reset),
    }
}

pub(super) fn not_written(e: quinn::WriteError) -> NotOpened {
    match e {
        quinn::WriteError::Stopped(code) => NotOpened::Refused(Refusal::of(code)),
        quinn::WriteError::ConnectionLost(e) => NotOpened::Ended(Ended::of(&e, false)),
        _ => NotOpened::Refused(Refusal::Reset),
    }
}
