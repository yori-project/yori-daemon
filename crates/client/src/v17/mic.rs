//! Warm `yori-mic/1` QUIC transport per remote machine (M10i Q5) and local
//! channel audio sender.

use super::attachment::Command;
use super::{Core, Remote, Way};
use crate::Error;
use bytes::Bytes;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use yori_net::quic::mic::{MIC_AUTH_WAIT, MicAttach, send_attach};
use yori_net::quic::{ALPN_MIC_1, Connection};
use yori_proto::mic::{MicAudio, MicStarted, encode_datagram};

/// Warm `yori-mic/1` QUIC connection + persistent auth stream kept open while
/// the user's global microphone is live so switching terminals on the same
/// machine needs no new QUIC handshake.
pub(super) struct WarmMic {
    conn: Arc<Connection>,
    send: yori_net::quic::SendStream,
    recv: yori_net::quic::RecvStream,
}

/// How [`crate::mic::MicSession`] delivers encoded Opus frames.
#[derive(Clone)]
pub(crate) enum MicTransport {
    Quic(Arc<Connection>),
    Local(mpsc::Sender<Command>),
}

impl MicTransport {
    pub(crate) fn send(&self, stream_id: u64, seq: u32, payload: Bytes, captured_at: Instant) -> Result<(), Error> {
        match self {
            MicTransport::Quic(conn) => {
                let dgram = encode_datagram(stream_id, seq, &payload).map_err(|e| Error::Refused(e.to_string()))?;
                conn.send_mic_datagram(dgram, captured_at).map(|_| ()).map_err(|_| Error::Disconnected)
            }
            MicTransport::Local(tx) => {
                let msg = Command::MicAudio(MicAudio { stream_id, seq, payload });
                match tx.try_send(msg) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
                    Err(mpsc::error::TrySendError::Closed(_)) => Err(Error::Closed),
                }
            }
        }
    }
}

impl Core {
    /// Bind a daemon-authorized `started` mic stream to the warm `yori-mic/1`
    /// QUIC connection (for remote machines) or the local terminal channel.
    pub(crate) async fn attach_mic_transport(
        &self,
        started: &MicStarted,
        local_commands: mpsc::Sender<Command>,
    ) -> Result<MicTransport, Error> {
        let Way::Remote(remote) = &self.way else {
            return Ok(MicTransport::Local(local_commands));
        };
        let attach = MicAttach { stream_id: started.stream_id, token: started.token };
        let mut guard = self.mic_quic.lock().await;
        if let Some(warm) = guard.as_mut() {
            if try_attach_on(warm, &attach).await {
                return Ok(MicTransport::Quic(warm.conn.clone()));
            }
            warm.conn.close();
            *guard = None;
        }
        let mut warm = dial_mic(remote).await?;
        if !try_attach_on(&mut warm, &attach).await {
            warm.conn.close();
            return Err(Error::Refused("remote machine rejected microphone stream token".into()));
        }
        let conn = warm.conn.clone();
        *guard = Some(warm);
        Ok(MicTransport::Quic(conn))
    }

    /// Close any cached warm `yori-mic/1` connection for this machine.
    pub(crate) async fn close_mic_transport(&self) {
        if let Some(warm) = self.mic_quic.lock().await.take() {
            warm.conn.close();
        }
    }
}

async fn dial_mic(remote: &Remote) -> Result<WarmMic, Error> {
    let reach = remote.listed.lock().unwrap().reach.clone();
    let conn = reach
        .dial(&remote.dialer, ALPN_MIC_1)
        .await
        .map_err(|e| Error::NoAnswer(format!("microphone audio connection failed: {e}")))?;
    let (send, recv) = conn.open_stream().await.map_err(|_| Error::Disconnected)?;
    Ok(WarmMic { conn: Arc::new(conn), send, recv })
}

async fn try_attach_on(warm: &mut WarmMic, attach: &MicAttach) -> bool {
    matches!(tokio::time::timeout(MIC_AUTH_WAIT, send_attach(&mut warm.send, &mut warm.recv, attach)).await, Ok(Ok(())))
}
