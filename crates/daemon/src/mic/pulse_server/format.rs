//! PulseAudio PCM encoding, static source/sink descriptors, and host fallback
//! capture client for [`super::TerminalMicServer`].

use pulseaudio::protocol::{
    self, ChannelMap, ChannelPosition, ChannelVolume, FormatEncoding, FormatInfo, PulseError, SampleFormat, SampleSpec,
    ServerInfo, SinkInfo, SourceInfo, SourceState, Volume,
};
use std::ffi::CString;
use std::path::Path;
use std::sync::Arc;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Mutex, mpsc};
use yori_proto::mic::MIC_FRAME_SAMPLES;

/// Optional non-blocking host PulseAudio fallback capture buffer (checked per
/// connection so local Linux desktops keep working when no remote mic is live).
pub(super) struct HostFallback {
    rx: mpsc::Receiver<Vec<f32>>,
}

pub(super) fn open_host_capture(host_pulse: Option<&str>) -> Option<HostFallback> {
    let server_str = host_pulse?;
    if server_str.is_empty() {
        return None;
    }
    let path = server_str.strip_prefix("unix:").unwrap_or(server_str);
    if !Path::new(path).exists() {
        return None;
    }
    let (tx, rx) = mpsc::channel(4);
    let sock_path = path.to_string();
    tokio::spawn(async move {
        let Ok(Ok(client)) = tokio::task::spawn_blocking(move || {
            let sock = std::os::unix::net::UnixStream::connect(&sock_path)?;
            pulseaudio::Client::new_unix(c"yori-mic-fallback", sock, None::<&[u8]>)
                .map_err(|e| std::io::Error::other(e.to_string()))
        })
        .await
        else {
            return;
        };
        let params = protocol::RecordStreamParams {
            sample_spec: SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: 48_000 },
            channel_map: default_channel_map(1),
            ..Default::default()
        };
        let buf = pulseaudio::RecordBuffer::new(48_000 * 2);
        let Ok(_stream) = client.create_record_stream(params, buf.as_record_sink()).await else {
            return;
        };
        use futures_util::AsyncReadExt as _;
        let mut reader = buf;
        let mut raw = vec![0u8; MIC_FRAME_SAMPLES * 2];
        while reader.read_exact(&mut raw).await.is_ok() {
            let samples: Vec<f32> =
                raw.as_chunks::<2>().0.iter().map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0).collect();
            if tx.try_send(samples).is_err() && tx.is_closed() {
                break;
            }
        }
    });
    Some(HostFallback { rx })
}

pub(super) fn take_host_or_silence(fallback: &mut Option<HostFallback>) -> Vec<f32> {
    if let Some(fb) = fallback {
        match fb.rx.try_recv() {
            Ok(frame) => return frame,
            Err(mpsc::error::TryRecvError::Disconnected) => *fallback = None,
            Err(mpsc::error::TryRecvError::Empty) => {}
        }
    }
    vec![0.0f32; MIC_FRAME_SAMPLES]
}

pub(super) fn encode_pcm(mono: &[f32], format: SampleFormat, channels: usize) -> Vec<u8> {
    let ch = channels.max(1);
    let mut out = Vec::with_capacity(mono.len() * ch * format.bytes_per_sample());
    for &sample in mono {
        let clamped = sample.clamp(-1.0, 1.0);
        for _ in 0..ch {
            match format {
                SampleFormat::S16Le => out.extend_from_slice(&((clamped * 32767.0).round() as i16).to_le_bytes()),
                SampleFormat::Float32Le => out.extend_from_slice(&clamped.to_le_bytes()),
                SampleFormat::S32Le => {
                    out.extend_from_slice(&((clamped * 2_147_483_647.0).round() as i32).to_le_bytes())
                }
                SampleFormat::U8 => out.push(((clamped * 127.0) + 128.0).round() as u8),
                _ => out.extend_from_slice(&((clamped * 32767.0).round() as i16).to_le_bytes()),
            }
        }
    }
    out
}

pub(super) fn sanitize_spec(mut spec: SampleSpec) -> SampleSpec {
    if !(8_000..=192_000).contains(&spec.sample_rate) {
        spec.sample_rate = 48_000;
    }
    if spec.channels == 0 || spec.channels > 8 {
        spec.channels = 1;
    }
    if !matches!(spec.format, SampleFormat::S16Le | SampleFormat::Float32Le | SampleFormat::S32Le | SampleFormat::U8) {
        spec.format = SampleFormat::S16Le;
    }
    spec
}

pub(super) fn default_channel_map(channels: u8) -> ChannelMap {
    let positions = match channels {
        1 => vec![ChannelPosition::Mono],
        2 => vec![ChannelPosition::FrontLeft, ChannelPosition::FrontRight],
        n => vec![ChannelPosition::Mono; n as usize],
    };
    ChannelMap::new(positions)
}

pub(super) fn server_info() -> ServerInfo {
    ServerInfo {
        server_name: Some(CString::new("pulseaudio").unwrap()),
        server_version: Some(CString::new("16.1.0").unwrap()),
        user_name: Some(CString::new("yori").unwrap()),
        host_name: Some(CString::new("yori").unwrap()),
        sample_spec: SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: 48_000 },
        cookie: 0x594f_5249,
        default_sink_name: Some(CString::new("yori_playback").unwrap()),
        default_source_name: Some(CString::new("yori_microphone").unwrap()),
        channel_map: default_channel_map(1),
    }
}

pub(super) fn source_info() -> SourceInfo {
    SourceInfo {
        index: 0,
        name: CString::new("yori_microphone").unwrap(),
        description: Some(CString::new("Yori Microphone").unwrap()),
        state: SourceState::Running,
        sample_spec: SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: 48_000 },
        channel_map: default_channel_map(1),
        cvolume: ChannelVolume::norm(1),
        base_volume: Volume::NORM,
        volume_steps: Some(65537),
        muted: false,
        actual_latency: 20_000,
        configured_latency: 20_000,
        driver: Some(CString::new("yori-mic").unwrap()),
        formats: vec![FormatInfo { encoding: FormatEncoding::Pcm, props: Default::default() }],
        ..Default::default()
    }
}

pub(super) fn sink_info() -> SinkInfo {
    let mut sink = SinkInfo::new_dummy(0);
    sink.name = CString::new("yori_playback").unwrap();
    sink.description = Some(CString::new("Yori Playback").unwrap());
    sink
}

pub(super) async fn send_reply<T: protocol::CommandReply>(
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    reply: &T,
    version: u16,
) -> anyhow::Result<()> {
    let mut buf = Vec::new();
    protocol::write_reply_message(&mut buf, seq, reply, version)?;
    let mut guard = wr.lock().await;
    guard.write_all(&buf).await?;
    guard.flush().await?;
    Ok(())
}

pub(super) async fn send_ack(wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>, seq: u32) -> anyhow::Result<()> {
    let mut buf = Vec::new();
    protocol::write_ack_message(&mut buf, seq)?;
    let mut guard = wr.lock().await;
    guard.write_all(&buf).await?;
    guard.flush().await?;
    Ok(())
}

pub(super) async fn send_error(
    wr: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    seq: u32,
    err: PulseError,
) -> anyhow::Result<()> {
    let mut buf = Vec::new();
    protocol::write_error(&mut buf, seq, &err)?;
    let mut guard = wr.lock().await;
    guard.write_all(&buf).await?;
    guard.flush().await?;
    Ok(())
}
