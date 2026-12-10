//! The frames of a `yori-pair` stream, each message in a length-prefixed
//! frame, in the protocol major its connection's name settled.

use super::{MAX_MESSAGE, Msg, Unpaired, message_time};
use anyhow::{Result, bail};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc;
use yori_proto::major::Major;

/// The frames of one `yori-pair` stream: messages sent, and messages read
/// by a task of its own, so waiting for one can be given up at any point
/// without losing part of the next.
pub struct Wire {
    send: Box<dyn AsyncWrite + Unpin + Send>,
    major: Major,
    read: mpsc::Receiver<std::result::Result<Msg, String>>,
    reading: tokio::task::AbortHandle,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

impl Wire {
    /// Messages in `major` over `recv` and `send` (a QUIC stream's halves,
    /// or a test's pipe). Reading starts at once; at most a few messages
    /// wait to be taken, so a peer that floods is held up by the stream's
    /// own window.
    pub fn new(
        major: Major,
        recv: impl AsyncRead + Unpin + Send + 'static,
        send: impl AsyncWrite + Unpin + Send + 'static,
    ) -> Wire {
        let (tx, read) = mpsc::channel(4);
        let reading = tokio::spawn(read_frames(major, recv, tx)).abort_handle();
        Wire { send: Box::new(send), major, read, reading }
    }

    /// Send `msg`, within [`message_time`] (a peer that doesn't read is
    /// given up on).
    pub async fn send(&mut self, msg: &Msg) -> Result<()> {
        let bytes = msg.encode(self.major)?;
        let mut frame = Vec::with_capacity(4 + bytes.len());
        frame.extend_from_slice(&u32::try_from(bytes.len()).expect("bounded").to_be_bytes());
        frame.extend_from_slice(&bytes);
        let write = async {
            self.send.write_all(&frame).await?;
            self.send.flush().await
        };
        match tokio::time::timeout(message_time(), write).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => bail!("the other end stopped reading ({e})"),
            Err(_) => bail!("the other end took more than {} s to read", message_time().as_secs()),
        }
    }

    /// Send `Refused(why)`, as a last word: never waits long, and a failure
    /// is ignored (the other end may be gone already).
    pub async fn refuse(&mut self, why: &str) {
        let mut why = why.to_string();
        // A refusal always fits in a message.
        while why.len() > MAX_MESSAGE / 2 {
            why.pop();
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), self.send(&Msg::Refused(why))).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), self.send.shutdown()).await;
    }

    /// The next message, within `within`. One that came but couldn't be
    /// read is refused here, in its words, whatever step it came at, and
    /// is an [`Unreadable`]. Cancel-safe until a message comes: dropping
    /// the wait loses nothing.
    pub async fn recv_within(&mut self, within: Duration) -> Result<Msg> {
        match tokio::time::timeout(within, self.read.recv()).await {
            Ok(Some(Ok(msg))) => Ok(msg),
            Ok(Some(Err(why))) => {
                self.refuse(&why).await;
                Err(Unreadable(why).into())
            }
            Ok(None) => bail!("the other end hung up"),
            Err(_) => bail!("the other end said nothing for {} s", within.as_secs()),
        }
    }

    /// The next message, within [`message_time`].
    pub async fn recv(&mut self) -> Result<Msg> {
        self.recv_within(message_time()).await
    }

    /// The next message, which must be `kind`: a `Refused` says why, and
    /// anything else breaks the exchange.
    pub(super) async fn expect<T>(
        &mut self,
        kind: &str,
        take: impl FnOnce(Msg) -> std::result::Result<T, Msg>,
    ) -> Result<T> {
        match take(self.recv().await?) {
            Ok(t) => Ok(t),
            Err(Msg::Refused(why)) => Err(Unpaired::Refused(crate::name::peer_text(&why)).into()),
            Err(other) => bail!("the other end sent {} where {kind} was due", other.kind()),
        }
    }
}

/// A message the other end sent that this end couldn't read, and why, in
/// words both sides are told ([`Wire::recv_within`]).
#[derive(Debug)]
pub struct Unreadable(String);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreadable {}

/// Read frames in `major` into `tx` until the stream ends, a frame can't
/// be read, or nobody takes them. Why one can't is said in words the
/// other end may be told.
async fn read_frames(
    major: Major,
    mut recv: impl AsyncRead + Unpin,
    tx: mpsc::Sender<std::result::Result<Msg, String>>,
) {
    loop {
        let mut len = [0u8; 4];
        if recv.read_exact(&mut len).await.is_err() {
            return;
        }
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_MESSAGE {
            let _ = tx.send(Err(format!("a pairing message of {len} bytes is over {MAX_MESSAGE}"))).await;
            return;
        }
        let mut bytes = vec![0u8; len];
        if recv.read_exact(&mut bytes).await.is_err() {
            return;
        }
        let msg = Msg::decode(major, &bytes).map_err(|e| format!("{e:#}"));
        let stop = msg.is_err();
        if tx.send(msg).await.is_err() || stop {
            return;
        }
    }
}
