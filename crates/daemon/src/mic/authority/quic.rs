//! `yori-mic/1` QUIC audio connection authentication, reattach loop, and
//! datagram forwarding for [`super::MicHub`].

use super::{MicHub, ct_eq_32};
use crate::Daemon;
use crate::grant::Peer;
use crate::log::log;
use std::sync::{Arc, Mutex};
use yori_net::quic::mic::{MIC_AUTH_WAIT, read_attach, reply_attach};
use yori_net::quic::{Connection, Said};
use yori_proto::mic::{MIC_TOKEN_LEN, MicAudio, MicStopReason, decode_datagram};

impl MicHub {
    /// Serve an incoming `yori-mic/1` QUIC connection (dedicated audio path).
    pub async fn serve_quic_mic(self: Arc<Self>, daemon: Arc<Daemon>, conn: Connection, refusals: Arc<Said>) {
        if !admit_quic_mic(&daemon, &conn, &refusals) {
            return;
        }
        let peer_key = conn.peer();
        let Some((sw, sr, first_id)) = self.authenticate_quic_mic(&daemon, &conn, peer_key).await else {
            return;
        };
        let active_stream = Arc::new(Mutex::new(first_id));
        let auth_task = self.spawn_reattach_loop(peer_key, sw, sr, active_stream.clone());
        while let Ok(raw) = conn.recv_mic_datagram().await {
            if let Ok(audio) = decode_datagram(raw)
                && audio.stream_id == *active_stream.lock().unwrap()
            {
                self.forward_quic_audio(&daemon, peer_key, audio);
            }
        }
        auth_task.abort();
        let lost_id = *active_stream.lock().unwrap();
        self.revoke_lost_quic_stream(&daemon, peer_key, lost_id).await;
        conn.close();
    }

    async fn authenticate_quic_mic(
        &self,
        daemon: &Daemon,
        conn: &Connection,
        peer_key: yori_net::PublicKey,
    ) -> Option<(yori_net::quic::SendStream, yori_net::quic::RecvStream, u64)> {
        let (mut sw, mut sr) = match conn.accept_stream(MIC_AUTH_WAIT).await {
            Ok(s) => s,
            Err(e) => {
                log!(
                    daemon.config.log,
                    "yori: mic connection from {} timed out: {e:#}",
                    peer_key.fingerprint().short()
                );
                conn.close();
                return None;
            }
        };
        let first = match tokio::time::timeout(MIC_AUTH_WAIT, read_attach(&mut sr)).await {
            Ok(Ok(Some(a))) => a,
            _ => {
                conn.refuse("no mic stream attach presented in time");
                return None;
            }
        };
        if !self.verify_attach(peer_key, first.stream_id, &first.token) {
            let _ = reply_attach(&mut sw, false).await;
            conn.refuse("invalid microphone stream token");
            return None;
        }
        if reply_attach(&mut sw, true).await.is_err() {
            conn.close();
            return None;
        }
        Some((sw, sr, first.stream_id))
    }

    fn spawn_reattach_loop(
        self: &Arc<Self>,
        peer_key: yori_net::PublicKey,
        mut sw: yori_net::quic::SendStream,
        mut sr: yori_net::quic::RecvStream,
        active_stream: Arc<Mutex<u64>>,
    ) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            while let Ok(Some(next)) = read_attach(&mut sr).await {
                let ok = hub.verify_attach(peer_key, next.stream_id, &next.token);
                if ok {
                    *active_stream.lock().unwrap() = next.stream_id;
                }
                if reply_attach(&mut sw, ok).await.is_err() {
                    break;
                }
            }
        })
    }

    async fn revoke_lost_quic_stream(&self, daemon: &Daemon, peer_key: yori_net::PublicKey, lost_id: u64) {
        let lost_auth = self.streams.lock().unwrap().get(&lost_id).cloned();
        if let Some(auth) = lost_auth
            && matches!(auth.peer, Peer::Key { key, .. } if key == peer_key)
            && let Some(term) = daemon.terminal_by_id(auth.terminal_id)
        {
            // Only revoke if this exact connection still holds the terminal's
            // mic; `revoke_mic_if` fires `on_terminal_mic_revoked` with the
            // exact stream id so no wildcard stop can kill a newer stream.
            let _ = term.revoke_mic_if(auth.conn_id, MicStopReason::StreamLost);
        }
    }

    fn verify_attach(&self, peer_key: yori_net::PublicKey, stream_id: u64, token: &[u8; MIC_TOKEN_LEN]) -> bool {
        self.streams
            .lock()
            .unwrap()
            .get(&stream_id)
            .is_some_and(|s| matches!(s.peer, Peer::Key { key, .. } if key == peer_key) && ct_eq_32(&s.token, token))
    }

    fn forward_quic_audio(&self, daemon: &Daemon, peer_key: yori_net::PublicKey, audio: MicAudio) {
        let auth = self.streams.lock().unwrap().get(&audio.stream_id).cloned();
        let Some(auth) = auth else { return };
        if !matches!(auth.peer, Peer::Key { key, .. } if key == peer_key) {
            return;
        }
        let Some(term) = daemon.terminal_by_id(auth.terminal_id) else { return };
        if term.control_generation() != auth.control_generation {
            return;
        }
        if let Some(sup) = &self.supervisor {
            sup.try_send_audio(auth.terminal_id, audio.stream_id, audio.seq, audio.payload.to_vec());
        }
    }
}

fn admit_quic_mic(daemon: &Daemon, conn: &Connection, refusals: &Said) -> bool {
    if let Err(e) = daemon.admit(&conn.peer()) {
        let why = format!("{e:#}");
        refusals.note("untrusted", || {
            format!("yori: refused mic from {} ({}): {why}", conn.peer().fingerprint().short(), conn.remote())
        });
        conn.refuse(&why);
        return false;
    }
    true
}
