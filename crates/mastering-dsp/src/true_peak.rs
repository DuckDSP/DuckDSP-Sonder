//! True-peak detection by polyphase interpolation (ITU-R BS.1770-4,
//! annex 2).
//!
//! One detector serves both the limiter (detection, ADR 0004 §3.2) and
//! the true-peak meter (`mastering-analysis`): the ceiling one guarantees
//! is measured by the other with the same filter.
//!
//! 4x uses the 48-tap filter published in BS.1770-4 annex 2 (12 taps per
//! phase). 8x uses a 128-tap Kaiser-windowed sinc designed here (16 taps
//! per phase, beta 8), for detection closer to the analog peak near
//! Nyquist.

use mastering_protocol::TpOversampling;

/// Taps per phase, BS.1770-4 annex 2 (4 phases × 12 = 48 taps).
const BS1770_TAPS: usize = 12;

/// BS.1770-4 annex 2, phase 0. Phase 1 is listed below, phases 2 and 3
/// are phases 1 and 0 reversed (linear-phase filter).
const BS1770_PHASE0: [f64; BS1770_TAPS] = [
    0.001_708_984_375_0,
    0.010_986_328_125_0,
    -0.019_653_320_312_5,
    0.033_203_125_000_0,
    -0.059_448_242_187_5,
    0.137_329_101_562_5,
    0.972_167_968_750_0,
    -0.102_294_921_875_0,
    0.047_607_421_875_0,
    -0.026_611_328_125_0,
    0.014_892_578_125_0,
    -0.008_300_781_250_0,
];
const BS1770_PHASE1: [f64; BS1770_TAPS] = [
    -0.029_174_804_687_5,
    0.029_296_875_000_0,
    -0.051_757_812_500_0,
    0.089_111_328_125_0,
    -0.166_503_906_250_0,
    0.465_087_890_625_0,
    0.779_785_156_250_0,
    -0.200_317_382_812_5,
    0.101_562_500_000_0,
    -0.058_227_539_062_5,
    0.033_081_054_687_5,
    -0.018_920_898_437_5,
];

/// Taps per phase of the 8x filter.
const X8_TAPS: usize = 16;
const X8_KAISER_BETA: f64 = 8.0;

/// Largest phase count and taps per phase, for fixed storage.
const MAX_PHASES: usize = 8;
const MAX_TAPS: usize = X8_TAPS;

#[derive(Debug, Clone)]
pub struct TruePeakDetector {
    phases: usize,
    taps: usize,
    /// `coefs[p][k]` multiplies `x[n - k]` for output phase `p`.
    coefs: [[f64; MAX_TAPS]; MAX_PHASES],
    /// Input history, stored twice so the newest `taps` samples are
    /// always contiguous: `hist[pos..pos + taps]`, newest first.
    hist: [f64; 2 * MAX_TAPS],
    pos: usize,
}

impl TruePeakDetector {
    /// Allocation free; the 8x filter is designed here (a few hundred
    /// operations), so call it off the audio thread.
    #[must_use]
    pub fn new(oversampling: TpOversampling) -> Self {
        let mut coefs = [[0.0; MAX_TAPS]; MAX_PHASES];
        let (phases, taps) = match oversampling {
            TpOversampling::X4 => {
                for k in 0..BS1770_TAPS {
                    coefs[0][k] = BS1770_PHASE0[k];
                    coefs[1][k] = BS1770_PHASE1[k];
                    coefs[2][k] = BS1770_PHASE1[BS1770_TAPS - 1 - k];
                    coefs[3][k] = BS1770_PHASE0[BS1770_TAPS - 1 - k];
                }
                (4, BS1770_TAPS)
            }
            TpOversampling::X8 => {
                design_x8(&mut coefs);
                (8, X8_TAPS)
            }
        };
        Self {
            phases,
            taps,
            coefs,
            hist: [0.0; 2 * MAX_TAPS],
            pos: 0,
        }
    }

    /// Oversampling factor.
    #[must_use]
    pub fn factor(&self) -> usize {
        self.phases
    }

    /// Group delay of the interpolator, rounded up, in input samples:
    /// a peak at input sample `n` is reported at sample `n + latency`
    /// at the latest.
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        // Linear-phase filter of `phases·taps` taps at the upsampled rate.
        let delay = (self.phases * self.taps - 1) as f64 / 2.0 / self.phases as f64;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let d = delay.ceil() as u32;
        d
    }

    pub fn reset(&mut self) {
        self.hist = [0.0; 2 * MAX_TAPS];
        self.pos = 0;
    }

    /// Push one sample; return the largest absolute value among the
    /// interpolated samples it produces. Real-time safe.
    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let p = self.process_f64(f64::from(x)) as f32;
        p
    }

    /// [`process_sample`](Self::process_sample) in f64 (the limiter's
    /// detection). Non-finite input counts as silence.
    #[inline]
    pub fn process_f64(&mut self, x: f64) -> f64 {
        self.push_f64(x);
        let t = self.taps;
        let h = &self.hist[self.pos..self.pos + t];
        let mut peak = 0.0f64;
        for c in &self.coefs[..self.phases] {
            let y: f64 = c[..t].iter().zip(h).map(|(a, b)| a * b).sum();
            peak = peak.max(y.abs());
        }
        peak
    }

    /// Push one sample into the history without interpolating: keeps an
    /// unused detector ready to take over. Real-time safe.
    #[inline]
    pub fn push_f64(&mut self, x: f64) {
        let t = self.taps;
        self.pos = if self.pos == 0 { t - 1 } else { self.pos - 1 };
        let v = if x.is_finite() { x } else { 0.0 };
        self.hist[self.pos] = v;
        self.hist[self.pos + t] = v;
    }
}

/// Kaiser-windowed sinc, cutoff at the input Nyquist, gain 8 split over
/// 8 phases of 16 taps.
fn design_x8(coefs: &mut [[f64; MAX_TAPS]; MAX_PHASES]) {
    const L: usize = 8;
    const N: usize = L * X8_TAPS;
    let center = (N - 1) as f64 / 2.0;
    let i0_beta = bessel_i0(X8_KAISER_BETA);
    for i in 0..N {
        let t = (i as f64 - center) / L as f64; // in input samples
        let sinc = if t == 0.0 {
            1.0
        } else {
            (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
        };
        let r = (i as f64 - center) / center;
        let w = bessel_i0(X8_KAISER_BETA * (1.0 - r * r).max(0.0).sqrt()) / i0_beta;
        coefs[i % L][i / L] = sinc * w;
    }
    // Each phase passes DC at unity, so a constant reads as itself.
    for phase in coefs.iter_mut().take(L) {
        let s: f64 = phase[..X8_TAPS].iter().sum();
        for c in &mut phase[..X8_TAPS] {
            *c /= s;
        }
    }
}

/// Modified Bessel function of the first kind, order 0 (power series).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..50 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tp_db(det: &mut TruePeakDetector, freq: f64, sr: f64, phase: f64, amp: f64) -> f64 {
        let n = (sr * 0.2) as usize;
        let mut peak = 0.0f32;
        for i in 0..n {
            let x = amp * (std::f64::consts::TAU * freq * i as f64 / sr + phase).sin();
            let p = det.process_sample(x as f32);
            if i > 64 {
                peak = peak.max(p);
            }
        }
        20.0 * f64::from(peak).log10()
    }

    #[test]
    fn quarter_rate_sine_at_45_degrees_reads_its_true_peak() {
        // Samples are ±A/√2: the sample peak is 3.01 dB under the true
        // peak, which is A.
        for os in TpOversampling::ALL {
            let mut d = TruePeakDetector::new(os);
            let got = tp_db(&mut d, 12_000.0, 48_000.0, std::f64::consts::FRAC_PI_4, 0.5);
            let want = 20.0 * 0.5f64.log10();
            assert!((got - want).abs() < 0.15, "{os:?}: {got} vs {want}");
        }
    }

    #[test]
    fn sines_read_within_tolerance_up_to_15_khz() {
        // EBU Tech 3341 true-peak tolerance: +0.2 / -0.4 dB at 48 kHz.
        for os in TpOversampling::ALL {
            for sr in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
                for freq in [100.0, 1_000.0, 5_000.0, 10_000.0, 15_000.0] {
                    for phase in [0.0, 0.3, 1.1, 2.0] {
                        let mut d = TruePeakDetector::new(os);
                        let got = tp_db(&mut d, freq, sr, phase, 0.8);
                        let want = 20.0 * 0.8f64.log10();
                        let err = got - want;
                        let (lo, hi) = match os {
                            // EBU Tech 3341 only specifies 48 kHz. Elsewhere
                            // the annex 2 filter's own passband ripple
                            // over-reads up to +0.21 dB (192 kHz, 15 kHz):
                            // an internal tolerance, ADR 0004 §3.3.
                            TpOversampling::X4 if sr == 48_000.0 => (-0.4, 0.2),
                            TpOversampling::X4 => (-0.4, 0.25),
                            TpOversampling::X8 => (-0.01, 0.01),
                        };
                        assert!(
                            (lo..=hi).contains(&err),
                            "{os:?} {sr} Hz {freq} Hz phase {phase}: {err:+.3} dB"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dc_and_silence() {
        for os in TpOversampling::ALL {
            let mut d = TruePeakDetector::new(os);
            let mut p = 0.0;
            for _ in 0..200 {
                p = d.process_sample(0.5);
            }
            assert!((p - 0.5).abs() < 0.01, "{os:?}: {p}");
            d.reset();
            assert_eq!(d.process_sample(0.0), 0.0);
            assert_eq!(d.process_sample(f32::NAN), 0.0);
        }
    }

    #[test]
    fn latency_matches_the_filter_delay() {
        assert_eq!(
            TruePeakDetector::new(TpOversampling::X4).latency_samples(),
            6
        );
        assert_eq!(
            TruePeakDetector::new(TpOversampling::X8).latency_samples(),
            8
        );
        // An impulse is reported within the declared latency.
        for os in TpOversampling::ALL {
            let mut d = TruePeakDetector::new(os);
            let lat = d.latency_samples() as usize;
            let mut seen = None;
            for i in 0..64 {
                let p = d.process_sample(if i == 0 { 1.0 } else { 0.0 });
                if p > 0.9 && seen.is_none() {
                    seen = Some(i);
                }
            }
            let at = seen.expect("impulse detected");
            assert!(at <= lat, "{os:?}: {at} > {lat}");
        }
    }
}
