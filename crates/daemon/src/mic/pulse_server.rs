//! Linux PulseAudio native-protocol server for one terminal's virtual
//! microphone (`$YORI_HOME/mic/<terminal-id>.sock`, M10i Q2–Q3).
//!
//! Source precedence on every 20 ms capture tick:
//! 1. Passed live microphone from [`AudioBus`]
//! 2. Host machine's own PulseAudio/PipeWire default capture source (checked
//!    per connection so local Linux desktops keep working)
//! 3. Digital silence

#![cfg(target_os = "linux")]

mod format;
mod stream;
#[cfg(test)]
mod tests;

use super::audio_bus::AudioBus;
use super::peer_check;
use crate::holder::sweep::TokenHash;
use anyhow::{Context as _, Result};
use format::{send_ack, send_error, send_reply, server_info, sink_info, source_info};
use pulseaudio::protocol::{
    self, AuthReply, Command, LookupReply, MAX_VERSION, PulseError, SetClientNameReply, StatInfo,
};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use stream::{
    cork_record_stream, create_playback_stream, create_record_stream, delete_record_stream, send_record_latency,
};
use tokio::io::AsyncReadExt as _;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, mpsc};

/// Bounds per terminal socket (M10i Q3).
const MAX_CLIENTS_PER_TERMINAL: usize = 8;
pub(super) const MAX_RECORD_STREAMS_PER_TERMINAL: usize = 4;
const MAX_PULSE_PACKET: usize = 1 << 20;
pub(super) const TICK: Duration = Duration::from_millis(20);

/// State shared across all PulseAudio clients connected to one terminal socket.
pub struct TerminalMicServer {
    pub terminal_id: u64,
    pub expected_token: TokenHash,
    pub host_pulse: Option<String>,
    pub bus: Arc<AudioBus>,
    pub recording_tx: mpsc::UnboundedSender<(u64, bool)>,
    pub skip_peer_check: bool,
    clients: AtomicUsize,
    pub(super) record_streams: AtomicUsize,
    uncorked_streams: AtomicUsize,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl TerminalMicServer {
    pub fn new(
        terminal_id: u64,
        expected_token: TokenHash,
        host_pulse: Option<String>,
        bus: Arc<AudioBus>,
        recording_tx: mpsc::UnboundedSender<(u64, bool)>,
    ) -> Arc<Self> {
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        Arc::new(Self {
            terminal_id,
            expected_token,
            host_pulse,
            bus,
            recording_tx,
            skip_peer_check: false,
            clients: AtomicUsize::new(0),
            record_streams: AtomicUsize::new(0),
            uncorked_streams: AtomicUsize::new(0),
            shutdown_tx,
        })
    }

    /// Signal all connected PulseAudio clients and record pumps for this
    /// terminal to shut down immediately (called on `UnregisterTerminal`).
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Whether at least one uncorked capture stream is currently active.
    pub fn is_recording(&self) -> bool {
        self.uncorked_streams.load(Ordering::Acquire) > 0
    }

    pub(super) fn adjust_uncorked(&self, delta: isize) {
        let prev = if delta >= 0 {
            self.uncorked_streams.fetch_add(delta as usize, Ordering::AcqRel)
        } else {
            self.uncorked_streams.fetch_sub((-delta) as usize, Ordering::AcqRel)
        };
        let now = if delta >= 0 { prev + delta as usize } else { prev.saturating_sub((-delta) as usize) };
        if (prev == 0) != (now == 0) {
            let _ = self.recording_tx.send((self.terminal_id, now > 0));
        }
    }
}

/// Bind `$YORI_HOME/mic/<terminal-id>.sock` (mode `0600`) and spawn its accept loop.
pub fn spawn_terminal_listener(
    sock_path: &Path,
    server: Arc<TerminalMicServer>,
) -> Result<tokio::task::JoinHandle<()>> {
    let _ = std::fs::remove_file(sock_path);
    let listener = UnixListener::bind(sock_path).with_context(|| format!("binding {}", sock_path.display()))?;
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600))?;
    Ok(tokio::spawn(async move {
        let mut next_client_id = 1u32;
        while let Ok((stream, _)) = listener.accept().await {
            if !server.skip_peer_check && peer_check::verify_peer(&stream, &server.expected_token).is_err() {
                continue;
            }
            if server.clients.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS_PER_TERMINAL {
                server.clients.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let client_id = next_client_id;
            next_client_id = next_client_id.wrapping_add(1).max(1);
            let srv = server.clone();
            tokio::spawn(async move {
                let _ = serve_client(stream, client_id, srv.clone()).await;
                srv.clients.fetch_sub(1, Ordering::AcqRel);
            });
        }
    }))
}

pub(super) struct RecordHandle {
    pub(super) corked: bool,
    pub(super) stop: tokio::sync::watch::Sender<bool>,
    pub(super) cork_tx: tokio::sync::watch::Sender<bool>,
    pub(super) written_bytes: Arc<std::sync::atomic::AtomicU64>,
}

pub(super) struct ClientState {
    pub(super) id: u32,
    pub(super) authenticated: bool,
    pub(super) protocol_version: u16,
    pub(super) next_channel: u32,
    pub(super) records: HashMap<u32, RecordHandle>,
}

async fn serve_client(stream: UnixStream, client_id: u32, server: Arc<TerminalMicServer>) -> Result<()> {
    let (mut rd, wr) = stream.into_split();
    let wr = Arc::new(Mutex::new(wr));
    let mut state = ClientState {
        id: client_id,
        authenticated: false,
        protocol_version: 35,
        next_channel: 0,
        records: HashMap::new(),
    };
    let mut shutdown_rx = server.shutdown_tx.subscribe();
    let res = serve_client_loop(&server, &mut state, &mut rd, &wr, &mut shutdown_rx).await;
    // Always release uncorked/record counters and stop pumps on every exit path.
    cleanup_client_records(&server, &mut state);
    res
}

async fn serve_client_loop(
    server: &Arc<TerminalMicServer>,
    state: &mut ClientState,
    rd: &mut tokio::net::unix::OwnedReadHalf,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    loop {
        let packet = tokio::select! {
            biased;
            _ = shutdown_rx.changed() => break,
            pkt = read_pulse_packet(rd) => pkt?,
        };
        let Some((channel, payload)) = packet else {
            break;
        };
        if channel == u32::MAX {
            if !dispatch_packet(server, state, wr, &payload).await? {
                break;
            }
        } else if !payload.is_empty() {
            // Grant playback credit back so playback clients on Yori's socket do not stall.
            let _ = stream::send_playback_request(wr, channel, payload.len() as u32, state.protocol_version).await;
        }
    }
    Ok(())
}

async fn read_pulse_packet(rd: &mut tokio::net::unix::OwnedReadHalf) -> Result<Option<(u32, Vec<u8>)>> {
    let mut desc_buf = [0u8; protocol::DESCRIPTOR_SIZE];
    if rd.read_exact(&mut desc_buf).await.is_err() {
        return Ok(None);
    }
    let desc = protocol::read_descriptor(&mut Cursor::new(&desc_buf))?;
    if desc.length as usize > MAX_PULSE_PACKET {
        return Ok(None);
    }
    let mut payload = vec![0u8; desc.length as usize];
    if !payload.is_empty() && rd.read_exact(&mut payload).await.is_err() {
        return Ok(None);
    }
    Ok(Some((desc.channel, payload)))
}

async fn dispatch_packet(
    server: &Arc<TerminalMicServer>,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    payload: &[u8],
) -> Result<bool> {
    let (seq, cmd) = match Command::read_tag_prefixed(&mut Cursor::new(payload), state.protocol_version) {
        Ok(v) => v,
        Err(_) => {
            send_error(wr, u32::MAX, PulseError::Protocol).await?;
            return Ok(false);
        }
    };
    handle_command(server, state, wr, seq, cmd).await?;
    Ok(true)
}

fn cleanup_client_records(server: &TerminalMicServer, state: &mut ClientState) {
    for (_, rec) in state.records.drain() {
        let _ = rec.stop.send(true);
        server.record_streams.fetch_sub(1, Ordering::AcqRel);
        if !rec.corked {
            server.adjust_uncorked(-1);
        }
    }
}

async fn handle_command(
    server: &Arc<TerminalMicServer>,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    cmd: Command,
) -> Result<()> {
    if !state.authenticated {
        return handle_auth(state, wr, seq, cmd).await;
    }
    if handle_info_command(state, wr, seq, &cmd).await? {
        return Ok(());
    }
    handle_stream_command(server, state, wr, seq, cmd).await
}

async fn handle_auth(
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    cmd: Command,
) -> Result<()> {
    match cmd {
        Command::Auth(params) => {
            state.authenticated = true;
            state.protocol_version = params.version.min(MAX_VERSION);
            let reply = AuthReply { version: state.protocol_version, ..Default::default() };
            send_reply(wr, seq, &reply, state.protocol_version).await
        }
        _ => send_error(wr, seq, PulseError::AccessDenied).await,
    }
}

async fn handle_info_command(
    state: &ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    cmd: &Command,
) -> Result<bool> {
    let ver = state.protocol_version;
    match cmd {
        Command::SetClientName(_) => send_reply(wr, seq, &SetClientNameReply { client_id: state.id }, ver).await?,
        Command::GetServerInfo => send_reply(wr, seq, &server_info(), ver).await?,
        Command::GetSourceInfo(_) => send_reply(wr, seq, &source_info(), ver).await?,
        Command::GetSourceInfoList => send_reply(wr, seq, &vec![source_info()], ver).await?,
        Command::LookupSource(_) | Command::LookupSink(_) => send_reply(wr, seq, &LookupReply(0), ver).await?,
        Command::GetSinkInfo(_) => send_reply(wr, seq, &sink_info(), ver).await?,
        Command::GetSinkInfoList => send_reply(wr, seq, &vec![sink_info()], ver).await?,
        Command::Stat => send_reply(wr, seq, &StatInfo::default(), ver).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

async fn handle_stream_command(
    server: &Arc<TerminalMicServer>,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    cmd: Command,
) -> Result<()> {
    match cmd {
        Command::CreateRecordStream(params) => create_record_stream(server, state, wr, seq, params).await,
        Command::DeleteRecordStream(ch) => delete_record_stream(server, state, wr, seq, ch).await,
        Command::CorkRecordStream(p) => cork_record_stream(server, state, wr, seq, p.channel, p.cork).await,
        Command::GetRecordLatency(p) => send_record_latency(state, wr, seq, p.channel).await,
        Command::CreatePlaybackStream(params) => create_playback_stream(state, wr, seq, params).await,
        _ => send_ack(wr, seq).await,
    }
}
