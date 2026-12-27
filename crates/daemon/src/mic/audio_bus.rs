//! Bounded per-terminal decoded audio buffer inside `yori mic`.
//!
//! Holds at most [`MAX_JITTER_FRAMES`] (5 × 20 ms = 100 ms) of 48 kHz mono
//! `f32` PCM frames for one active stream. Stopping a stream immediately
//! clears `active_stream_id` and flushes every buffered frame so zero audio
//! bleeds after a control hand-off or cutoff (M10i Q4).

use crate::mic::codec::{OpusDecoder, i16_to_f32};
use std::collections::VecDeque;
use std::sync::Mutex;
use yori_proto::mic::MIC_FRAME_SAMPLES;

/// Bounded jitter buffer: 5 × 20 ms = 100 ms max (M10i Q3).
pub const MAX_JITTER_FRAMES: usize = 5;
/// Maximum consecutive missing packets synthesized with Opus PLC before
/// falling back to silence.
const MAX_PLC_FRAMES: u32 = 3;

struct Inner {
    active_stream_id: Option<u64>,
    decoder: Option<OpusDecoder>,
    last_seq: Option<u32>,
    frames: VecDeque<Vec<f32>>,
    /// Sequence counter bumped on every `stop_stream` so listeners can detect
    /// cutoffs and flush their own resamplers.
    flush_epoch: u64,
}

/// Shared audio buffer for one terminal inside `yori mic`.
pub struct AudioBus {
    inner: Mutex<Inner>,
}

impl Default for AudioBus {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                active_stream_id: None,
                decoder: None,
                last_seq: None,
                frames: VecDeque::with_capacity(MAX_JITTER_FRAMES),
                flush_epoch: 0,
            }),
        }
    }
}

impl AudioBus {
    /// Activate a new authorized stream, resetting decoder state and clearing
    /// any stale frames from prior streams.
    pub fn start_stream(&self, stream_id: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.active_stream_id = Some(stream_id);
        inner.decoder = OpusDecoder::new().ok();
        inner.last_seq = None;
        inner.frames.clear();
        inner.flush_epoch = inner.flush_epoch.wrapping_add(1);
    }

    /// Immediately revoke `stream_id` (or any stream if `stream_id == 0`) and
    /// discard all buffered audio frames (zero post-cutoff bleed).
    pub fn stop_stream(&self, stream_id: u64) {
        let mut inner = self.inner.lock().unwrap();
        if stream_id == 0 || inner.active_stream_id == Some(stream_id) {
            inner.active_stream_id = None;
            inner.decoder = None;
            inner.last_seq = None;
            inner.frames.clear();
            inner.flush_epoch = inner.flush_epoch.wrapping_add(1);
        }
    }

    /// Decode and enqueue one Opus CBR packet for `stream_id`. Late packets
    /// from an inactive stream or older sequence numbers are silently dropped.
    pub fn push_opus(&self, stream_id: u64, seq: u32, payload: &[u8]) {
        let mut inner = self.inner.lock().unwrap();
        if inner.active_stream_id != Some(stream_id) {
            return;
        }
        let Some(gap) = next_seq_gap(inner.last_seq, seq) else { return };
        inner.last_seq = Some(seq);
        let Some(decoder) = inner.decoder.as_mut() else { return };
        let produced = decode_with_plc(decoder, gap, payload);
        for frame in produced {
            if inner.frames.len() >= MAX_JITTER_FRAMES {
                inner.frames.pop_front();
            }
            inner.frames.push_back(frame);
        }
    }

    /// Take the next 20 ms 48 kHz mono `f32` frame if a passed mic stream is
    /// currently live. Returns `(Some(frame), flush_epoch)` when live (yielding
    /// silence if temporarily jitter-empty while live), or `(None, flush_epoch)`
    /// when no passed mic is active (allowing host fallback capture or silence).
    pub fn take_live_frame(&self) -> (Option<Vec<f32>>, u64) {
        let mut inner = self.inner.lock().unwrap();
        let epoch = inner.flush_epoch;
        if inner.active_stream_id.is_none() {
            return (None, epoch);
        }
        let frame = inner.frames.pop_front().unwrap_or_else(|| vec![0.0f32; MIC_FRAME_SAMPLES]);
        (Some(frame), epoch)
    }

    pub fn is_live(&self) -> bool {
        self.inner.lock().unwrap().active_stream_id.is_some()
    }
}

fn next_seq_gap(last_seq: Option<u32>, seq: u32) -> Option<u32> {
    let Some(prev) = last_seq else { return Some(0) };
    let diff = seq.wrapping_sub(prev);
    (diff != 0 && diff <= 1000).then_some(diff - 1)
}

fn decode_with_plc(decoder: &mut OpusDecoder, gap: u32, payload: &[u8]) -> Vec<Vec<f32>> {
    let mut produced = Vec::with_capacity(1 + gap.min(MAX_PLC_FRAMES) as usize);
    for _ in 0..gap.min(MAX_PLC_FRAMES) {
        if let Ok(plc) = decoder.decode_frame(None) {
            produced.push(i16_to_f32(&plc));
        }
    }
    if let Ok(pcm) = decoder.decode_frame(Some(payload)) {
        produced.push(i16_to_f32(&pcm));
    }
    produced
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mic::codec::OpusEncoder;

    #[test]
    fn cutoff_flushes_buffered_audio_and_rejects_late_packets() {
        let bus = AudioBus::default();
        let mut enc = OpusEncoder::new().unwrap();
        let tone: Vec<i16> = (0..MIC_FRAME_SAMPLES).map(|i| if i % 2 == 0 { 10_000 } else { -10_000 }).collect();
        let pkt = enc.encode_frame(&tone).unwrap();

        bus.start_stream(10);
        for seq in 1..=8 {
            bus.push_opus(10, seq, &pkt);
        }
        // Buffer is capped at MAX_JITTER_FRAMES.
        assert_eq!(bus.inner.lock().unwrap().frames.len(), MAX_JITTER_FRAMES);
        // Immediate cutoff flushes everything.
        bus.stop_stream(10);
        assert!(!bus.is_live());
        assert!(bus.take_live_frame().0.is_none());
        // Late packet for revoked stream is rejected.
        bus.push_opus(10, 9, &pkt);
        assert!(bus.take_live_frame().0.is_none());
    }
}
