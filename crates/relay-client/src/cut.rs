//! Ending a transport connection to a relay at once, from outside the
//! tasks that read and write it, with one reset: what a machine does when the
//! network a transport connection went out on is gone, or a take-over has
//! replaced it, so nothing more of it leaves.
//!
//! Over QUIC that is closing the connection: its close goes out through
//! the socket it was made on, whose gate the machine shuts first when the
//! network is gone (`crates/net`), so nothing leaves. Over TCP the stream
//! is closed with `SO_LINGER` 0, there and then: the kernel sends one
//! reset, answers each segment of the relay's still in flight with one
//! more, back only to where it came from, and sends nothing else (no FIN,
//! no ACK, nothing queued). The TLS session and the tasks that read and
//! write it hold the stream through a [`Cuttable`], which lets go of it
//! for them: they find it gone at their next read or write.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

/// What ends one transport connection at once.
#[derive(Clone)]
pub(crate) enum Cut {
    Quic(quinn::Connection),
    Tcp(Arc<Mutex<Option<TcpStream>>>),
}

impl Cut {
    /// Where a TCP stream goes out from, while it isn't cut.
    pub(crate) fn tcp_local(&self) -> Option<std::net::SocketAddr> {
        self.tcp(TcpStream::local_addr)
    }

    /// Where a TCP stream goes to, while it isn't cut.
    pub(crate) fn tcp_peer(&self) -> Option<std::net::SocketAddr> {
        self.tcp(TcpStream::peer_addr)
    }

    fn tcp(&self, address: fn(&TcpStream) -> io::Result<std::net::SocketAddr>) -> Option<std::net::SocketAddr> {
        match self {
            Cut::Quic(_) => None,
            Cut::Tcp(stream) => stream.lock().unwrap().as_ref().and_then(|stream| address(stream).ok()),
        }
    }

    /// End the transport connection now. Done once; later calls do
    /// nothing.
    pub(crate) fn now(&self) {
        match self {
            Cut::Quic(connection) => connection.close(quinn::VarInt::from_u32(0), b""),
            Cut::Tcp(stream) => {
                let Some(stream) = stream.lock().unwrap().take() else { return };
                // A linger of zero never blocks the close: the kernel
                // drops what is queued and resets the connection.
                let _ = socket2::SockRef::from(&stream).set_linger(Some(std::time::Duration::ZERO));
                drop(stream);
            }
        }
    }
}

/// A TCP stream that [`Cut::now`] can end while others hold it.
pub(crate) struct Cuttable(Arc<Mutex<Option<TcpStream>>>);

impl Cuttable {
    /// `stream`, and what cuts it.
    pub(crate) fn new(stream: TcpStream) -> (Cuttable, Cut) {
        let shared = Arc::new(Mutex::new(Some(stream)));
        (Cuttable(shared.clone()), Cut::Tcp(shared))
    }

    /// Do `io` on the stream, unless it was cut.
    fn on<T>(&self, io: impl FnOnce(Pin<&mut TcpStream>) -> Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        match self.0.lock().unwrap().as_mut() {
            Some(stream) => io(Pin::new(stream)),
            None => Poll::Ready(Err(io::Error::from(io::ErrorKind::ConnectionAborted))),
        }
    }
}

impl AsyncRead for Cuttable {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.on(|stream| stream.poll_read(cx, buf))
    }
}

impl AsyncWrite for Cuttable {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.on(|stream| stream.poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.on(|stream| stream.poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.on(|stream| stream.poll_shutdown(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    #[tokio::test]
    async fn a_cut_stream_resets_its_peer_and_fails_its_holders_next_read_and_write() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dialed = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut peer, _) = listener.accept().await.unwrap();
        let (mut held, cut) = Cuttable::new(dialed);
        held.write_all(b"before").await.unwrap();
        let mut before = [0u8; 6];
        peer.read_exact(&mut before).await.unwrap();
        cut.now();
        // A reset, not an orderly end: the peer's read fails rather than
        // reading the end of the stream.
        let mut after = [0u8; 1];
        let read = peer.read(&mut after).await;
        assert_eq!(read.map_err(|e| e.kind()), Err(io::ErrorKind::ConnectionReset));
        assert_eq!(held.write(b"x").await.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(held.read(&mut after).await.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        cut.now();
    }
}
