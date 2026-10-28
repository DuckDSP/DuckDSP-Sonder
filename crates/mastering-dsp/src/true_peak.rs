//! True-peak detection by polyphase interpolation (ITU-R BS.1770-4,
//! annex 2).
//!
//! One detector serves both the limiter (detection, ADR 0004 §3.2) and
//! the true-peak meter (`mastering-analysis`): the ceiling one guarantees
//! is measured by the other with the same filter.
//!
//! 4x uses the 48-tap filter published in BS.1770-4 annex 2 (12 taps per
//! phase). 8x uses a 512-tap equiripple filter (64 taps per phase,
//! `scripts/design-x8-filter.py`): flat within ±0.012 dB up to 0.47 fs,
//! 78 dB of rejection from 0.53 fs, for detection closer to the analog
//! peak near Nyquist.

use mastering_protocol::TpOversampling;

use crate::true_peak_x8::X8_COEFS;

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
const X8_TAPS: usize = 64;

/// Largest phase count and taps per phase, for fixed storage.
const MAX_PHASES: usize = 8;
const MAX_TAPS: usize = X8_TAPS;
/// See [`TruePeakDetector::process_f64_above`].
const BOUND_COOLDOWN: u32 = 16;

#[derive(Debug, Clone)]
pub struct TruePeakDetector {
    phases: usize,
    taps: usize,
    /// `coefs[k][p]` multiplies `x[n - k]` for output phase `p`: taps
    /// outer, phases inner, so every phase accumulates side by side in
    /// one vectorizable loop (each phase still sums in tap order, so the
    /// result is the same as phase by phase).
    coefs: [[f64; MAX_PHASES]; MAX_TAPS],
    /// `max_p |coefs[k][p]|`: `Σ bound[k]·|x[n − k]|` bounds every phase's
    /// output (see [`process_f64_above`](Self::process_f64_above)).
    bound: [f64; MAX_TAPS],
    /// Input history, stored twice so the newest `taps` samples are
    /// always contiguous: `hist[pos..pos + taps]`, newest first.
    hist: [f64; 2 * MAX_TAPS],
    pos: usize,
    /// The CPU runs AVX2: use the AVX2 build of the convolution.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    avx2: bool,
    /// Samples left during which `process_f64_above` convolves without
    /// trying the bound, after the bound failed.
    cooldown: u32,
}

impl TruePeakDetector {
    /// Allocation free (the filters are constant tables).
    #[must_use]
    pub fn new(oversampling: TpOversampling) -> Self {
        let mut coefs = [[0.0; MAX_PHASES]; MAX_TAPS];
        let (phases, taps) = match oversampling {
            TpOversampling::X4 => {
                for k in 0..BS1770_TAPS {
                    coefs[k][0] = BS1770_PHASE0[k];
                    coefs[k][1] = BS1770_PHASE1[k];
                    coefs[k][2] = BS1770_PHASE1[BS1770_TAPS - 1 - k];
                    coefs[k][3] = BS1770_PHASE0[BS1770_TAPS - 1 - k];
                }
                (4, BS1770_TAPS)
            }
            TpOversampling::X8 => {
                for (p, phase) in X8_COEFS.iter().enumerate() {
                    for (k, &c) in phase.iter().enumerate() {
                        coefs[k][p] = c;
                    }
                }
                (8, X8_TAPS)
            }
        };
        let mut bound = [0.0; MAX_TAPS];
        for (b, c) in bound.iter_mut().zip(&coefs) {
            *b = c.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        }
        Self {
            phases,
            taps,
            coefs,
            bound,
            hist: [0.0; 2 * MAX_TAPS],
            pos: 0,
            avx2: has_avx2(),
            cooldown: 0,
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
        self.cooldown = 0;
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
        self.peak_now()
    }

    /// [`process_f64`](Self::process_f64) for a caller that only needs
    /// the peak when it exceeds `limit`: when a cheap bound proves that no
    /// interpolated sample can exceed `limit`, the convolution is skipped
    /// and 0 is returned. Otherwise the result is `process_f64`'s, bit for
    /// bit, so `max(…, result) > limit` decides the same either way.
    ///
    /// The bound is `B = Σk maxp |c[k][p]| · |x[n − k]|` ≥ `|y_p|` for
    /// every phase `p` (triangle inequality).
    ///
    /// Rounding (all in f64, `u = 2⁻⁵³`; `γₙ = n·u / (1 − n·u)`): the
    /// coefficients `maxp |c|` and `|x|` are exact; every term of `B` is
    /// non-negative, and each goes through one product, at most 7 additions
    /// in its partial sum and 7 more when the 8 partial sums are added, so
    /// the computed `B̂ ≥ B·(1 − γ₁₅)`. The convolution rounds each phase
    /// through 64 products and 64 additions in sequence:
    /// `|ŷ_p| ≤ |y_p| + γ₆₄·Σk |c[k][p]|·|x[n − k]| ≤ B·(1 + γ₆₄)`. Hence
    /// `B̂ ≤ limit·(1 − 1e-9)` gives
    /// `|ŷ_p| ≤ limit·(1 − 1e-9)·(1 + γ₆₄)/(1 − γ₁₅) < limit`, since
    /// `γ₆₄ + γ₁₅ ≈ 8.8e-15` is five orders of magnitude below the 1e-9
    /// margin (the product `limit·(1 − 1e-9)` adds one more `u`). Flush to
    /// zero can only drop terms below 2⁻¹⁰²², far under any ceiling. The
    /// bound costs one multiply-add per tap in 8 independent partial sums, an
    /// eighth of the 8x convolution (ADR 0005 É2). Where the bound fails
    /// (a signal at the limit), it is not tried again for
    /// [`BOUND_COOLDOWN`] samples, so hard limiting pays for it on one
    /// sample in 17 only. Real-time safe.
    #[inline]
    pub fn process_f64_above(&mut self, x: f64, limit: f64) -> f64 {
        self.push_f64(x);
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return self.peak_now();
        }
        let t = self.taps;
        let h = &self.hist[self.pos..self.pos + t];
        let mut acc = [0.0f64; 8];
        let (b, h) = (&self.bound[..t], h);
        let mut chunks = b.chunks_exact(8).zip(h.chunks_exact(8));
        for (bc, hc) in &mut chunks {
            for j in 0..8 {
                acc[j] += bc[j] * hc[j].abs();
            }
        }
        let tail = t - t % 8;
        for (j, (bv, hv)) in b[tail..].iter().zip(&h[tail..]).enumerate() {
            acc[j] += bv * hv.abs();
        }
        if acc.iter().sum::<f64>() <= limit * (1.0 - 1e-9) {
            return 0.0;
        }
        self.cooldown = BOUND_COOLDOWN;
        self.peak_now()
    }

    /// Peak of the interpolated samples for the history as it stands.
    #[inline]
    fn peak_now(&self) -> f64 {
        let t = self.taps;
        let h = &self.hist[self.pos..self.pos + t];
        let c = &self.coefs[..t];
        #[cfg(target_arch = "x86_64")]
        if self.avx2 {
            // SAFETY: `avx2` is set only when the CPU reports AVX2.
            return unsafe {
                if self.phases == 4 {
                    peak_of_avx2::<4>(c, h)
                } else {
                    peak_of_avx2::<8>(c, h)
                }
            };
        }
        if self.phases == 4 {
            Self::peak_of::<4>(c, h)
        } else {
            Self::peak_of::<8>(c, h)
        }
    }

    /// The convolution of every phase. Plain `*` and `+`: Rust never
    /// fuses them into an FMA, so every build (scalar, SSE2, AVX2) rounds
    /// the same way and gives the same bits.
    #[inline(always)]
    fn peak_of<const P: usize>(coefs: &[[f64; MAX_PHASES]], h: &[f64]) -> f64 {
        let mut y = [0.0f64; P];
        for (c, &x) in coefs.iter().zip(h) {
            for p in 0..P {
                y[p] += c[p] * x;
            }
        }
        y.iter().fold(0.0f64, |m, v| m.max(v.abs()))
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

fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// [`TruePeakDetector::peak_of`] compiled for AVX2 (4 f64 lanes instead
/// of SSE2's 2). AVX2 only, not FMA: the products and sums stay separate
/// roundings, so the result is bit-identical to the baseline build
/// (ADR 0005 É1). aarch64 needs nothing: NEON is its baseline.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn peak_of_avx2<const P: usize>(coefs: &[[f64; MAX_PHASES]], h: &[f64]) -> f64 {
    TruePeakDetector::peak_of::<P>(coefs, h)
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
                            // Within the 8x filter's ±0.012 dB ripple.
                            TpOversampling::X8 => (-0.015, 0.015),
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
            32
        );
        // An impulse is reported within the declared latency.
        for os in TpOversampling::ALL {
            let mut d = TruePeakDetector::new(os);
            let lat = d.latency_samples() as usize;
            let mut seen = None;
            for i in 0..128 {
                let p = d.process_sample(if i == 0 { 1.0 } else { 0.0 });
                if p > 0.9 && seen.is_none() {
                    seen = Some(i);
                }
            }
            let at = seen.expect("impulse detected");
            assert!(at <= lat, "{os:?}: {at} > {lat}");
        }
    }

    /// The AVX2 build matches the baseline build bit for bit (4x and
    /// 8x, random input). Skipped on CPUs without AVX2.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_build_is_bit_identical_to_the_baseline() {
        if !has_avx2() {
            eprintln!("no AVX2 on this CPU: skipped");
            return;
        }
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 * 4.0 - 2.0
        };
        for os in [TpOversampling::X4, TpOversampling::X8] {
            let mut fast = TruePeakDetector::new(os);
            let mut base = TruePeakDetector::new(os);
            base.avx2 = false;
            assert!(fast.avx2);
            for i in 0..1_000_000 {
                let x = next();
                let (a, b) = (fast.process_f64(x), base.process_f64(x));
                assert_eq!(a.to_bits(), b.to_bits(), "{os:?} sample {i}: {a} vs {b}");
            }
        }
    }

    /// The bound never lets a peak above the limit through: on noise,
    /// sines up to near fs/2, impulses and full-scale squares, wherever
    /// `process_f64_above` returns 0, `process_f64` is at most the limit,
    /// and elsewhere both agree bit for bit.
    #[test]
    fn the_bound_skips_only_peaks_below_the_limit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        };
        let n = 200_000;
        let mut signals: Vec<Vec<f64>> = vec![(0..n).map(|_| noise()).collect()];
        for f in [0.01, 0.2, 0.45, 0.49] {
            signals.push(
                (0..n)
                    .map(|i| (std::f64::consts::TAU * f * i as f64 + 0.3).sin())
                    .collect(),
            );
        }
        signals.push(
            (0..n)
                .map(|i| if i % 997 == 0 { 1.0 } else { 0.0 })
                .collect(),
        );
        signals.push(
            (0..n)
                .map(|i| if (i / 7) % 2 == 0 { 1.0 } else { -1.0 })
                .collect(),
        );
        for os in [TpOversampling::X4, TpOversampling::X8] {
            for (s, x) in signals.iter().enumerate() {
                for limit in [0.05, 0.3, 0.7, 0.95, 1.0, 1.3, 5.0] {
                    let (mut a, mut b) = (TruePeakDetector::new(os), TruePeakDetector::new(os));
                    let mut skipped = 0usize;
                    for (i, &v) in x.iter().enumerate() {
                        let (fast, full) = (a.process_f64_above(v, limit), b.process_f64(v));
                        if fast == 0.0 {
                            skipped += 1;
                        }
                        if fast == 0.0 && full != 0.0 {
                            assert!(
                                full <= limit,
                                "{os:?} signal {s} limit {limit} at {i}: {full}"
                            );
                        } else {
                            assert_eq!(fast.to_bits(), full.to_bits(), "{os:?} {s} {limit} {i}");
                        }
                    }
                    if limit >= 5.0 && os == TpOversampling::X8 {
                        assert!(
                            skipped > n / 2,
                            "signal {s}: {skipped} quiet at limit 5 (the bound is at most 4.64)"
                        );
                    }
                }
            }
        }
    }

    /// Worst case for the bound: a history whose signs follow one
    /// phase's coefficients, so that phase sums `Σ|c|` with no
    /// cancellation and comes closest to `B`. Just above its peak, the
    /// convolution must be skipped only when that is safe; just below, it
    /// must run and report the peak, bit for bit.
    #[test]
    fn the_bound_holds_with_signs_aligned_on_each_phase() {
        let probe = TruePeakDetector::new(TpOversampling::X8);
        for p in 0..8 {
            for amp in [0.3, 1.0, 1.7] {
                let history: Vec<f64> = (0..X8_TAPS)
                    .map(|k| amp * probe.coefs[k][p].signum())
                    .collect();
                // hist[k] = x[n - k]: push the oldest first.
                let feed = |d: &mut TruePeakDetector, limit: f64| {
                    let mut last = 0.0;
                    for k in (0..X8_TAPS).rev() {
                        last = d.process_f64_above(history[k], limit);
                    }
                    last
                };
                let mut full = TruePeakDetector::new(TpOversampling::X8);
                let mut peak = 0.0;
                for k in (0..X8_TAPS).rev() {
                    peak = full.process_f64(history[k]);
                }
                let aligned: f64 = (0..X8_TAPS).map(|k| probe.coefs[k][p].abs() * amp).sum();
                assert!(
                    peak >= aligned * (1.0 - 1e-12),
                    "phase {p}: {peak} < {aligned}"
                );
                let bound: f64 = (0..X8_TAPS).map(|k| probe.bound[k] * amp).sum();
                for limit in [
                    peak * (1.0 - 1e-12),
                    peak,
                    bound * (1.0 - 1e-9) * (1.0 - 1e-15),
                    bound * (1.0 - 1e-9) * (1.0 + 1e-15),
                    bound * 1.000_001,
                ] {
                    let got = feed(&mut TruePeakDetector::new(TpOversampling::X8), limit);
                    if got == 0.0 {
                        assert!(
                            peak <= limit,
                            "phase {p}, amp {amp}: skipped {peak} > {limit}"
                        );
                    } else {
                        assert_eq!(got.to_bits(), peak.to_bits(), "phase {p}, amp {amp}");
                    }
                    if limit < peak {
                        assert_eq!(got.to_bits(), peak.to_bits(), "a peak over the limit runs");
                    }
                    if limit > bound {
                        assert_eq!(got, 0.0, "phase {p}: the bound proves this one safe");
                    }
                }
            }
        }
    }

    /// Response of the 8x prototype filter at `f` (fraction of the
    /// input rate), normalized to 1 in the passband.
    fn x8_response_db(f: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for i in 0..8 * X8_TAPS {
            let c = X8_COEFS[i % 8][i / 8];
            let w = std::f64::consts::TAU * f * i as f64 / 8.0;
            re += c * w.cos();
            im -= c * w.sin();
        }
        20.0 * (re.hypot(im) / 8.0).log10()
    }

    #[test]
    fn x8_table_is_flat_to_047_fs_and_rejects_images_from_053_fs() {
        // The table is checked here, not trusted from its generator.
        let mut worst_pass: f64 = 0.0;
        for k in 0..=470 {
            worst_pass = worst_pass.max(x8_response_db(k as f64 / 1000.0).abs());
        }
        assert!(worst_pass < 0.012, "passband ripple {worst_pass:.4} dB");
        let mut worst_stop = f64::NEG_INFINITY;
        for k in 530..=4000 {
            worst_stop = worst_stop.max(x8_response_db(k as f64 / 1000.0));
        }
        assert!(worst_stop < -75.0, "stopband {worst_stop:.1} dB");
    }

    #[test]
    fn x8_table_is_linear_phase_with_unity_dc_per_phase_within_the_ripple() {
        let n = 8 * X8_TAPS;
        for i in 0..n {
            let j = n - 1 - i;
            let (a, b) = (X8_COEFS[i % 8][i / 8], X8_COEFS[j % 8][j / 8]);
            assert!((a - b).abs() < 1e-15, "tap {i}: {a} vs {b}");
        }
        for (p, phase) in X8_COEFS.iter().enumerate() {
            let s: f64 = phase.iter().sum();
            // ±0.012 dB.
            assert!((s - 1.0).abs() < 1.4e-3, "phase {p}: DC {s}");
        }
    }

    #[test]
    fn x8_reads_sines_up_to_047_fs() {
        // 4x and the old 8x read low near Nyquist; the new 8x stays
        // within its passband ripple plus the 8-point sampling of the
        // peak (cos(π/8·f/fs) at worst, under 0.2 dB at 0.47 fs).
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            for frac in [0.40, 0.45, 0.47] {
                let freq = frac * sr;
                let mut worst: f64 = 0.0;
                for k in 0..16 {
                    let mut d = TruePeakDetector::new(TpOversampling::X8);
                    let err = tp_db(&mut d, freq, sr, k as f64 * 0.39, 0.8) - 20.0 * 0.8f64.log10();
                    assert!(err < 0.015, "{sr} Hz, {freq} Hz: over-reads {err:+.3} dB");
                    worst = worst.min(err);
                }
                let bound = 20.0 * (std::f64::consts::PI / 8.0 * frac).cos().log10() - 0.015;
                assert!(
                    worst >= bound,
                    "{sr} Hz, {freq} Hz: {worst:+.3} dB < {bound:+.3}"
                );
            }
        }
    }
}
