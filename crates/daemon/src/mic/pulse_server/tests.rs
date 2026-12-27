use super::format::default_channel_map;
use super::*;
use crate::mic::codec::OpusEncoder;
use pulseaudio::protocol::{SampleFormat, SampleSpec};
use yori_proto::mic::MIC_FRAME_SAMPLES;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pulse_client_captures_live_opus_tone_and_silence_after_cutoff() {
    let dir = std::env::temp_dir().join(format!("yori-pulse-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let sock = dir.join("42.sock");
    let bus = Arc::new(AudioBus::default());
    let (rec_tx, mut rec_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, _) = tokio::sync::watch::channel(false);
    let srv = TerminalMicServer {
        terminal_id: 42,
        expected_token: TokenHash([0; 32]),
        host_pulse: None,
        bus: bus.clone(),
        recording_tx: rec_tx,
        skip_peer_check: true,
        clients: AtomicUsize::new(0),
        record_streams: AtomicUsize::new(0),
        uncorked_streams: AtomicUsize::new(0),
        shutdown_tx,
    };
    let _task = spawn_terminal_listener(&sock, Arc::new(srv)).unwrap();

    let sock_connect = sock.clone();
    let client = tokio::task::spawn_blocking(move || {
        let stream_sock = std::os::unix::net::UnixStream::connect(&sock_connect).unwrap();
        pulseaudio::Client::new_unix(c"test-rec", stream_sock, None::<&[u8]>).unwrap()
    })
    .await
    .unwrap();
    let info = client.source_info_by_name(protocol::DEFAULT_SOURCE.to_owned()).await.unwrap();
    assert_eq!(info.name.to_str().unwrap(), "yori_microphone");

    let params = protocol::RecordStreamParams {
        sample_spec: SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: 16_000 },
        channel_map: default_channel_map(1),
        ..Default::default()
    };
    let buf = pulseaudio::RecordBuffer::new(16_000 * 4);
    let stream = client.create_record_stream(params, buf.as_record_sink()).await.unwrap();
    assert_eq!(rec_rx.recv().await, Some((42, true)));

    // Feed live Opus 440 Hz tone.
    let mut enc = OpusEncoder::new().unwrap();
    bus.start_stream(7);
    for seq in 1..=10u32 {
        let pcm: Vec<i16> = (0..MIC_FRAME_SAMPLES)
            .map(|i| {
                let t = (seq as usize * MIC_FRAME_SAMPLES + i) as f32 / 48_000.0;
                ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 14_000.0) as i16
            })
            .collect();
        let pkt = enc.encode_frame(&pcm).unwrap();
        bus.push_opus(7, seq, &pkt);
    }

    use futures_util::AsyncReadExt as _;
    let mut reader = buf;
    let mut got = vec![0u8; 3200]; // 100 ms @ 16 kHz S16Le
    tokio::time::timeout(Duration::from_secs(2), reader.read_exact(&mut got)).await.unwrap().unwrap();
    let peak = got.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c).unsigned_abs()).max().unwrap_or(0);
    assert!(peak > 2000, "expected audible resampled tone, peak was {peak}");

    // Immediate cutoff flushes server AudioBus; drain any pre-cutoff bytes already
    // buffered in the client's local RecordBuffer, then verify post-cutoff ticks are silence.
    bus.stop_stream(7);
    let mut drain = vec![0u8; 6400];
    tokio::time::timeout(Duration::from_secs(2), reader.read_exact(&mut drain)).await.unwrap().unwrap();
    let mut after = vec![0u8; 1600];
    tokio::time::timeout(Duration::from_secs(2), reader.read_exact(&mut after)).await.unwrap().unwrap();
    let after_peak = after.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c).unsigned_abs()).max().unwrap_or(0);
    assert!(after_peak < 100, "expected silence after cutoff, peak was {after_peak}");

    stream.delete().await.unwrap();
    assert_eq!(rec_rx.recv().await, Some((42, false)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pulse_memblocks_use_zero_relative_offset_for_contiguous_streaming() {
    let mut raw = Vec::new();
    protocol::write_memblock(&mut raw, 0, &[1, 2, 3, 4], 0).unwrap();
    let desc = protocol::read_descriptor(&mut std::io::Cursor::new(&raw)).unwrap();
    assert_eq!(desc.offset, 0, "PA_SEEK_RELATIVE memblocks must carry offset 0");
    assert_eq!(desc.length, 4);
}
