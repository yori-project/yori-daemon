//! Bounded per-terminal decoded audio buffer inside `yori mic`.
//!
//! Holds at most [`MAX_JITTER_FRAMES`] (5 × 20 ms = 100 ms) of 48 kHz mono
//! `f32` PCM frames for one active stream. Stopping a stream immediately
//! clears `active_stream_id` and flushes every buffered frame so zero audio
//! bleeds after a control hand-off or cutoff (M10i Q4).

use crate::mic::codec::{OpusDecoder, i16_to_f32};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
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
    /// Multi-consumer ring buffer of `(monotonic_index, 48 kHz mono frame)` so
    /// 2..4 concurrent recorders on the same terminal all receive every frame.
    frames: VecDeque<(u64, Arc<[f32]>)>,
    next_index: u64,
    /// Sequence counter bumped on every `start_stream`/`stop_stream` so
    /// listeners can detect cutoffs and flush their own resamplers.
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
                next_index: 1,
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
            let idx = inner.next_index;
            inner.next_index = inner.next_index.wrapping_add(1);
            inner.frames.push_back((idx, Arc::from(frame)));
        }
    }

    /// Read the next unread 20 ms 48 kHz mono `f32` frame for a consumer
    /// cursor `cursor`. Non-destructive so multiple concurrent record streams on
    /// the same terminal all receive every frame cleanly.
    pub fn read_live_frame(&self, cursor: &mut u64) -> (Option<Arc<[f32]>>, u64) {
        let inner = self.inner.lock().unwrap();
        let epoch = inner.flush_epoch;
        if inner.active_stream_id.is_none() {
            return (None, epoch);
        }
        let chosen = inner.frames.iter().find(|(idx, _)| *idx >= *cursor).or_else(|| {
            // If cursor jumped far ahead (e.g. after flush reset), snap to oldest available.
            (*cursor == 0).then(|| inner.frames.front()).flatten()
        });
        if let Some((idx, frame)) = chosen {
            *cursor = idx.wrapping_add(1);
            (Some(frame.clone()), epoch)
        } else {
            (Some(Arc::from(vec![0.0f32; MIC_FRAME_SAMPLES])), epoch)
        }
    }

    /// Single-consumer convenience wrapper kept for tests.
    #[cfg(test)]
    pub fn take_live_frame(&self) -> (Option<Vec<f32>>, u64) {
        let mut inner = self.inner.lock().unwrap();
        let epoch = inner.flush_epoch;
        if inner.active_stream_id.is_none() {
            return (None, epoch);
        }
        let frame =
            inner.frames.pop_front().map(|(_, f)| f.to_vec()).unwrap_or_else(|| vec![0.0f32; MIC_FRAME_SAMPLES]);
        (Some(frame), epoch)
    }

    pub fn is_live(&self) -> bool {
        self.inner.lock().unwrap().active_stream_id.is_some()
    }
}

fn next_seq_gap(last_seq: Option<u32>, seq: u32) -> Option<u32> {
    let Some(prev) = last_seq else { return Some(0) };
    let diff = seq.wrapping_sub(prev);
    if diff == 0 || diff > u32::MAX / 2 {
        return None;
    }
    // Treat gaps > 1000 frames (>20 s) as a clean discontinuity rather than
    // permanently dropping subsequent packets on the stream.
    Some(if diff <= 1000 { diff - 1 } else { 0 })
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
