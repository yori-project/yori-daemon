//! Private local IPC protocol between `yori-daemon` and the isolated
//! `yori mic` helper process over `$YORI_HOME/mic/control.sock`.

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// Maximum control frame size between daemon and `yori mic` (256 KiB).
pub const MAX_CONTROL_FRAME: usize = 256 << 10;

/// Messages sent from `yori-daemon` to `yori mic`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToHelper {
    /// Register a newly spawned `mic_ready` terminal and its expected token hash.
    RegisterTerminal { terminal_id: u64, token_hash: [u8; 32], host_pulse: Option<String> },
    /// Remove a terminal's virtual microphone socket and ALSA config.
    UnregisterTerminal { terminal_id: u64 },
    /// Sync the full list of live `mic_ready` terminals after a `yori restart` handover.
    SyncTerminals { live: Vec<TerminalSpec> },
    /// Authorize a live passed-through stream for `terminal_id`.
    StartStream { terminal_id: u64, stream_id: u64 },
    /// Immediately stop and flush all buffered audio for `terminal_id`.
    StopStream { terminal_id: u64, stream_id: u64 },
    /// Deliver one Opus CBR frame for an active stream.
    AudioFrame { terminal_id: u64, stream_id: u64, seq: u32, payload: Vec<u8> },
    /// Ask `yori mic` to shut down cleanly (used on daemon stop, never handover).
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalSpec {
    pub terminal_id: u64,
    pub token_hash: [u8; 32],
    pub host_pulse: Option<String>,
}

/// Messages sent from `yori mic` back to `yori-daemon`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FromHelper {
    /// Sent once right after connecting so the daemon knows the helper is ready.
    Ready { pid: u32 },
    /// Reported whenever a terminal's uncorked capture stream count toggles 0 <-> ≥1.
    RecordingState { terminal_id: u64, recording: bool },
}

pub async fn write_frame<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, msg: &T) -> Result<()> {
    let bytes = postcard::to_stdvec(msg).context("encoding mic helper frame")?;
    ensure!(bytes.len() <= MAX_CONTROL_FRAME, "mic helper frame too large ({})", bytes.len());
    w.write_all(&(bytes.len() as u32).to_be_bytes()).await.context("writing mic helper frame length")?;
    w.write_all(&bytes).await.context("writing mic helper frame body")?;
    w.flush().await.context("flushing mic helper frame")?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<Option<T>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e).context("reading mic helper frame length"),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    ensure!(len <= MAX_CONTROL_FRAME, "mic helper frame exceeds {MAX_CONTROL_FRAME} bytes ({len})");
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.context("reading mic helper frame body")?;
    let msg = postcard::from_bytes(&buf).context("decoding mic helper frame")?;
    Ok(Some(msg))
}
