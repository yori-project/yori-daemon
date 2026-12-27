//! The microphone audio connection (`yori-mic/1`): a dedicated QUIC
//! connection carrying Opus CBR voice datagrams beside the session
//! connection so lost audio packets never stall terminal keystrokes.
//!
//! Control stream protocol:
//! - Dialer opens one bidirectional stream and writes one or more 40-byte
//!   `MicAttach` frames: `[stream_id: u64 LE][token: 32 bytes]`, each within
//!   [`MIC_AUTH_WAIT`] for the initial attach.
//! - Machine verifies `(peer_key, stream_id, token)` and writes `1` byte
//!   (`0` = accepted, non-zero = refused). Sending another `MicAttach` on the
//!   same warm connection switches the active stream atomically without a new
//!   QUIC handshake.
//! - Audio frames travel as unreliable QUIC datagrams (≤ 1200 bytes) via
//!   [`Connection::send_mic_datagram`] and [`Connection::recv_mic_datagram`].
//!   Stale frames older than [`MIC_STALE_DROP`] are dropped before sending so
//!   audio never queues on TCP-fallback relays.

use super::{Connection, Ended};
use anyhow::{Context as _, Result, bail, ensure};
use bytes::Bytes;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use yori_proto::mic::{MAX_MIC_DATAGRAM, MIC_TOKEN_LEN};

/// Deadline for a new `yori-mic/1` connection to present its first stream token.
pub const MIC_AUTH_WAIT: Duration = Duration::from_secs(5);
/// Maximum age of an audio frame before it is dropped rather than queued.
pub const MIC_STALE_DROP: Duration = Duration::from_millis(100);
/// Encoded size of one `MicAttach` frame: `stream_id` (8) + `token` (32).
pub const ATTACH_FRAME_LEN: usize = 8 + MIC_TOKEN_LEN;

/// Stream attachment credentials sent on `yori-mic/1`'s control stream.
#[derive(Clone, PartialEq, Eq)]
pub struct MicAttach {
    pub stream_id: u64,
    pub token: [u8; MIC_TOKEN_LEN],
}

impl std::fmt::Debug for MicAttach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicAttach").field("stream_id", &self.stream_id).field("token", &"[redacted]").finish()
    }
}

/// Write one `MicAttach` frame and wait for the 1-byte acceptance reply.
pub async fn send_attach<W: AsyncWrite + Unpin, R: AsyncRead + Unpin>(
    send: &mut W,
    recv: &mut R,
    attach: &MicAttach,
) -> Result<()> {
    let mut frame = [0u8; ATTACH_FRAME_LEN];
    frame[..8].copy_from_slice(&attach.stream_id.to_le_bytes());
    frame[8..].copy_from_slice(&attach.token);
    send.write_all(&frame).await.context("writing mic attach")?;
    send.flush().await.context("flushing mic attach")?;
    let mut reply = [0u8; 1];
    tokio::time::timeout(MIC_AUTH_WAIT, recv.read_exact(&mut reply))
        .await
        .context("timed out waiting for mic attach reply")?
        .context("reading mic attach reply")?;
    ensure!(reply[0] == 0, "daemon refused microphone stream attach");
    Ok(())
}

/// Read the next `MicAttach` frame from `recv`. Returns `Ok(None)` on clean EOF.
pub async fn read_attach<R: AsyncRead + Unpin>(recv: &mut R) -> Result<Option<MicAttach>> {
    let mut frame = [0u8; ATTACH_FRAME_LEN];
    let first = recv.read(&mut frame[..1]).await.context("reading mic attach")?;
    if first == 0 {
        return Ok(None);
    }
    recv.read_exact(&mut frame[1..]).await.context("reading mic attach body")?;
    let stream_id = u64::from_le_bytes(frame[..8].try_into().unwrap());
    let mut token = [0u8; MIC_TOKEN_LEN];
    token.copy_from_slice(&frame[8..]);
    Ok(Some(MicAttach { stream_id, token }))
}

/// Acknowledge (`ok = true`) or refuse (`ok = false`) a `MicAttach` frame.
pub async fn reply_attach<W: AsyncWrite + Unpin>(send: &mut W, ok: bool) -> Result<()> {
    let byte = if ok { 0u8 } else { 1u8 };
    send.write_all(&[byte]).await.context("writing mic attach reply")?;
    send.flush().await.context("flushing mic attach reply")?;
    Ok(())
}

impl Connection {
    /// Send one encoded microphone datagram if it is still fresh (`captured_at`
    /// within [`MIC_STALE_DROP`]) and fits the peer's datagram limit.
    /// Returns `Ok(false)` when dropped as stale or too large for the current
    /// path, and `Err` when the connection is closed.
    pub fn send_mic_datagram(&self, datagram: Bytes, captured_at: Instant) -> Result<bool> {
        if captured_at.elapsed() > MIC_STALE_DROP {
            return Ok(false);
        }
        ensure!(datagram.len() <= MAX_MIC_DATAGRAM, "mic datagram exceeds {MAX_MIC_DATAGRAM} bytes");
        if self.inner.max_datagram_size().is_some_and(|max| datagram.len() > max) {
            return Ok(false);
        }
        match self.inner.send_datagram(datagram) {
            Ok(()) => Ok(true),
            Err(quinn::SendDatagramError::TooLarge) => Ok(false),
            Err(quinn::SendDatagramError::UnsupportedByPeer | quinn::SendDatagramError::Disabled) => {
                bail!("peer does not support microphone datagrams")
            }
            Err(quinn::SendDatagramError::ConnectionLost(e)) => bail!("{}", self.ended_as(&e)),
        }
    }

    /// Receive the next microphone datagram from this `yori-mic/1` connection.
    pub async fn recv_mic_datagram(&self) -> Result<Bytes, Ended> {
        self.inner.read_datagram().await.map_err(|e| self.ended_as(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::DeviceKey;
    use crate::quic::{ALPN_MIC_1, Alpn, Dialer, Listener, MIC_PER_KEY, Timers};
    use crate::tls::Expect;

    #[tokio::test]
    async fn mic_datagrams_and_attach_work_on_dedicated_pool() {
        let server_key = DeviceKey::generate().unwrap();
        let client_key = DeviceKey::generate().unwrap();
        let mut listener = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &server_key,
            Timers::default(),
            std::sync::Arc::new(|_| {}),
            None,
        )
        .unwrap();
        let addr = listener.local_addr().to_string();
        let dialer = Dialer::new(client_key, Timers::default());

        let (c1, s1) = tokio::join!(
            dialer.dial("box", std::slice::from_ref(&addr), Expect::Key(server_key.public()), ALPN_MIC_1),
            listener.accept(),
        );
        let (c1, s1) = (c1.unwrap(), s1.unwrap());
        assert_eq!(s1.alpn(), Alpn::Mic(yori_proto::major::Major::One));

        let attach = MicAttach { stream_id: 77, token: [0xAB; MIC_TOKEN_LEN] };
        let server_task = tokio::spawn(async move {
            let (mut sw, mut sr) = s1.accept_stream(MIC_AUTH_WAIT).await.unwrap();
            let got = read_attach(&mut sr).await.unwrap().unwrap();
            assert_eq!(got, attach);
            reply_attach(&mut sw, true).await.unwrap();
            let dg = s1.recv_mic_datagram().await.unwrap();
            (dg, s1)
        });

        let (mut cw, mut cr) = c1.open_stream().await.unwrap();
        send_attach(&mut cw, &mut cr, &MicAttach { stream_id: 77, token: [0xAB; MIC_TOKEN_LEN] }).await.unwrap();
        let frame = yori_proto::mic::encode_datagram(77, 1, b"opus-pkt").unwrap();
        assert!(c1.send_mic_datagram(frame.clone(), Instant::now()).unwrap());
        // Stale frame is dropped without error.
        assert!(!c1.send_mic_datagram(frame.clone(), Instant::now() - Duration::from_millis(200)).unwrap());

        let (received, _s1_keep) = server_task.await.unwrap();
        assert_eq!(received, frame);

        // Pool::Mic caps connections per key at MIC_PER_KEY (2).
        let c2 = dialer
            .dial("box", std::slice::from_ref(&addr), Expect::Key(server_key.public()), ALPN_MIC_1)
            .await
            .unwrap();
        let _s2 = listener.accept().await.unwrap();
        assert_eq!(MIC_PER_KEY, 2);
        // A third concurrent mic connection is turned away by Pool::Mic.
        let c3 = dialer.dial("box", std::slice::from_ref(&addr), Expect::Key(server_key.public()), ALPN_MIC_1).await;
        if let Ok(c3) = c3 {
            let ended = c3.closed().await;
            assert!(matches!(ended, Ended::Busy(_)), "expected Busy, got {ended:?}");
        }
        c1.close();
        c2.close();
    }
}
