//! Microphone pass-through client API (M10i): stream session handle, audio
//! frame sending over warm `yori-mic/1` QUIC datagrams (or local channel
//! frames), and codec/protocol constants re-exported for callers.

use crate::v17::mic::MicTransport;
use crate::{Client, Error};
use bytes::Bytes;
use std::time::Instant;

pub use yori_proto::mic::{
    MAX_MIC_AUDIO_PAYLOAD, MIC_CHANNELS, MIC_FRAME_MS, MIC_FRAME_SAMPLES, MIC_OPUS_BITRATE, MIC_SAMPLE_RATE, MicCodec,
    MicStart, MicStarted, MicStopReason,
};

/// An active, daemon-authorized microphone pass-through stream on one attached
/// terminal.
#[derive(Clone)]
pub struct MicSession {
    started: MicStarted,
    transport: MicTransport,
}

impl MicSession {
    pub(crate) fn new(started: MicStarted, transport: MicTransport) -> Self {
        Self { started, transport }
    }

    /// Daemon-assigned stream identifier.
    pub fn stream_id(&self) -> u64 {
        self.started.stream_id
    }

    /// Control generation the daemon bound this stream to.
    pub fn control_generation(&self) -> u64 {
        self.started.control_generation
    }

    /// Whether the remote Linux host currently has ALSA's PulseAudio PCM plugin
    /// (`libasound_module_pcm_pulse.so`) installed.
    pub fn alsa_pulse_plugin(&self) -> bool {
        self.started.alsa_pulse_plugin
    }

    /// Whether any non-owner currently holds an Editor (or higher) role on the
    /// remote machine (M10i Q3 shared-machine awareness).
    pub fn shared_machine_editors(&self) -> bool {
        self.started.shared_machine_editors
    }

    /// Send one encoded 20 ms Opus CBR audio frame without blocking.
    ///
    /// On remote QUIC connections, frames older than 100 ms are dropped by the
    /// transport rather than queuing behind stale audio.
    pub fn send(&self, seq: u32, payload: Bytes, captured_at: Instant) -> Result<(), Error> {
        self.transport.send(self.started.stream_id, seq, payload, captured_at)
    }
}

impl Client {
    /// Close any warm `yori-mic/1` QUIC transport held for this machine (called
    /// when the user turns the global microphone off).
    pub async fn close_mic_transport(&self) {
        let core = self.core.clone();
        let _ = self.runtime.run(async move { core.close_mic_transport().await }).await;
    }
}
