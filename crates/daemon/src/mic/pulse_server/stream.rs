//! PulseAudio record/playback stream lifecycle and 20 ms audio pump.

use super::format::{
    encode_pcm, open_host_capture, sanitize_spec, send_ack, send_error, send_reply, take_host_or_silence,
};
use super::{ClientState, MAX_RECORD_STREAMS_PER_TERMINAL, RecordHandle, TICK, TerminalMicServer};
use crate::mic::codec::BandLimitedResampler;
use anyhow::Result;
use pulseaudio::protocol::{
    self, CreatePlaybackStreamReply, CreateRecordStreamReply, FormatEncoding, FormatInfo, PulseError, RecordLatency,
    SampleSpec, stream::BufferAttr,
};
use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Mutex;
use yori_proto::mic::MIC_FRAME_SAMPLES;

pub(super) async fn delete_record_stream(
    server: &TerminalMicServer,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    ch: u32,
) -> Result<()> {
    if let Some(rec) = state.records.remove(&ch) {
        let _ = rec.stop.send(true);
        server.record_streams.fetch_sub(1, Ordering::AcqRel);
        if !rec.corked {
            server.adjust_uncorked(-1);
        }
    }
    send_ack(wr, seq).await
}

pub(super) async fn cork_record_stream(
    server: &TerminalMicServer,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    channel: u32,
    cork: bool,
) -> Result<()> {
    if let Some(rec) = state.records.get_mut(&channel)
        && rec.corked != cork
    {
        rec.corked = cork;
        let _ = rec.cork_tx.send(cork);
        server.adjust_uncorked(if cork { -1 } else { 1 });
    }
    send_ack(wr, seq).await
}

pub(super) async fn send_record_latency(
    state: &ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    channel: u32,
) -> Result<()> {
    let written = state.records.get(&channel).map_or(0, |r| r.written_bytes.load(Ordering::Relaxed) as i64);
    let now = SystemTime::now();
    let reply = RecordLatency {
        sink_usec: 0,
        source_usec: 20_000,
        playing: state.records.get(&channel).is_some_and(|r| !r.corked),
        local_time: now,
        remote_time: now,
        write_offset: written,
        read_offset: written,
    };
    send_reply(wr, seq, &reply, state.protocol_version).await
}

pub(super) async fn send_playback_request(
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    channel: u32,
    length: u32,
    protocol_version: u16,
) -> Result<()> {
    let cmd = protocol::Command::Request(protocol::Request { channel, length });
    let mut frame = Vec::new();
    protocol::write_command_message(&mut frame, u32::MAX, &cmd, protocol_version)?;
    let mut guard = wr.lock().await;
    guard.write_all(&frame).await?;
    guard.flush().await?;
    Ok(())
}

fn next_stream_channel(state: &mut ClientState) -> u32 {
    let ch = state.next_channel;
    state.next_channel = ch.wrapping_add(1);
    if state.next_channel == u32::MAX {
        state.next_channel = 0;
    }
    ch
}

pub(super) async fn create_playback_stream(
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    params: protocol::PlaybackStreamParams,
) -> Result<()> {
    let ch = next_stream_channel(state);
    let attr = BufferAttr {
        max_length: if params.buffer_attr.max_length == u32::MAX { 128 * 1024 } else { params.buffer_attr.max_length },
        target_length: if params.buffer_attr.target_length == u32::MAX {
            32 * 1024
        } else {
            params.buffer_attr.target_length
        },
        pre_buffering: if params.buffer_attr.pre_buffering == u32::MAX {
            32 * 1024
        } else {
            params.buffer_attr.pre_buffering
        },
        minimum_request_length: if params.buffer_attr.minimum_request_length == u32::MAX {
            4096
        } else {
            params.buffer_attr.minimum_request_length
        },
        ..params.buffer_attr
    };
    let reply = CreatePlaybackStreamReply {
        channel: ch,
        stream_index: ch,
        sample_spec: params.sample_spec,
        channel_map: params.channel_map,
        buffer_attr: attr,
        requested_bytes: attr.target_length,
        sink_name: Some(CString::new("yori_playback").unwrap()),
        ..Default::default()
    };
    send_reply(wr, seq, &reply, state.protocol_version).await
}

pub(super) async fn create_record_stream(
    server: &Arc<TerminalMicServer>,
    state: &mut ClientState,
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    params: protocol::RecordStreamParams,
) -> Result<()> {
    if server.record_streams.fetch_add(1, Ordering::AcqRel) >= MAX_RECORD_STREAMS_PER_TERMINAL {
        server.record_streams.fetch_sub(1, Ordering::AcqRel);
        return send_error(wr, seq, PulseError::TooLarge).await;
    }
    let ch = next_stream_channel(state);
    let spec = sanitize_spec(params.sample_spec);
    let reply = build_record_reply(ch, spec, params.buffer_attr);
    if let Err(e) = send_reply(wr, seq, &reply, state.protocol_version).await {
        server.record_streams.fetch_sub(1, Ordering::AcqRel);
        return Err(e);
    }

    let corked = params.flags.start_corked;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let (cork_tx, cork_rx) = tokio::sync::watch::channel(corked);
    let written = Arc::new(std::sync::atomic::AtomicU64::new(0));
    state.records.insert(ch, RecordHandle { corked, stop: stop_tx, cork_tx, written_bytes: written.clone() });
    if !corked {
        server.adjust_uncorked(1);
    }
    let pump = RecordPump { channel: ch, spec, server: server.clone(), wr: wr.clone(), stop_rx, cork_rx, written };
    tokio::spawn(pump.run());
    Ok(())
}

fn build_record_reply(ch: u32, spec: SampleSpec, req_attr: BufferAttr) -> CreateRecordStreamReply {
    let cmap = super::format::default_channel_map(spec.channels);
    let frag =
        ((spec.sample_rate as usize / 50) * spec.channels as usize * spec.format.bytes_per_sample()).max(64) as u32;
    let attr = BufferAttr {
        max_length: if req_attr.max_length == u32::MAX { frag * 8 } else { req_attr.max_length },
        fragment_size: if req_attr.fragment_size == u32::MAX { frag } else { req_attr.fragment_size },
        ..req_attr
    };
    CreateRecordStreamReply {
        channel: ch,
        stream_index: ch,
        buffer_attr: attr,
        sample_spec: spec,
        channel_map: cmap,
        stream_latency: 20_000,
        sink_index: 0,
        sink_name: Some(CString::new("yori_microphone").unwrap()),
        suspended: false,
        format: FormatInfo { encoding: FormatEncoding::Pcm, props: Default::default() },
    }
}

struct RecordPump {
    channel: u32,
    spec: SampleSpec,
    server: Arc<TerminalMicServer>,
    wr: Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    stop_rx: tokio::sync::watch::Receiver<bool>,
    cork_rx: tokio::sync::watch::Receiver<bool>,
    written: Arc<std::sync::atomic::AtomicU64>,
}

impl RecordPump {
    async fn run(self) {
        let Ok(mut resampler) = BandLimitedResampler::new(48_000, self.spec.sample_rate, MIC_FRAME_SAMPLES) else {
            return;
        };
        let mut host_fallback = open_host_capture(self.server.host_pulse.as_deref());
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_epoch = 0u64;
        let mut cursor = 0u64;
        loop {
            interval.tick().await;
            if *self.stop_rx.borrow() || self.stop_rx.has_changed().is_err() {
                break;
            }
            if *self.cork_rx.borrow() {
                continue;
            }
            if !self.send_tick(&mut resampler, &mut host_fallback, &mut last_epoch, &mut cursor).await {
                break;
            }
        }
    }

    async fn send_tick(
        &self,
        resampler: &mut BandLimitedResampler,
        host_fallback: &mut Option<super::format::HostFallback>,
        last_epoch: &mut u64,
        cursor: &mut u64,
    ) -> bool {
        let (live, epoch) = self.server.bus.read_live_frame(cursor);
        if epoch != *last_epoch {
            resampler.reset();
            *last_epoch = epoch;
            *cursor = 0;
        }
        let fallback_buf;
        let mono_48k: &[f32] = match &live {
            Some(frame) => frame.as_ref(),
            None => {
                fallback_buf = take_host_or_silence(host_fallback);
                &fallback_buf
            }
        };
        let Ok(resampled) = resampler.process(mono_48k) else { return true };
        if resampled.is_empty() {
            return true;
        }
        let pcm = encode_pcm(&resampled, self.spec.format, self.spec.channels as usize);
        let mut frame = Vec::with_capacity(protocol::DESCRIPTOR_SIZE + pcm.len());
        // PA_SEEK_RELATIVE (flags = 0): contiguous stream chunks carry offset 0;
        // a non-zero offset instructs libpulse to seek forward and insert silence.
        if protocol::write_memblock(&mut frame, self.channel, &pcm, 0).is_err() {
            return false;
        }
        self.written.fetch_add(pcm.len() as u64, Ordering::Relaxed);
        let mut guard = self.wr.lock().await;
        guard.write_all(&frame).await.is_ok() && guard.flush().await.is_ok()
    }
}
