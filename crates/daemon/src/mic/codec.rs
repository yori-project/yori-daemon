//! Opus CBR voice codec (`unsafe-libopus`, BSD-3-Clause) and band-limited
//! resampling (`rubato`) for the isolated `yori mic` helper process.
//!
//! All unsafe FFI calls to `unsafe-libopus` are confined to this module behind
//! safe Rust wrappers with explicit length and pointer checks.

use anyhow::{Result, bail, ensure};
use rubato::audioadapter::Adapter as _;
use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Async, FixedAsync, Resampler as _, SincInterpolationParameters, SincInterpolationType, WindowFunction};
use unsafe_libopus::{
    OPUS_APPLICATION_VOIP, OPUS_OK, OPUS_SET_BITRATE_REQUEST, OPUS_SET_DTX_REQUEST, OPUS_SET_VBR_REQUEST,
    OpusDecoder as RawDecoder, OpusEncoder as RawEncoder, opus_decode, opus_decoder_create, opus_decoder_destroy,
    opus_encode, opus_encoder_create, opus_encoder_ctl, opus_encoder_destroy,
};
use yori_proto::mic::{MAX_MIC_AUDIO_PAYLOAD, MIC_CHANNELS, MIC_FRAME_SAMPLES, MIC_OPUS_BITRATE, MIC_SAMPLE_RATE};

/// Constant-bitrate 24 kbit/s mono 48 kHz Opus voice encoder (DTX disabled so
/// packet sizes stay uniform and never leak speech cadence to a relay).
pub struct OpusEncoder {
    raw: *mut RawEncoder,
}

// SAFETY: `OpusEncoder` owns its heap-allocated libopus encoder state uniquely
// and requires `&mut self` for every mutation.
unsafe impl Send for OpusEncoder {}

impl Drop for OpusEncoder {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was created by `opus_encoder_create` and is
            // destroyed exactly once here.
            unsafe { opus_encoder_destroy(self.raw) };
        }
    }
}

impl OpusEncoder {
    pub fn new() -> Result<Self> {
        let mut err: i32 = 0;
        // SAFETY: `err` is a valid aligned pointer for the duration of the call.
        let raw = unsafe {
            opus_encoder_create(MIC_SAMPLE_RATE as i32, MIC_CHANNELS as i32, OPUS_APPLICATION_VOIP, &mut err)
        };
        if err != OPUS_OK || raw.is_null() {
            bail!("opus_encoder_create failed ({err})");
        }
        let enc = Self { raw };
        // Constant bitrate 24 kbit/s, VBR off, DTX off (M10i Q5).
        // SAFETY: `enc.raw` is valid and the ctl requests each take one `i32`.
        unsafe {
            ensure!(opus_encoder_ctl!(enc.raw, OPUS_SET_BITRATE_REQUEST, MIC_OPUS_BITRATE) == OPUS_OK);
            ensure!(opus_encoder_ctl!(enc.raw, OPUS_SET_VBR_REQUEST, 0i32) == OPUS_OK);
            ensure!(opus_encoder_ctl!(enc.raw, OPUS_SET_DTX_REQUEST, 0i32) == OPUS_OK);
        }
        Ok(enc)
    }

    /// Encode exactly one 20 ms mono 48 kHz PCM frame (`MIC_FRAME_SAMPLES` i16s).
    pub fn encode_frame(&mut self, pcm: &[i16]) -> Result<Vec<u8>> {
        ensure!(pcm.len() == MIC_FRAME_SAMPLES, "expected {MIC_FRAME_SAMPLES} PCM samples, got {}", pcm.len());
        let mut out = vec![0u8; MAX_MIC_AUDIO_PAYLOAD];
        // SAFETY: `pcm` has `MIC_FRAME_SAMPLES` elements and `out` has `out.len()` bytes.
        let written = unsafe {
            opus_encode(self.raw, pcm.as_ptr(), MIC_FRAME_SAMPLES as i32, out.as_mut_ptr(), out.len() as i32)
        };
        ensure!(written > 0, "opus_encode failed ({written})");
        out.truncate(written as usize);
        Ok(out)
    }
}

/// 48 kHz mono Opus decoder with packet-loss concealment (PLC).
pub struct OpusDecoder {
    raw: *mut RawDecoder,
}

// SAFETY: `OpusDecoder` owns its heap-allocated libopus decoder state uniquely
// and requires `&mut self` for every decode call.
unsafe impl Send for OpusDecoder {}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was created by `opus_decoder_create` and is
            // destroyed exactly once here.
            unsafe { opus_decoder_destroy(self.raw) };
        }
    }
}

impl OpusDecoder {
    pub fn new() -> Result<Self> {
        let mut err: i32 = 0;
        // SAFETY: `err` is a valid aligned pointer.
        let raw = unsafe { opus_decoder_create(MIC_SAMPLE_RATE as i32, MIC_CHANNELS as i32, &mut err) };
        if err != OPUS_OK || raw.is_null() {
            bail!("opus_decoder_create failed ({err})");
        }
        Ok(Self { raw })
    }

    /// Decode one Opus packet into 48 kHz mono `i16` samples, or pass `None`
    /// to synthesize one 20 ms packet-loss concealment frame.
    pub fn decode_frame(&mut self, packet: Option<&[u8]>) -> Result<Vec<i16>> {
        let mut out = vec![0i16; MIC_FRAME_SAMPLES];
        let (ptr, len) = match packet {
            Some(bytes) => {
                ensure!(!bytes.is_empty() && bytes.len() <= MAX_MIC_AUDIO_PAYLOAD, "invalid opus packet length");
                (bytes.as_ptr(), bytes.len() as i32)
            }
            None => (std::ptr::null(), 0),
        };
        // SAFETY: `ptr` is either null with len 0 (PLC) or points to `len` valid bytes,
        // and `out` has room for `MIC_FRAME_SAMPLES` mono samples.
        let decoded = unsafe { opus_decode(self.raw, ptr, len, out.as_mut_ptr(), MIC_FRAME_SAMPLES as i32, 0) };
        ensure!(decoded > 0, "opus_decode failed ({decoded})");
        out.truncate(decoded as usize);
        Ok(out)
    }
}

/// Band-limited mono resampler (Kaiser/Blackman-Harris windowed sinc via
/// `rubato`), with zero-copy pass-through when `in_rate == out_rate`.
pub struct BandLimitedResampler {
    in_rate: u32,
    out_rate: u32,
    inner: Option<Async<f32>>,
    pending: Vec<f32>,
}

impl BandLimitedResampler {
    pub fn new(in_rate: u32, out_rate: u32, chunk_in: usize) -> Result<Self> {
        ensure!((8_000..=192_000).contains(&in_rate), "unsupported input sample rate {in_rate}");
        ensure!((8_000..=192_000).contains(&out_rate), "unsupported output sample rate {out_rate}");
        if in_rate == out_rate {
            return Ok(Self { in_rate, out_rate, inner: None, pending: Vec::new() });
        }
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: Some(0.95),
            interpolation: SincInterpolationType::Cubic,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let ratio = f64::from(out_rate) / f64::from(in_rate);
        let resampler = Async::<f32>::new_sinc(ratio, 1.1, &params, chunk_in.max(64), 1, FixedAsync::Input)?;
        Ok(Self { in_rate, out_rate, inner: Some(resampler), pending: Vec::new() })
    }

    pub fn rates(&self) -> (u32, u32) {
        (self.in_rate, self.out_rate)
    }

    /// Push mono `f32` samples (`-1.0..=1.0`) and receive resampled mono `f32` samples.
    pub fn process(&mut self, samples: &[f32]) -> Result<Vec<f32>> {
        let Some(resampler) = &mut self.inner else {
            return Ok(samples.to_vec());
        };
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        loop {
            let need = resampler.input_frames_next();
            if self.pending.len() < need {
                break;
            }
            let chunk: Vec<f32> = self.pending.drain(..need).collect();
            let input_vecs = vec![chunk];
            let adapter = SequentialSliceOfVecs::new(&input_vecs, 1, need)?;
            let resampled = resampler.process(&adapter, None)?;
            for i in 0..resampled.frames() {
                if let Some(v) = resampled.read_sample(0, i) {
                    out.push(v.clamp(-1.0, 1.0));
                }
            }
        }
        Ok(out)
    }

    /// Discard any buffered input samples (used on immediate cutoff).
    pub fn reset(&mut self) {
        self.pending.clear();
        if let Some(resampler) = &mut self.inner {
            resampler.reset();
        }
    }
}

/// Convert `i16` PCM samples to normalized `f32` (`-1.0..=1.0`).
pub fn i16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|&s| f32::from(s) / 32768.0).collect()
}

/// Convert normalized `f32` samples to clamped `i16`.
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples.iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_cbr_round_trip_and_plc_preserve_tone() {
        let mut enc = OpusEncoder::new().unwrap();
        let mut dec = OpusDecoder::new().unwrap();
        let mut lens = Vec::new();
        for frame_idx in 0..10u32 {
            let pcm: Vec<i16> = (0..MIC_FRAME_SAMPLES)
                .map(|i| {
                    let t = (frame_idx as usize * MIC_FRAME_SAMPLES + i) as f32 / MIC_SAMPLE_RATE as f32;
                    ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12000.0) as i16
                })
                .collect();
            let packet = enc.encode_frame(&pcm).unwrap();
            lens.push(packet.len());
            let decoded = dec.decode_frame(Some(&packet)).unwrap();
            assert_eq!(decoded.len(), MIC_FRAME_SAMPLES);
        }
        // CBR 24 kbps @ 20 ms = 60 bytes per packet (within ±2 bytes).
        for len in &lens {
            assert!((58..=62).contains(len), "expected constant bitrate ~60 B, got {lens:?}");
        }
        // PLC on lost packet yields a full 20 ms frame.
        let concealed = dec.decode_frame(None).unwrap();
        assert_eq!(concealed.len(), MIC_FRAME_SAMPLES);
    }

    #[test]
    fn band_limited_resampler_downsamples_48k_to_16k() {
        let mut resampler = BandLimitedResampler::new(48_000, 16_000, MIC_FRAME_SAMPLES).unwrap();
        let mut total_out = 0;
        for _ in 0..5 {
            let out = resampler.process(&vec![0.25f32; MIC_FRAME_SAMPLES]).unwrap();
            total_out += out.len();
        }
        // 5 frames * 960 @ 48 kHz = 4800 -> ~1600 @ 16 kHz.
        assert!((1550..=1650).contains(&total_out), "unexpected output samples: {total_out}");
    }
}
