//! Helpers for microphone pass-through scenarios (S-222..S-225).

use anyhow::{Context as _, Result, bail, ensure};
use bytes::Bytes;
use std::path::Path;
use std::time::{Duration, Instant};
use yori_client::mic::{MIC_FRAME_SAMPLES, MicSession, MicStopReason};
use yori_client::{Attachment, Client, Event, Feature, SessionId, Size, StartTerminal, TerminalId};
use yori_daemon::mic::codec::OpusEncoder;

/// Build a shell `StartTerminal` in `session` (or a new session if `None`).
pub(super) fn start_shell(session: Option<SessionId>) -> StartTerminal {
    StartTerminal {
        session,
        folder: None,
        command: Some(vec!["/bin/sh".into()]),
        size: Size::new(80, 24),
        keep: None,
        conversation: None,
    }
}

/// Find a terminal's id and `mic_ready` flag in `client`'s session listing.
pub(super) fn find_terminal(client: &Client, session: &str, number: usize) -> Result<(TerminalId, bool)> {
    let sessions = client.sessions_now();
    let s = sessions.iter().find(|s| s.name == session).with_context(|| format!("session {session:?} not listed"))?;
    let t =
        s.terminals.get(number.saturating_sub(1)).with_context(|| format!("terminal {session}/{number} not listed"))?;
    Ok((t.id.clone(), t.mic_ready))
}

/// Wait until `client` advertises `Feature::Mic` and lists `session/number`.
pub(super) async fn wait_terminal(client: &Client, session: &str, number: usize) -> Result<(TerminalId, bool)> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if client.can(Feature::Mic)
            && let Ok(found) = find_terminal(client, session, number)
        {
            return Ok(found);
        }
        ensure!(Instant::now() < deadline, "timed out waiting for {session}/{number} with Feature::Mic");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Attach `client` to `tid` at 80×24.
pub(super) async fn attach_term(client: &Client, tid: &TerminalId) -> Result<Attachment> {
    client.attach(tid, Size::new(80, 24)).await.context("attaching to terminal")
}

/// Stream `frames` × 20 ms of a 440 Hz sine wave encoded as Opus CBR 24 kbps.
pub(super) async fn stream_tone(session: &MicSession, start_seq: u32, frames: u32) -> Result<()> {
    let mut enc = OpusEncoder::new()?;
    let mut ticker = tokio::time::interval(Duration::from_millis(20));
    for i in 0..frames {
        ticker.tick().await;
        let seq = start_seq + i;
        let pcm: Vec<i16> = (0..MIC_FRAME_SAMPLES)
            .map(|s| {
                let t = (seq as usize * MIC_FRAME_SAMPLES + s) as f32 / 48_000.0;
                ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 14_000.0) as i16
            })
            .collect();
        let pkt = enc.encode_frame(&pcm)?;
        session.send(seq, Bytes::from(pkt), Instant::now())?;
    }
    Ok(())
}

/// Compute peak absolute amplitude of raw 16-bit little-endian PCM bytes.
pub(super) fn pcm_s16le_peak(path: &Path) -> Result<(usize, u16)> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let peak = raw.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c).unsigned_abs()).max().unwrap_or(0);
    Ok((raw.len(), peak))
}

/// Wait for an attachment event matching `pred` within `timeout`.
pub(super) async fn wait_event<F>(att: &mut Attachment, timeout: Duration, mut pred: F) -> Result<Event>
where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match tokio::time::timeout_at(deadline, att.next()).await {
            Ok(Some(ev)) if pred(&ev) => return Ok(ev),
            Ok(Some(_)) => continue,
            Ok(None) => bail!("attachment closed before expected event"),
            Err(_) => bail!("timed out waiting for expected attachment event"),
        }
    }
}

/// Wait until `att` receives `Event::MicStopped(expected)`.
pub(super) async fn expect_mic_stopped(att: &mut Attachment, expected: MicStopReason) -> Result<()> {
    let ev = wait_event(att, Duration::from_secs(5), |e| matches!(e, Event::MicStopped(_))).await?;
    ensure!(ev == Event::MicStopped(expected), "expected MicStopped({expected:?}), got {ev:?}");
    Ok(())
}
