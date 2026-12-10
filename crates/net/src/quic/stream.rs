//! A connection's one stream, and how the connection ends.
//! A connection that came through a relay on the client protocol can
//! move from path to path: its stream
//! is a pipe whose bytes a pump carries over each underlying connection
//! in turn ([`super::moving`]), so its holder reads and writes one stream
//! that never breaks for a move, and the connection ends only when the
//! last underlying one does.

use super::moving::frame::Framed;
use super::moving::pump::Pump;
use super::moving::session::Session;
use super::{Connection, Ended, Path};
use anyhow::{Result, bail};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf, ReadHalf, WriteHalf};

/// The writing half of a connection's one stream.
#[derive(Debug)]
pub struct SendStream(Sending);

#[derive(Debug)]
enum Sending {
    Quic(quinn::SendStream),
    /// Of a connection that can move: its pipe.
    Moving(Piped),
}

/// The writing end of a moving connection's pipe, and its pump's word that
/// the other end delivered everything written, its end too.
#[derive(Debug)]
struct Piped {
    /// Taken only as it is dropped.
    write: Option<WriteHalf<DuplexStream>>,
    delivered: tokio::sync::watch::Receiver<bool>,
}

impl Piped {
    fn write(&mut self) -> Pin<&mut WriteHalf<DuplexStream>> {
        Pin::new(self.write.as_mut().expect("taken only as it is dropped"))
    }
}

impl Drop for Piped {
    /// Its end is said, as quinn says a stream's end once it is dropped,
    /// so the pump tells the other end it is finished (`Finish`): a
    /// holder that drops its stream once done with it finishes it either
    /// way. The pipe's other half lives on with the stream's reader, so
    /// only saying its end closes it.
    fn drop(&mut self) {
        let (Some(mut write), Ok(runtime)) = (self.write.take(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        drop(runtime.spawn(async move { tokio::io::AsyncWriteExt::shutdown(&mut write).await }));
    }
}

/// The reading half of a connection's one stream.
#[derive(Debug)]
pub struct RecvStream(Receiving);

#[derive(Debug)]
enum Receiving {
    Quic(quinn::RecvStream),
    /// Of a connection that can move: its pipe.
    Moving(ReadHalf<DuplexStream>),
}

impl Connection {
    /// The accepting side: the one stream the dialer opens, within `within`.
    pub async fn accept_stream(&self, within: Duration) -> Result<(SendStream, RecvStream)> {
        match tokio::time::timeout(within, self.inner.accept_bi()).await {
            Ok(Ok(stream)) => Ok(self.carried(stream)),
            Ok(Err(e)) => bail!("{}", self.ended_as(&e)),
            Err(_) => bail!("it opened no stream within {} s", within.as_secs()),
        }
    }

    /// The dialing side: open the connection's one stream.
    pub async fn open_stream(&self) -> Result<(SendStream, RecvStream)> {
        let stream = self.inner.open_bi().await.map_err(|e| anyhow::anyhow!("{}", self.ended_as(&e)))?;
        Ok(self.carried(stream))
    }

    /// The stream as its holder reads and writes it: as it is, or through
    /// the pump of a connection that can move.
    fn carried(&self, (send, recv): (quinn::SendStream, quinn::RecvStream)) -> (SendStream, RecvStream) {
        let Some(session) = self.told.session() else {
            return (SendStream(Sending::Quic(send)), RecvStream(Receiving::Quic(recv)));
        };
        // A session's stream opens on its first connection, whose frames
        // are in the major its stream began in.
        let (send, recv) =
            (Framed::new(Box::new(send) as _, session.major), Framed::new(Box::new(recv) as _, session.major));
        let (pump, pipe) = Pump::start(send, recv);
        let delivered = pump.all_delivered();
        session.carry(pump);
        let (read, write) = tokio::io::split(pipe);
        let piped = Piped { write: Some(write), delivered };
        (SendStream(Sending::Moving(piped)), RecvStream(Receiving::Moving(read)))
    }

    /// How it ended, once it has.
    pub fn ended(&self) -> Option<Ended> {
        self.path().ended()
    }

    pub(super) fn ended_as(&self, e: &quinn::ConnectionError) -> Ended {
        Ended::of(e, self.told.ending.is_not_running())
    }

    /// Wait until it ends, and say how.
    pub async fn closed(&self) -> Ended {
        self.path().closed().await
    }

    /// The other end has had `within` to close it; closed here if it hasn't.
    pub async fn close_within(&self, within: Duration) {
        if tokio::time::timeout(within, self.closed()).await.is_err() {
            self.close();
        }
    }
}

impl Path {
    /// The connection has ended.
    pub fn is_closed(&self) -> bool {
        self.ended().is_some()
    }

    fn ended(&self) -> Option<Ended> {
        let why = match self.session() {
            Some(session) => session.ended_now(),
            None => self.0.close_reason(),
        };
        why.map(|why| Ended::of(&why, self.1.ending.is_not_running()))
    }

    /// Wait until the connection ends, and say how ([`Connection::closed`]).
    pub async fn closed(&self) -> Ended {
        let why = match self.session() {
            Some(session) => session.ended().await,
            None => self.0.closed().await,
        };
        Ended::of(&why, self.1.ending.is_not_running())
    }

    fn session(&self) -> Option<&Arc<Session>> {
        self.1.session()
    }
}

impl SendStream {
    /// Resolves once the stream is finished and the other end has
    /// acknowledged everything written on it, or the stream is stopped or
    /// its connection lost: so its last message is delivered before a close
    /// that would take what is unacknowledged with it (#231). On a
    /// connection that can move, its pump knows (the other end's pump
    /// acknowledges everything at the stream's end, #245); its holder also
    /// waits for the connection's end ([`Connection::closed`]), for an
    /// other end from before that acknowledgement, which never says it.
    pub fn stopped(&self) -> impl Future<Output = ()> + Send + 'static {
        use futures_util::future::Either;
        match &self.0 {
            Sending::Quic(send) => {
                let stopped = send.stopped();
                Either::Left(async move { drop(stopped.await) })
            }
            Sending::Moving(piped) => {
                let mut delivered = piped.delivered.clone();
                Either::Right(async move { drop(delivered.wait_for(|all| *all).await) })
            }
        }
    }
}

#[cfg(feature = "test-hooks")]
impl RecvStream {
    /// Tests only: tell the other end this end reads no more of the stream
    /// (QUIC's `STOP_SENDING`), as a peer that stopped reading does. A
    /// stream of a connection that can move has no such word.
    pub fn stop_reading(&mut self) -> Result<()> {
        match &mut self.0 {
            Receiving::Quic(recv) => recv.stop(0u32.into()).map_err(|e| anyhow::anyhow!("{e}")),
            Receiving::Moving(_) => bail!("a stream of a connection that can move is never stopped"),
        }
    }
}

impl AsyncWrite for SendStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match &mut self.get_mut().0 {
            Sending::Quic(send) => AsyncWrite::poll_write(Pin::new(send), cx, buf),
            Sending::Moving(piped) => piped.write().poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.get_mut().0 {
            Sending::Quic(send) => AsyncWrite::poll_flush(Pin::new(send), cx),
            Sending::Moving(piped) => piped.write().poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.get_mut().0 {
            Sending::Quic(send) => AsyncWrite::poll_shutdown(Pin::new(send), cx),
            Sending::Moving(piped) => piped.write().poll_shutdown(cx),
        }
    }
}

impl AsyncRead for RecvStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.get_mut().0 {
            Receiving::Quic(recv) => AsyncRead::poll_read(Pin::new(recv), cx, buf),
            Receiving::Moving(recv) => Pin::new(recv).poll_read(cx, buf),
        }
    }
}
