//! Microphone pass-through (M10i): codec constants, control message types,
//! and the compact datagram wire format shared by `yori-net`, `yori-daemon`,
//! `yori-client`, and the app.

use anyhow::{Result, ensure};
use bytes::{BufMut, Bytes, BytesMut};

/// Internal wire sample rate for Opus voice frames (48 kHz).
pub const MIC_SAMPLE_RATE: u32 = 48_000;
/// Internal wire channel count (mono).
pub const MIC_CHANNELS: u32 = 1;
/// Opus frame duration in milliseconds.
pub const MIC_FRAME_MS: u32 = 20;
/// Samples per 20 ms mono frame at 48 kHz.
pub const MIC_FRAME_SAMPLES: usize = (MIC_SAMPLE_RATE as usize * MIC_FRAME_MS as usize) / 1000;
/// Constant bitrate for Opus voice encoding (no DTX).
pub const MIC_OPUS_BITRATE: i32 = 24_000;
/// Secret token length bound to `(peer_key, stream_id)` for `yori-mic/1`.
pub const MIC_TOKEN_LEN: usize = 32;
/// Datagram header length: `[stream_id: u64 LE][seq: u32 LE]`.
pub const MIC_DATAGRAM_HEADER_LEN: usize = 12;
/// Maximum audio payload bytes inside one datagram (total ≤ 1200 B).
pub const MAX_MIC_AUDIO_PAYLOAD: usize = 1200 - MIC_DATAGRAM_HEADER_LEN;
/// Maximum total datagram bytes on `yori-mic/1` (fits inside relay packet cap).
pub const MAX_MIC_DATAGRAM: usize = 1200;

/// Audio codec negotiated for microphone pass-through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicCodec {
    Opus,
}

/// Why the daemon stopped an active microphone stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicStopReason {
    ControlMoved,
    RoleChanged,
    TakenOver,
    TerminalEnded,
    HelperUnavailable,
    StreamLost,
}

/// Request on a terminal channel to start passing microphone audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicStart {
    pub codec: MicCodec,
    pub sample_rate: u32,
    pub channels: u32,
}

impl Default for MicStart {
    fn default() -> Self {
        Self { codec: MicCodec::Opus, sample_rate: MIC_SAMPLE_RATE, channels: MIC_CHANNELS }
    }
}

/// Daemon reply authorizing a microphone stream on a terminal channel.
#[derive(Clone, PartialEq, Eq)]
pub struct MicStarted {
    pub stream_id: u64,
    pub token: [u8; MIC_TOKEN_LEN],
    pub control_generation: u64,
    pub alsa_pulse_plugin: bool,
    pub shared_machine_editors: bool,
}

impl std::fmt::Debug for MicStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicStarted")
            .field("stream_id", &self.stream_id)
            .field("token", &"[redacted]")
            .field("control_generation", &self.control_generation)
            .field("alsa_pulse_plugin", &self.alsa_pulse_plugin)
            .field("shared_machine_editors", &self.shared_machine_editors)
            .finish()
    }
}

/// One encoded audio frame (used on local Unix sockets and decoded from QUIC datagrams).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicAudio {
    pub stream_id: u64,
    pub seq: u32,
    pub payload: Bytes,
}

/// Encode a `yori-mic/1` QUIC datagram: `[stream_id LE][seq LE][payload]`.
pub fn encode_datagram(stream_id: u64, seq: u32, payload: &[u8]) -> Result<Bytes> {
    ensure!(!payload.is_empty(), "empty microphone audio frame");
    ensure!(
        payload.len() <= MAX_MIC_AUDIO_PAYLOAD,
        "microphone audio frame of {} bytes exceeds {MAX_MIC_AUDIO_PAYLOAD}",
        payload.len()
    );
    let mut buf = BytesMut::with_capacity(MIC_DATAGRAM_HEADER_LEN + payload.len());
    buf.put_u64_le(stream_id);
    buf.put_u32_le(seq);
    buf.put_slice(payload);
    Ok(buf.freeze())
}

/// Decode a `yori-mic/1` QUIC datagram into a [`MicAudio`] frame.
pub fn decode_datagram(raw: Bytes) -> Result<MicAudio> {
    ensure!(raw.len() > MIC_DATAGRAM_HEADER_LEN, "microphone datagram too short ({} bytes)", raw.len());
    ensure!(raw.len() <= MAX_MIC_DATAGRAM, "microphone datagram too large ({} bytes)", raw.len());
    let stream_id = u64::from_le_bytes(raw[0..8].try_into().unwrap());
    let seq = u32::from_le_bytes(raw[8..12].try_into().unwrap());
    let payload = raw.slice(MIC_DATAGRAM_HEADER_LEN..);
    Ok(MicAudio { stream_id, seq, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagram_round_trip_and_bounds() {
        let encoded = encode_datagram(42, 7, &[1, 2, 3, 4]).unwrap();
        let decoded = decode_datagram(encoded).unwrap();
        assert_eq!(decoded.stream_id, 42);
        assert_eq!(decoded.seq, 7);
        assert_eq!(decoded.payload.as_ref(), &[1, 2, 3, 4]);
        assert!(encode_datagram(1, 0, &[]).is_err());
        assert!(encode_datagram(1, 0, &vec![0u8; MAX_MIC_AUDIO_PAYLOAD + 1]).is_err());
        assert!(decode_datagram(Bytes::from_static(&[0u8; 12])).is_err());
    }
}
