//! A daemon a test plays in major 1, as a client of this build meets one
//! of this build: settled by the preamble on a home's socket (by the
//! protocol name over the network, which needs nothing here), then major
//! 1's hello, welcome and envelopes. Each step is `None` once the client
//! has gone.

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use yori_proto::settle::answer::{Answer, encode_answer};
use yori_proto::settle::preamble::PREAMBLE_BYTES;
use yori_proto::{self as proto, ClientMsg, ServerMsg, m1};

/// The release the daemon played says it is, in its welcome.
pub const RELEASE: &str = "0.1.2";

/// A client on a home's socket, settled in major 1, greeted and welcomed
/// as an owner: the daemon's ends, and the client's hello.
pub struct Greeted {
    /// What the client says.
    pub rd: proto::Reader<OwnedReadHalf>,
    /// What the daemon says to it.
    pub wr: proto::Writer<OwnedWriteHalf>,
    /// The hello the client said.
    pub hello: m1::Hello,
}

/// Settle `stream`, a client's connection to a home's socket, in major 1,
/// hear its hello and welcome it as an owner.
pub async fn greeted(stream: UnixStream) -> Option<Greeted> {
    let (mut r, mut w) = stream.into_split();
    settle(&mut r, &mut w).await?;
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    let hello = hello(&mut rd).await?;
    welcome(&mut wr).await?;
    Some(Greeted { rd, wr, hello })
}

/// Read a client's preamble from `r` and answer it with major 1, as a
/// daemon of this build does on its socket.
pub async fn settle<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(r: &mut R, w: &mut W) -> Option<()> {
    answer(r, w, &Answer::Chosen(1)).await
}

/// Read a client's preamble from `r` and answer it with `answer`.
pub async fn answer<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(r: &mut R, w: &mut W, answer: &Answer) -> Option<()> {
    let mut preamble = [0; PREAMBLE_BYTES];
    r.read_exact(&mut preamble).await.ok()?;
    w.write_all(&encode_answer(answer)).await.ok()
}

/// The client's hello in major 1 on `rd`, the major settled.
pub async fn hello<R: AsyncRead + Unpin>(rd: &mut proto::Reader<R>) -> Option<m1::Hello> {
    let frame = proto::recv_frame(rd).await.ok()??;
    Some(m1::decode_hello(&frame).expect("a hello in major 1"))
}

/// Welcome the client on `wr` as an owner, saying every capability
/// registered, as a daemon of [`RELEASE`] whose build doesn't say how it
/// was made.
pub async fn welcome<W: AsyncWrite + Unpin>(wr: &mut proto::Writer<W>) -> Option<()> {
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let build = proto::Build { release: RELEASE.into(), build: "played".into(), made: proto::Made::Unsaid };
    welcome_as(wr, capabilities, build).await
}

/// Welcome the client on `wr` as an owner, saying `capabilities` and
/// `build`.
pub async fn welcome_as<W: AsyncWrite + Unpin>(
    wr: &mut proto::Writer<W>,
    capabilities: Vec<String>,
    build: proto::Build,
) -> Option<()> {
    let welcome = m1::Welcome { client_id: 1, role: proto::Role::Owner, capabilities, build };
    let greeting = m1::encode_greeting(&m1::Greeting::Welcome(welcome));
    proto::send_frame(wr, greeting.into()).await.ok()
}

/// Refuse the client on `wr` at its hello, saying `why`.
pub async fn refuse<W: AsyncWrite + Unpin>(wr: &mut proto::Writer<W>, why: &str) -> Option<()> {
    let greeting = m1::encode_greeting(&m1::Greeting::Refused(why.into()));
    proto::send_frame(wr, greeting.into()).await.ok()
}

/// The client's next message and its channel.
pub async fn recv<R: AsyncRead + Unpin>(rd: &mut proto::Reader<R>) -> Option<(u16, ClientMsg)> {
    let frame = proto::recv_frame(rd).await.ok()??;
    match m1::decode_request(&frame).expect("an envelope") {
        m1::Request::Message { channel, msg } => Some((channel, msg)),
        other => panic!("the client said {other:?}"),
    }
}

/// `msg` on `channel`, as an envelope of major 1.
pub fn frame(channel: u16, msg: &ServerMsg) -> Vec<u8> {
    m1::encode_server(channel, msg).expect("major 1 carries it")
}

/// Send `msg` on `channel` on `wr`.
pub async fn send<W: AsyncWrite + Unpin>(wr: &mut proto::Writer<W>, channel: u16, msg: &ServerMsg) -> Option<()> {
    proto::send_frame(wr, frame(channel, msg).into()).await.ok()
}
