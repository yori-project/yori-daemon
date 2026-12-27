//! Daemon-side microphone authority hub: manages active stream tokens,
//! `yori-mic/1` QUIC datagram ingestion, local socket audio frames, 30 s
//! session-history coalescing, and helper lifecycle callbacks (M10i Q3–Q6).

mod quic;

use super::alsa::has_alsa_pulse_plugin;
use super::control::TerminalSpec;
use super::supervisor::{MicEvents, MicSupervisor};
use crate::Daemon;
use crate::conn::Conn;
use crate::grant::{MadeFrom, Peer};
use crate::holder::sweep::TokenHash;
use crate::terminal::{Person, Terminal};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use yori_proto::Happened;
use yori_proto::mic::{MAX_MIC_AUDIO_PAYLOAD, MIC_TOKEN_LEN, MicAudio, MicStart, MicStarted, MicStopReason};

/// Coalescing window for `Happened::MicUsed` entries per `(session, terminal, person)`.
const HISTORY_COALESCE: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct AuthorizedStream {
    pub(super) terminal_id: u64,
    pub(super) conn_id: u64,
    pub(super) peer: Peer,
    pub(super) token: [u8; MIC_TOKEN_LEN],
    pub(super) control_generation: u64,
}

#[derive(PartialEq, Eq, Hash)]
struct CoalescedKey {
    session_id: u64,
    terminal_id: u64,
    person_key: String,
}

pub struct MicHub {
    home: Option<PathBuf>,
    pub(super) supervisor: Option<Arc<MicSupervisor>>,
    /// Active streams by `stream_id`.
    pub(super) streams: Mutex<HashMap<u64, AuthorizedStream>>,
    /// Active `stream_id` per `terminal_id` (at most one per terminal).
    by_terminal: Mutex<HashMap<u64, u64>>,
    /// Coalescing timestamps for `Happened::MicUsed` entries.
    history_window: Mutex<HashMap<CoalescedKey, Instant>>,
}

impl MicHub {
    pub fn new(home: Option<PathBuf>, yori_bin: Option<PathBuf>) -> Arc<Self> {
        let supervisor = home.clone().map(|h| MicSupervisor::new(h, yori_bin));
        Arc::new(Self {
            home,
            supervisor,
            streams: Mutex::new(HashMap::new()),
            by_terminal: Mutex::new(HashMap::new()),
            history_window: Mutex::new(HashMap::new()),
        })
    }

    /// Wire helper event callbacks back to `daemon`.
    pub fn wire_events(&self, daemon: Weak<Daemon>) {
        if let Some(sup) = &self.supervisor {
            sup.set_events(Arc::new(DaemonMicEvents { daemon }));
        }
    }

    /// Home directory used for per-terminal virtual mic sockets (`None` only if
    /// temp creation failed).
    pub fn helper_home(&self) -> Option<PathBuf> {
        self.home.clone()
    }

    /// Register a newly spawned Linux terminal with `yori mic`.
    pub async fn register_terminal(&self, terminal_id: u64, token_hash: TokenHash, host_pulse: Option<String>) -> bool {
        let Some(sup) = &self.supervisor else { return false };
        sup.register_terminal(TerminalSpec { terminal_id, token_hash: token_hash.0, host_pulse }).await.is_ok()
    }

    /// Unregister a terminal whose program has ended.
    pub async fn unregister_terminal(&self, terminal_id: u64) {
        self.clear_terminal_tokens(terminal_id);
        if let Some(sup) = &self.supervisor {
            sup.unregister_terminal(terminal_id).await;
        }
    }

    /// Sync all live `mic_ready` terminals to `yori mic` after a `yori restart`.
    pub async fn sync_terminals(&self, live: Vec<TerminalSpec>) {
        if let Some(sup) = &self.supervisor {
            sup.sync_terminals(live).await;
        }
    }

    /// Detach helper without shutting it down (for `yori restart` handover).
    pub async fn detach_for_handover(&self) {
        self.streams.lock().unwrap().clear();
        self.by_terminal.lock().unwrap().clear();
        if let Some(sup) = &self.supervisor {
            sup.detach_for_handover().await;
        }
    }

    /// Shut down `yori mic` cleanly (on daemon stop).
    pub async fn shutdown(&self) {
        self.streams.lock().unwrap().clear();
        self.by_terminal.lock().unwrap().clear();
        if let Some(sup) = &self.supervisor {
            sup.shutdown().await;
        }
    }

    /// Handle `ClientMsg::MicStart` on a terminal's channel.
    pub(crate) async fn start_mic(
        &self,
        daemon: &Daemon,
        conn: &Conn,
        terminal: &Arc<Terminal>,
        _start: MicStart,
    ) -> Result<MicStarted> {
        // Human-only initiation: programs running inside a terminal cannot turn
        // on a person's microphone (M10i Q4).
        if !matches!(conn.caller, MadeFrom::Outside) {
            bail!("programs inside a terminal cannot start the microphone");
        }
        let Some(sup) = &self.supervisor else {
            bail!("microphone pass-through is not available on this machine");
        };
        let claimed = terminal.claim_mic(conn.id)?;
        let terminal_id = terminal.id();

        // Replace any previous stream token on this terminal (e.g. same-person takeover).
        self.clear_terminal_tokens(terminal_id);

        let stream_id = random_u64()?;
        let mut token = [0u8; MIC_TOKEN_LEN];
        getrandom::fill(&mut token).map_err(|e| anyhow::anyhow!("generating mic token: {e}"))?;

        if let Err(err) = sup.start_stream(terminal_id, stream_id).await {
            terminal.release_mic(conn.id);
            return Err(err);
        }
        // Re-verify after awaiting the helper: if control moved or the caller
        // detached while starting, immediately stop the stream and abort.
        if terminal.mic_holder() != Some(conn.id) || terminal.control_generation() != claimed.control_generation {
            sup.stop_stream(terminal_id, stream_id).await;
            bail!("microphone start cancelled because control changed");
        }
        let auth = AuthorizedStream {
            terminal_id,
            conn_id: conn.id,
            peer: conn.peer,
            token,
            control_generation: claimed.control_generation,
        };
        self.streams.lock().unwrap().insert(stream_id, auth);
        self.by_terminal.lock().unwrap().insert(terminal_id, stream_id);

        self.record_history(daemon, &claimed);
        Ok(MicStarted {
            stream_id,
            token,
            control_generation: claimed.control_generation,
            alsa_pulse_plugin: has_alsa_pulse_plugin(),
            shared_machine_editors: daemon.has_shared_editors(),
        })
    }

    /// Handle `ClientMsg::MicStop` on a terminal's channel.
    pub async fn stop_mic(&self, terminal: &Arc<Terminal>, conn_id: u64) {
        if terminal.release_mic(conn_id) {
            self.stop_terminal_stream(terminal.id()).await;
        }
    }

    /// Immediately stop and flush the helper's audio buffer for `terminal_id`
    /// whenever `Terminal` revokes a mic holder (control move, detach, exit).
    pub fn on_terminal_mic_revoked(&self, terminal_id: u64) {
        let old = self.clear_terminal_tokens(terminal_id);
        if let (Some(sup), Some(stream_id)) = (self.supervisor.clone(), old)
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                sup.stop_stream(terminal_id, stream_id).await;
            });
        }
    }

    /// Handle `ClientMsg::MicAudio` received over a local Unix socket or
    /// in-process connection.
    pub fn handle_local_audio(&self, conn_id: u64, terminal: &Arc<Terminal>, audio: MicAudio) {
        if audio.payload.is_empty() || audio.payload.len() > MAX_MIC_AUDIO_PAYLOAD {
            return;
        }
        let terminal_id = terminal.id();
        let control_gen = terminal.control_generation();
        let valid = self.streams.lock().unwrap().get(&audio.stream_id).is_some_and(|s| {
            s.terminal_id == terminal_id && s.conn_id == conn_id && s.control_generation == control_gen
        });
        if valid && let Some(sup) = &self.supervisor {
            sup.try_send_audio(terminal_id, audio.stream_id, audio.seq, audio.payload.to_vec());
        }
    }

    pub(super) async fn stop_terminal_stream(&self, terminal_id: u64) {
        let old = self.clear_terminal_tokens(terminal_id);
        if let Some(sup) = &self.supervisor {
            sup.stop_stream(terminal_id, old.unwrap_or(0)).await;
        }
    }

    fn clear_terminal_tokens(&self, terminal_id: u64) -> Option<u64> {
        let old = self.by_terminal.lock().unwrap().remove(&terminal_id);
        if let Some(id) = old {
            self.streams.lock().unwrap().remove(&id);
        }
        old
    }

    fn record_history(&self, daemon: &Daemon, claimed: &crate::terminal::mic::ClaimedMic) {
        let person_key = match claimed.who.fingerprint {
            Some(fp) => format!("{}:{}", claimed.who.name, fp.short()),
            None => claimed.who.name.clone(),
        };
        let key = CoalescedKey { session_id: claimed.session_id, terminal_id: claimed.terminal_id, person_key };
        let now = Instant::now();
        let mut windows = self.history_window.lock().unwrap();
        if windows.get(&key).is_some_and(|&prev| now.duration_since(prev) < HISTORY_COALESCE) {
            return;
        }
        windows.insert(key, now);
        drop(windows);
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let by = claimed.who.told(Person::Owner);
        daemon.history.record(
            claimed.session_id,
            &claimed.session_name,
            Happened::MicUsed {
                terminal: claimed.terminal_id,
                address: claimed.address.clone(),
                by,
                times: 1,
                last: at_ms,
            },
        );
    }
}

struct DaemonMicEvents {
    daemon: Weak<Daemon>,
}

impl MicEvents for DaemonMicEvents {
    fn on_recording(&self, terminal_id: u64, recording: bool) {
        let Some(daemon) = self.daemon.upgrade() else { return };
        if let Some(term) = daemon.terminal_by_id(terminal_id) {
            term.set_mic_recording(recording);
        }
    }

    fn on_helper_lost(&self) {
        let Some(daemon) = self.daemon.upgrade() else { return };
        daemon.revoke_all_mics(MicStopReason::HelperUnavailable);
    }
}

fn random_u64() -> Result<u64> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("generating stream id: {e}"))?;
    let val = u64::from_le_bytes(bytes);
    Ok(if val == 0 { 1 } else { val })
}

pub(super) fn ct_eq_32(a: &[u8; MIC_TOKEN_LEN], b: &[u8; MIC_TOKEN_LEN]) -> bool {
    let diff = a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | std::hint::black_box(*x ^ *y));
    std::hint::black_box(diff) == 0
}
