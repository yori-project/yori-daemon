//! Daemon-side supervisor for the isolated `yori mic` helper process.
//!
//! Connects to an existing `$YORI_HOME/mic/control.sock` on restart handover
//! (keeping active recordings alive), or launches `yori mic --home <home>` in
//! its own session from the daemon's build copy. In-process tests may also run
//! the helper task directly inside the test process when no `yori` binary path
//! is configured.

use super::control::{FromHelper, TerminalSpec, ToHelper, read_frame, write_frame};
use super::helper::{control_socket, run_helper};
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::sync::{Mutex, mpsc};

/// Callback invoked when `yori mic` reports recording state or drops unexpectedly.
pub trait MicEvents: Send + Sync + 'static {
    fn on_recording(&self, terminal_id: u64, recording: bool);
    fn on_helper_lost(&self);
}

/// Manages the daemon's connection to its `yori mic` helper.
pub struct MicSupervisor {
    home: PathBuf,
    yori_bin: Option<PathBuf>,
    tx: Mutex<Option<mpsc::Sender<ToHelper>>>,
    events: std::sync::Mutex<Option<Arc<dyn MicEvents>>>,
    /// In-process fallback task handle for test daemons without a `yori` binary.
    in_process: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl MicSupervisor {
    pub fn new(home: PathBuf, yori_bin: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            home,
            yori_bin,
            tx: Mutex::new(None),
            events: std::sync::Mutex::new(None),
            in_process: Mutex::new(None),
        })
    }

    pub fn set_events(&self, events: Arc<dyn MicEvents>) {
        *self.events.lock().unwrap() = Some(events);
    }

    /// Ensure `yori mic` is running and connected, returning a sender for it.
    pub async fn ensure_connected(self: &Arc<Self>) -> Result<mpsc::Sender<ToHelper>> {
        let mut guard = self.tx.lock().await;
        if let Some(tx) = guard.as_ref()
            && !tx.is_closed()
        {
            return Ok(tx.clone());
        }
        let stream = match UnixStream::connect(control_socket(&self.home)).await {
            Ok(s) => s,
            Err(_) => {
                self.launch_helper().await?;
                connect_with_retry(&control_socket(&self.home)).await?
            }
        };
        let tx = self.attach_stream(stream);
        *guard = Some(tx.clone());
        Ok(tx)
    }

    pub async fn register_terminal(self: &Arc<Self>, spec: TerminalSpec) -> Result<()> {
        let tx = self.ensure_connected().await?;
        tx.send(ToHelper::RegisterTerminal {
            terminal_id: spec.terminal_id,
            token_hash: spec.token_hash,
            host_pulse: spec.host_pulse,
        })
        .await
        .context("sending RegisterTerminal to yori mic")
    }

    pub async fn unregister_terminal(self: &Arc<Self>, terminal_id: u64) {
        if let Some(tx) = self.tx.lock().await.clone() {
            let _ = tx.send(ToHelper::UnregisterTerminal { terminal_id }).await;
        }
    }

    pub async fn sync_terminals(self: &Arc<Self>, live: Vec<TerminalSpec>) {
        if live.is_empty() && !control_socket(&self.home).exists() {
            return;
        }
        if let Ok(tx) = self.ensure_connected().await {
            let _ = tx.send(ToHelper::SyncTerminals { live }).await;
        }
    }

    pub async fn start_stream(self: &Arc<Self>, terminal_id: u64, stream_id: u64) -> Result<()> {
        let tx = self.ensure_connected().await?;
        tx.send(ToHelper::StartStream { terminal_id, stream_id }).await.context("sending StartStream to yori mic")
    }

    pub async fn stop_stream(self: &Arc<Self>, terminal_id: u64, stream_id: u64) {
        if let Some(tx) = self.tx.lock().await.clone() {
            let _ = tx.send(ToHelper::StopStream { terminal_id, stream_id }).await;
        }
    }

    pub fn try_send_audio(&self, terminal_id: u64, stream_id: u64, seq: u32, payload: Vec<u8>) {
        if let Ok(guard) = self.tx.try_lock()
            && let Some(tx) = guard.as_ref()
        {
            // Non-blocking: drop frame rather than stalling QUIC receiver if helper is busy.
            let _ = tx.try_send(ToHelper::AudioFrame { terminal_id, stream_id, seq, payload });
        }
    }

    /// Detach without shutting down `yori mic` (used on `yori restart` handover).
    pub async fn detach_for_handover(&self) {
        *self.tx.lock().await = None;
    }

    /// Ask `yori mic` to shut down cleanly (used on daemon stop/drop).
    pub async fn shutdown(&self) {
        if let Some(tx) = self.tx.lock().await.take() {
            let _ = tx.send(ToHelper::Shutdown).await;
        }
        if let Some(task) = self.in_process.lock().await.take() {
            task.abort();
            let _ = std::fs::remove_file(control_socket(&self.home));
        }
    }

    async fn launch_helper(&self) -> Result<()> {
        if let Some(bin) = &self.yori_bin
            && bin.is_file()
        {
            spawn_external_helper(bin, &self.home).await?;
            return Ok(());
        }
        // In-process test daemon fallback: run the helper task on this runtime.
        let home = self.home.clone();
        let handle = tokio::spawn(async move {
            let _ = run_helper(home).await;
        });
        *self.in_process.lock().await = Some(handle);
        Ok(())
    }

    fn attach_stream(self: &Arc<Self>, stream: UnixStream) -> mpsc::Sender<ToHelper> {
        let (tx, mut rx) = mpsc::channel::<ToHelper>(128);
        let my_tx = tx.clone();
        let (mut rd, mut wr) = stream.into_split();
        let sup = Arc::downgrade(self);
        tokio::spawn(async move {
            let writer = tokio::spawn(async move {
                while let Some(msg) = rx.recv().await {
                    if write_frame(&mut wr, &msg).await.is_err() {
                        break;
                    }
                }
            });
            while let Ok(Some(msg)) = read_frame::<_, FromHelper>(&mut rd).await {
                let Some(sup) = sup.upgrade() else { break };
                if let FromHelper::RecordingState { terminal_id, recording } = msg
                    && let Some(ev) = sup.events.lock().unwrap().clone()
                {
                    ev.on_recording(terminal_id, recording);
                }
            }
            writer.abort();
            if let Some(sup) = sup.upgrade() {
                let mut guard = sup.tx.lock().await;
                let was_current = guard.as_ref().is_some_and(|cur| cur.same_channel(&my_tx));
                if was_current {
                    *guard = None;
                    drop(guard);
                    if let Some(ev) = sup.events.lock().unwrap().clone() {
                        ev.on_helper_lost();
                    }
                }
            }
        });
        tx
    }
}

async fn spawn_external_helper(bin: &Path, home: &Path) -> Result<()> {
    use std::process::Stdio;
    let mut std_cmd = crate::platform::command::new(bin);
    std_cmd.arg("mic").arg("--home").arg(home).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Run in its own session so daemon handover/exit never signals `yori mic`.
        unsafe {
            std_cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let mut cmd = tokio::process::Command::from(std_cmd);
    let mut child = cmd.spawn().with_context(|| format!("starting {} mic", bin.display()))?;
    if let Some(stdout) = child.stdout.take() {
        use tokio::io::{AsyncBufReadExt as _, BufReader};
        let mut line = String::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), BufReader::new(stdout).read_line(&mut line)).await;
    }
    Ok(())
}

async fn connect_with_retry(path: &Path) -> Result<UnixStream> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match UnixStream::connect(path).await {
            Ok(s) => return Ok(s),
            Err(e) if tokio::time::Instant::now() >= deadline => {
                return Err(e).with_context(|| format!("connecting to {}", path.display()));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(25)).await,
        }
    }
}
