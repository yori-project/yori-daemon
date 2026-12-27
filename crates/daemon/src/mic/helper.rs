//! Isolated `yori mic` helper process (`yori mic --home <YORI_HOME>`).
//!
//! Runs separately from `yori-daemon` and `yori holder` so:
//! - active PulseAudio recordings survive `yori restart` handovers without
//!   dropping open client sockets;
//! - any crash in PulseAudio wire parsing or unsafe Opus decoding is contained
//!   without terminating terminals or the daemon.

use super::alsa;
use super::audio_bus::AudioBus;
use super::control::{FromHelper, TerminalSpec, ToHelper, read_frame, write_frame};
use crate::holder::sweep::TokenHash;
use anyhow::{Context as _, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

#[cfg(target_os = "linux")]
use super::pulse_server::{TerminalMicServer, spawn_terminal_listener};

/// Directory under `YORI_HOME` holding the mic control socket and per-terminal
/// virtual microphone sockets and `.asoundrc` files (mode `0700`).
pub fn mic_dir(home: &Path) -> PathBuf {
    home.join("mic")
}

/// Control socket path (`$YORI_HOME/mic/control.sock`).
pub fn control_socket(home: &Path) -> PathBuf {
    mic_dir(home).join("control.sock")
}

/// Per-terminal PulseAudio socket path (`$YORI_HOME/mic/<terminal-id>.sock`).
pub fn terminal_socket(home: &Path, terminal_id: u64) -> PathBuf {
    mic_dir(home).join(format!("{terminal_id}.sock"))
}

/// Per-terminal ALSA config path (`$YORI_HOME/mic/<terminal-id>.asoundrc`).
pub fn terminal_asoundrc(home: &Path, terminal_id: u64) -> PathBuf {
    mic_dir(home).join(format!("{terminal_id}.asoundrc"))
}

struct RegisteredTerminal {
    bus: Arc<AudioBus>,
    #[cfg(target_os = "linux")]
    server: Arc<TerminalMicServer>,
    task: Option<tokio::task::JoinHandle<()>>,
    sock_path: PathBuf,
    alsa_path: PathBuf,
}

impl Drop for RegisteredTerminal {
    fn drop(&mut self) {
        self.bus.stop_stream(0);
        #[cfg(target_os = "linux")]
        self.server.shutdown();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        let _ = std::fs::remove_file(&self.sock_path);
        let _ = std::fs::remove_file(&self.alsa_path);
    }
}

/// Run the isolated `yori mic` helper process until told `ToHelper::Shutdown`.
pub async fn run_helper(home: PathBuf) -> Result<()> {
    let dir = mic_dir(&home);
    ensure_private_dir(&dir)?;
    let ctrl_path = control_socket(&home);
    let _ = std::fs::remove_file(&ctrl_path);
    let listener = UnixListener::bind(&ctrl_path).with_context(|| format!("binding {}", ctrl_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&ctrl_path, std::fs::Permissions::from_mode(0o600))?;
    }
    // Signal readiness to the launching daemon (same convention as `yori holder`).
    println!("ready");
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let (rec_tx, mut rec_rx) = mpsc::unbounded_channel::<(u64, bool)>();
    let mut terminals: HashMap<u64, RegisteredTerminal> = HashMap::new();

    // Accept daemon control connections in a loop so `yori restart` handovers
    // reconnect seamlessly without closing any terminal's PulseAudio streams.
    // Exit cleanly if no daemon connects while orphaned or when no terminals remain.
    loop {
        let Some(stream) = accept_daemon(&listener, &ctrl_path, &home).await else { break };
        let shutdown = serve_daemon_conn(stream, &home, &mut terminals, &mut rec_rx, &rec_tx).await;
        if shutdown || terminals.is_empty() {
            break;
        }
    }
    drop(terminals);
    let _ = std::fs::remove_file(&ctrl_path);
    Ok(())
}

/// Wait for a daemon to connect on `control.sock`, exiting if the home or socket
/// disappears or no daemon reconnects within 30 s.
async fn accept_daemon(listener: &UnixListener, ctrl_path: &Path, home: &Path) -> Option<tokio::net::UnixStream> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut check = tokio::time::interval(std::time::Duration::from_secs(1));
    check.tick().await;
    loop {
        tokio::select! {
            accepted = listener.accept() => return accepted.ok().map(|(s, _)| s),
            _ = check.tick() => {
                if !home.exists() || !ctrl_path.exists() || tokio::time::Instant::now() >= deadline {
                    return None;
                }
            }
        }
    }
}

async fn serve_daemon_conn(
    stream: tokio::net::UnixStream,
    home: &Path,
    terminals: &mut HashMap<u64, RegisteredTerminal>,
    rec_rx: &mut mpsc::UnboundedReceiver<(u64, bool)>,
    rec_tx: &mpsc::UnboundedSender<(u64, bool)>,
) -> bool {
    let (mut rd, mut wr) = stream.into_split();
    let _ = write_frame(&mut wr, &FromHelper::Ready { pid: std::process::id() }).await;
    let mut shutdown = false;
    loop {
        tokio::select! {
            incoming = read_frame::<_, ToHelper>(&mut rd) => {
                match incoming {
                    Ok(Some(ToHelper::Shutdown)) => {
                        shutdown = true;
                        break;
                    }
                    Ok(Some(cmd)) => handle_control(home, cmd, terminals, rec_tx),
                    Ok(None) | Err(_) => break,
                }
            }
            Some((terminal_id, recording)) = rec_rx.recv() => {
                if write_frame(&mut wr, &FromHelper::RecordingState { terminal_id, recording }).await.is_err() {
                    break;
                }
            }
        }
    }
    // Always flush every terminal's AudioBus on disconnect/shutdown so zero
    // buffered audio bleeds after daemon loss or handover.
    for reg in terminals.values() {
        reg.bus.stop_stream(0);
    }
    shutdown
}

fn handle_control(
    home: &Path,
    cmd: ToHelper,
    terminals: &mut HashMap<u64, RegisteredTerminal>,
    rec_tx: &mpsc::UnboundedSender<(u64, bool)>,
) {
    match cmd {
        ToHelper::RegisterTerminal { terminal_id, token_hash, host_pulse } => {
            register_terminal(home, TerminalSpec { terminal_id, token_hash, host_pulse }, terminals, rec_tx);
        }
        ToHelper::UnregisterTerminal { terminal_id } => {
            terminals.remove(&terminal_id);
        }
        ToHelper::SyncTerminals { live } => sync_terminals(home, live, terminals, rec_tx),
        ToHelper::StartStream { terminal_id, stream_id } => {
            if let Some(reg) = terminals.get(&terminal_id) {
                reg.bus.start_stream(stream_id);
            }
        }
        ToHelper::StopStream { terminal_id, stream_id } => {
            if let Some(reg) = terminals.get(&terminal_id) {
                reg.bus.stop_stream(stream_id);
            }
        }
        ToHelper::AudioFrame { terminal_id, stream_id, seq, payload } => {
            if let Some(reg) = terminals.get(&terminal_id) {
                reg.bus.push_opus(stream_id, seq, &payload);
            }
        }
        ToHelper::Shutdown => {}
    }
}

fn sync_terminals(
    home: &Path,
    live: Vec<TerminalSpec>,
    terminals: &mut HashMap<u64, RegisteredTerminal>,
    rec_tx: &mpsc::UnboundedSender<(u64, bool)>,
) {
    let keep: HashSet<u64> = live.iter().map(|t| t.terminal_id).collect();
    terminals.retain(|id, _| keep.contains(id));
    for spec in live {
        if !terminals.contains_key(&spec.terminal_id) {
            register_terminal(home, spec, terminals, rec_tx);
        }
    }
    // Re-announce any surviving uncorked recordings to the newly connected daemon
    // after `yori restart`.
    #[cfg(target_os = "linux")]
    for (&id, reg) in terminals.iter() {
        if reg.server.is_recording() {
            let _ = rec_tx.send((id, true));
        }
    }
}

fn register_terminal(
    home: &Path,
    spec: TerminalSpec,
    terminals: &mut HashMap<u64, RegisteredTerminal>,
    rec_tx: &mpsc::UnboundedSender<(u64, bool)>,
) {
    if terminals.contains_key(&spec.terminal_id) {
        return;
    }
    let sock_path = terminal_socket(home, spec.terminal_id);
    let alsa_path = terminal_asoundrc(home, spec.terminal_id);
    let _ = alsa::write_asoundrc(&alsa_path, &sock_path, spec.host_pulse.as_deref());
    let bus = Arc::new(AudioBus::default());
    #[cfg(target_os = "linux")]
    let (server, task) = {
        let srv = TerminalMicServer::new(
            spec.terminal_id,
            TokenHash(spec.token_hash),
            spec.host_pulse,
            bus.clone(),
            rec_tx.clone(),
        );
        let task = spawn_terminal_listener(&sock_path, srv.clone()).ok();
        (srv, task)
    };
    #[cfg(not(target_os = "linux"))]
    let task = {
        let _ = (rec_tx, TokenHash(spec.token_hash));
        None
    };
    terminals.insert(
        spec.terminal_id,
        RegisteredTerminal {
            bus,
            #[cfg(target_os = "linux")]
            server,
            task,
            sock_path,
            alsa_path,
        },
    );
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}
