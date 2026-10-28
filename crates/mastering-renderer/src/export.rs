//! Master export (ADR 0005 É8, cahier §4.8): 32-bit float as rendered,
//! or 16 / 24-bit PCM with TPDF dither.
//!
//! The dither is triangular, ±1 LSB peak, white (no noise shaping),
//! added before rounding, and only here: renders, previews and the plugin
//! never dither. Its generator has a fixed seed, so an export is
//! reproducible bit for bit. Integer formats are always dithered: plain
//! truncation or rounding to 16 or 24 bits is not offered.

use std::path::Path;

use crate::{RenderError, StereoAudio, temp_path, write_wav_f32};

/// Sample format of an exported master.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// 32-bit float, the render's own samples, no dither.
    Float32,
    /// 16-bit PCM, TPDF dither.
    Pcm16,
    /// 24-bit PCM, TPDF dither.
    Pcm24,
}

impl ExportFormat {
    #[must_use]
    pub fn bits(self) -> u16 {
        match self {
            Self::Float32 => 32,
            Self::Pcm16 => 16,
            Self::Pcm24 => 24,
        }
    }
}

/// Seed of the dither generator: fixed, so exports are reproducible.
pub const DITHER_SEED: u64 = 0x5D0D_E7A1_2026_1028;

/// xorshift64* : fast, good enough for dither, fully specified here so
/// the same seed gives the same noise on every platform.
#[derive(Debug, Clone)]
pub struct Dither {
    s: u64,
}

impl Dither {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self { s: seed.max(1) }
    }

    /// Uniform in [0, 1), 53 bits.
    fn uniform(&mut self) -> f64 {
        self.s ^= self.s >> 12;
        self.s ^= self.s << 25;
        self.s ^= self.s >> 27;
        let r = self.s.wrapping_mul(0x2545_F491_4F6C_DD1D);
        #[allow(clippy::cast_precision_loss)]
        let u = (r >> 11) as f64 / (1u64 << 53) as f64;
        u
    }

    /// One TPDF value in LSB: the difference of two uniforms, in (−1, 1).
    pub fn next_lsb(&mut self) -> f64 {
        self.uniform() - self.uniform()
    }
}

/// `x` (full scale ±1) quantized to `bits` with one dither value `d` (LSB),
/// as the integer written to the file (clipped to the format's range).
#[must_use]
pub fn quantize(x: f32, bits: u16, d: f64) -> i32 {
    let q = f64::from(1u32 << (bits - 1));
    let v = (f64::from(x) * q + d).round();
    #[allow(clippy::cast_possible_truncation)]
    let i = v.clamp(-q, q - 1.0) as i32;
    i
}

/// `audio` as the integers of a `bits` export, left and right
/// interleaved, dithered from `seed`.
#[must_use]
pub fn dithered(audio: &StereoAudio, bits: u16, seed: u64) -> Vec<i32> {
    let mut d = Dither::new(seed);
    let mut out = Vec::with_capacity(audio.frames() * 2);
    for i in 0..audio.frames() {
        out.push(quantize(audio.left[i], bits, d.next_lsb()));
        out.push(quantize(audio.right[i], bits, d.next_lsb()));
    }
    out
}

/// Write `audio` as a master in `format` (see the module documentation),
/// atomically like [`write_wav_f32`].
///
/// # Errors
/// I/O errors, or a sample rate of 0.
pub fn write_master(
    path: impl AsRef<Path>,
    audio: &StereoAudio,
    sample_rate: u32,
    format: ExportFormat,
) -> Result<(), RenderError> {
    if format == ExportFormat::Float32 {
        return write_wav_f32(path, audio, sample_rate);
    }
    if sample_rate == 0 {
        return Err(RenderError::InvalidSampleRate);
    }
    let path = path.as_ref();
    let tmp = temp_path(path);
    let bits = format.bits();
    let result = (|| {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: bits,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&tmp, spec)?;
        for v in dithered(audio, bits, DITHER_SEED) {
            if bits == 16 {
                #[allow(clippy::cast_possible_truncation)]
                w.write_sample(v as i16)?;
            } else {
                w.write_sample(v)?;
            }
        }
        w.finalize()?;
        std::fs::rename(&tmp, path).map_err(RenderError::Io)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
