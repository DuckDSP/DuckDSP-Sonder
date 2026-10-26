//! Deterministic test signals for host validation (ADR 0002, É8).
//!
//! The same arguments always give the same samples on every platform, so
//! a file generated on the Mac and one generated in CI are identical.

use crate::StereoAudio;

/// What to generate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SignalKind {
    /// White noise, independent on each channel (a swapped or summed
    /// channel shows up in a null test).
    Noise,
    /// The same sine on both channels.
    Sine { freq_hz: f64 },
    /// Exponential sine sweep from `from_hz` to `to_hz` over the whole
    /// length, the same on both channels.
    Sweep { from_hz: f64, to_hz: f64 },
}

/// Peak level in dBFS to a linear gain.
#[must_use]
pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// `frames` samples of `kind` at `sample_rate`, peaking at `peak_dbfs`.
#[must_use]
pub fn generate(kind: SignalKind, sample_rate: f64, frames: usize, peak_dbfs: f64) -> StereoAudio {
    let peak = db_to_gain(peak_dbfs);
    let tau = std::f64::consts::TAU;
    match kind {
        SignalKind::Noise => {
            let mut l = XorShift(0x9e37_79b9);
            let mut r = XorShift(0x7f4a_7c15);
            StereoAudio {
                left: (0..frames).map(|_| (peak * l.bipolar()) as f32).collect(),
                right: (0..frames).map(|_| (peak * r.bipolar()) as f32).collect(),
            }
        }
        SignalKind::Sine { freq_hz } => {
            let w = tau * freq_hz / sample_rate;
            let s: Vec<f32> = (0..frames)
                .map(|i| (peak * (w * i as f64).sin()) as f32)
                .collect();
            StereoAudio {
                left: s.clone(),
                right: s,
            }
        }
        SignalKind::Sweep { from_hz, to_hz } => {
            let len = frames as f64 / sample_rate;
            let k = (to_hz / from_hz).ln();
            let s: Vec<f32> = (0..frames)
                .map(|i| {
                    let t = i as f64 / sample_rate;
                    let phase = tau * from_hz * len / k * ((t * k / len).exp() - 1.0);
                    (peak * phase.sin()) as f32
                })
                .collect();
            StereoAudio {
                left: s.clone(),
                right: s,
            }
        }
    }
}

/// 32-bit xorshift: tiny, portable, and enough for test noise.
struct XorShift(u32);

impl XorShift {
    /// Uniform in [-1, 1].
    fn bipolar(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}
