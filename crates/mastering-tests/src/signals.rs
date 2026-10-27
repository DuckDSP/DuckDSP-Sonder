//! Deterministic synthetic signals of the corpus.
//!
//! Generated, never stored: the repository holds no WAV. Each signal is
//! a pure function of its parameters (integer noise generator, f64
//! arithmetic rounded once to f32), so it is the same on every run.

use mastering_renderer::StereoAudio;
use mastering_renderer::signal::{SignalKind, db_to_gain, generate};

/// One signal of the corpus. The variants are named by what they
/// exercise; the parameters are part of the corpus definition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Signal {
    /// Independent white noise per channel (the phase 1 test signal).
    White {
        peak_dbfs: f64,
    },
    /// Pink noise (-3 dB/oct), independent per channel.
    Pink {
        peak_dbfs: f64,
    },
    /// The same sine on both channels.
    Sine {
        freq_hz: f64,
        peak_dbfs: f64,
    },
    /// Exponential sweep over the whole length.
    Sweep {
        from_hz: f64,
        to_hz: f64,
        peak_dbfs: f64,
    },
    /// Equal sines at 50, 200, 1000, 5000 and 12 000 Hz.
    Multitone {
        peak_dbfs: f64,
    },
    /// Single-sample clicks every `period_s`, alternating left and right.
    Impulses {
        period_s: f64,
        peak_dbfs: f64,
    },
    /// 1 kHz tone bursts (200 ms on, 300 ms off, 5 ms ramps) stepping
    /// through four levels: gating and loudness range.
    Bursts {
        peak_dbfs: f64,
    },
    /// 1 kHz sine on the left channel only.
    LeftOnly {
        peak_dbfs: f64,
    },
    /// Pink noise with the right channel inverted (side only).
    AntiPhase {
        peak_dbfs: f64,
    },
    /// Sine at fs/4 with a 45° phase: sample peak at `peak_dbfs`, true
    /// peak 3 dB above.
    InterSamplePeak {
        peak_dbfs: f64,
    },
    /// Naive square wave (aliased edges).
    Square {
        freq_hz: f64,
        peak_dbfs: f64,
    },
    /// Loud, saturated programme: pink noise and a 55 Hz sine through
    /// tanh, peaking at `peak_dbfs`.
    LoudMaster {
        peak_dbfs: f64,
    },
    Silence,
}

impl Signal {
    /// Short description for the expected-values file.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("{self:?}")
    }

    /// `frames` samples at `sample_rate`.
    #[must_use]
    pub fn generate(&self, sample_rate: f64, frames: usize) -> StereoAudio {
        match *self {
            Self::White { peak_dbfs } => {
                generate(SignalKind::Noise, sample_rate, frames, peak_dbfs)
            }
            Self::Pink { peak_dbfs } => {
                let left = pink(0x2545_f491, frames);
                let right = pink(0x6c07_8965, frames);
                normalize(left, right, peak_dbfs)
            }
            Self::Sine { freq_hz, peak_dbfs } => {
                generate(SignalKind::Sine { freq_hz }, sample_rate, frames, peak_dbfs)
            }
            Self::Sweep {
                from_hz,
                to_hz,
                peak_dbfs,
            } => generate(
                SignalKind::Sweep { from_hz, to_hz },
                sample_rate,
                frames,
                peak_dbfs,
            ),
            Self::Multitone { peak_dbfs } => {
                const FREQS: [f64; 5] = [50.0, 200.0, 1000.0, 5000.0, 12_000.0];
                let s: Vec<f64> = (0..frames)
                    .map(|i| {
                        let t = i as f64 / sample_rate;
                        FREQS
                            .iter()
                            .enumerate()
                            // Spread phases so the peaks do not all align.
                            .map(|(k, f)| (std::f64::consts::TAU * f * t + k as f64).sin())
                            .sum()
                    })
                    .collect();
                normalize(s.clone(), s, peak_dbfs)
            }
            Self::Impulses {
                period_s,
                peak_dbfs,
            } => {
                let peak = to_f32(db_to_gain(peak_dbfs));
                let mut out = silence(frames);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let period = ((period_s * sample_rate).round() as usize).max(1);
                // Offset so the first click is not at frame 0.
                for (k, i) in (period / 2..frames).step_by(period).enumerate() {
                    if k % 2 == 0 {
                        out.left[i] = peak;
                    } else {
                        out.right[i] = peak;
                    }
                }
                out
            }
            Self::Bursts { peak_dbfs } => {
                const LEVELS_DB: [f64; 4] = [0.0, -10.0, -20.0, -6.0];
                let on = 0.2;
                let cycle = 0.5;
                let ramp = 0.005;
                let w = std::f64::consts::TAU * 1000.0 / sample_rate;
                let s: Vec<f64> = (0..frames)
                    .map(|i| {
                        let t = i as f64 / sample_rate;
                        let n = (t / cycle).floor();
                        let u = t - n * cycle;
                        if u >= on {
                            return 0.0;
                        }
                        // Two seconds per level.
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let level = LEVELS_DB[(t / 2.0) as usize % LEVELS_DB.len()];
                        let edge = (u.min(on - u) / ramp).min(1.0);
                        let env = 0.5 - 0.5 * (std::f64::consts::PI * edge).cos();
                        db_to_gain(level) * env * (w * i as f64).sin()
                    })
                    .collect();
                normalize(s.clone(), s, peak_dbfs)
            }
            Self::LeftOnly { peak_dbfs } => {
                let mut a = generate(
                    SignalKind::Sine { freq_hz: 1000.0 },
                    sample_rate,
                    frames,
                    peak_dbfs,
                );
                a.right.iter_mut().for_each(|x| *x = 0.0);
                a
            }
            Self::AntiPhase { peak_dbfs } => {
                let p = pink(0x2545_f491, frames);
                let neg = p.iter().map(|x| -x).collect();
                normalize(p, neg, peak_dbfs)
            }
            Self::InterSamplePeak { peak_dbfs } => {
                // sin(πi/2 + π/4) only takes the values ±√2/2: scale them
                // to the requested sample peak.
                let a = db_to_gain(peak_dbfs) * std::f64::consts::SQRT_2;
                let s: Vec<f32> = (0..frames)
                    .map(|i| {
                        let phase = std::f64::consts::FRAC_PI_2 * (i % 4) as f64
                            + std::f64::consts::FRAC_PI_4;
                        to_f32(a * phase.sin())
                    })
                    .collect();
                StereoAudio {
                    left: s.clone(),
                    right: s,
                }
            }
            Self::Square { freq_hz, peak_dbfs } => {
                let peak = db_to_gain(peak_dbfs);
                let s: Vec<f32> = (0..frames)
                    .map(|i| {
                        let cycles = i as f64 * freq_hz / sample_rate;
                        let v = if cycles.fract() < 0.5 { peak } else { -peak };
                        to_f32(v)
                    })
                    .collect();
                StereoAudio {
                    left: s.clone(),
                    right: s,
                }
            }
            Self::LoudMaster { peak_dbfs } => {
                let w = std::f64::consts::TAU * 55.0 / sample_rate;
                let drive = |noise: Vec<f64>| -> Vec<f64> {
                    noise
                        .iter()
                        .enumerate()
                        .map(|(i, n)| (4.0 * (0.6 * n + 0.4 * (w * i as f64).sin())).tanh())
                        .collect()
                };
                let left = drive(normalize_f64(pink(0x2545_f491, frames)));
                let right = drive(normalize_f64(pink(0x6c07_8965, frames)));
                normalize(left, right, peak_dbfs)
            }
            Self::Silence => silence(frames),
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn to_f32(x: f64) -> f32 {
    x as f32
}

fn silence(frames: usize) -> StereoAudio {
    StereoAudio {
        left: vec![0.0; frames],
        right: vec![0.0; frames],
    }
}

/// Scale both channels by one gain so the larger peak is `peak_dbfs`.
fn normalize(left: Vec<f64>, right: Vec<f64>, peak_dbfs: f64) -> StereoAudio {
    let max = left
        .iter()
        .chain(&right)
        .fold(0.0f64, |m, x| m.max(x.abs()));
    let g = if max > 0.0 {
        db_to_gain(peak_dbfs) / max
    } else {
        0.0
    };
    StereoAudio {
        left: left.iter().map(|x| to_f32(x * g)).collect(),
        right: right.iter().map(|x| to_f32(x * g)).collect(),
    }
}

fn normalize_f64(x: Vec<f64>) -> Vec<f64> {
    let max = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if max > 0.0 {
        x.iter().map(|v| v / max).collect()
    } else {
        x
    }
}

/// Pink noise: white noise from a 32-bit xorshift through Paul Kellet's
/// refined filter (within ±0.05 dB of -3 dB/oct above 10 Hz at 44.1 kHz).
fn pink(seed: u32, frames: usize) -> Vec<f64> {
    let mut x = seed;
    let mut b = [0.0f64; 7];
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let white = f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0;
            b[0] = 0.99886 * b[0] + white * 0.055_517_9;
            b[1] = 0.99332 * b[1] + white * 0.075_075_9;
            b[2] = 0.96900 * b[2] + white * 0.153_852_0;
            b[3] = 0.86650 * b[3] + white * 0.310_485_6;
            b[4] = 0.55000 * b[4] + white * 0.532_952_2;
            b[5] = -0.7616 * b[5] - white * 0.016_898_0;
            let out = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + white * 0.5362;
            b[6] = white * 0.115_926;
            out
        })
        .collect()
}
