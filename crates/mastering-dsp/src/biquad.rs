//! Second-order IIR sections and filter design.
//!
//! Coefficients follow the RBJ "Audio EQ Cookbook" (bilinear transform
//! with frequency pre-warping, so the corner/centre frequency is exact).
//! Low/high-pass slopes are Butterworth cascades: order 1 to 8, built
//! from one first-order section (odd orders) and second-order sections.
//! Everything runs in f64.

use crate::det::Det;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

use mastering_protocol::{FilterType, Slope};

/// Maximum number of sections per band: 48 dB/oct = order 8 = 4 biquads.
pub const MAX_SECTIONS: usize = 4;

/// Highest design frequency, as a fraction of the sample rate. Keeps the
/// pre-warp `tan` finite and the filter stable at 44.1 kHz with a 20 kHz
/// setting.
const MAX_FREQ_RATIO: f64 = 0.49;

/// Normalized coefficients (`a0 = 1`):
/// `y = b0·x + b1·x[-1] + b2·x[-2] - a1·y[-1] - a2·y[-2]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl BiquadCoefs {
    /// Pass-through.
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn normalized(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        let inv = 1.0 / a0;
        Self {
            b0: b0 * inv,
            b1: b1 * inv,
            b2: b2 * inv,
            a1: a1 * inv,
            a2: a2 * inv,
        }
    }

    /// Magnitude of the response at `freq` (Hz), linear.
    #[must_use]
    pub fn magnitude(&self, sample_rate: f64, freq: f64) -> f64 {
        let w = 2.0 * PI * freq / sample_rate;
        let (c1, s1) = (w.dcos(), w.dsin());
        let (c2, s2) = ((2.0 * w).dcos(), (2.0 * w).dsin());
        // H(e^jw) = (b0 + b1 e^-jw + b2 e^-2jw) / (1 + a1 e^-jw + a2 e^-2jw)
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

/// Stereo biquad, transposed direct form II, f64 state.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    c: BiquadCoefs,
    s1: [f64; 2],
    s2: [f64; 2],
}

impl Default for Biquad {
    fn default() -> Self {
        Self {
            c: BiquadCoefs::IDENTITY,
            s1: [0.0; 2],
            s2: [0.0; 2],
        }
    }
}

impl Biquad {
    /// Change coefficients, keeping the state (no reset, no click).
    #[inline]
    pub fn set_coefs(&mut self, c: BiquadCoefs) {
        self.c = c;
    }

    #[must_use]
    pub fn coefs(&self) -> BiquadCoefs {
        self.c
    }

    /// Set state values smaller than `floor` in magnitude to zero (no
    /// subnormal numbers on a decaying tail).
    #[inline]
    pub fn flush_denormals(&mut self, floor: f64) {
        for v in self.s1.iter_mut().chain(self.s2.iter_mut()) {
            if v.abs() < floor {
                *v = 0.0;
            }
        }
    }

    pub fn reset(&mut self) {
        self.s1 = [0.0; 2];
        self.s2 = [0.0; 2];
    }

    #[inline]
    fn tick(&mut self, ch: usize, x: f64) -> f64 {
        let c = &self.c;
        let y = c.b0 * x + self.s1[ch];
        self.s1[ch] = c.b1 * x - c.a1 * y + self.s2[ch];
        self.s2[ch] = c.b2 * x - c.a2 * y;
        y
    }

    #[inline]
    pub fn process_sample(&mut self, l: f64, r: f64) -> (f64, f64) {
        (self.tick(0, l), self.tick(1, r))
    }
}

/// Coefficients of one band: up to [`MAX_SECTIONS`] cascaded sections,
/// the unused ones set to identity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandDesign {
    pub sections: [BiquadCoefs; MAX_SECTIONS],
    pub len: usize,
}

impl BandDesign {
    /// Linear magnitude of the cascade at `freq`.
    #[must_use]
    pub fn magnitude(&self, sample_rate: f64, freq: f64) -> f64 {
        self.sections[..self.len]
            .iter()
            .map(|c| c.magnitude(sample_rate, freq))
            .product()
    }
}

/// Q of each second-order section of an order-`n` Butterworth filter,
/// in decreasing order (most resonant first).
#[must_use]
pub fn butterworth_qs(order: usize) -> ([f64; MAX_SECTIONS], usize) {
    let mut qs = [FRAC_1_SQRT_2; MAX_SECTIONS];
    let pairs = order / 2;
    #[allow(clippy::cast_precision_loss)]
    let n = order as f64;
    for (k, q) in qs.iter_mut().enumerate().take(pairs) {
        #[allow(clippy::cast_precision_loss)]
        let theta = (2.0 * k as f64 + 1.0) * PI / (2.0 * n);
        *q = 1.0 / (2.0 * theta.dsin());
    }
    (qs, pairs)
}

/// Design one band. `freq` is clamped below Nyquist, `q` must be > 0.
/// For low/high pass, `gain_db` is ignored and `q` scales the resonance
/// of the most resonant section by `q / 0.707` (no effect at 6 dB/oct).
/// For bell and shelves, `slope` is ignored.
#[must_use]
pub fn design(
    kind: FilterType,
    sample_rate: f64,
    freq: f64,
    gain_db: f64,
    q: f64,
    slope: Slope,
) -> BandDesign {
    let freq = freq.min(MAX_FREQ_RATIO * sample_rate).max(1.0);
    let w0 = 2.0 * PI * freq / sample_rate;
    let (cw, sw) = (w0.dcos(), w0.dsin());
    let mut out = BandDesign {
        sections: [BiquadCoefs::IDENTITY; MAX_SECTIONS],
        len: 1,
    };
    match kind {
        FilterType::Bell => {
            let a = 10f64.dpowf(gain_db / 40.0);
            let alpha = sw / (2.0 * q);
            out.sections[0] = BiquadCoefs::normalized(
                1.0 + alpha * a,
                -2.0 * cw,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cw,
                1.0 - alpha / a,
            );
        }
        FilterType::LowShelf | FilterType::HighShelf => {
            let a = 10f64.dpowf(gain_db / 40.0);
            let alpha = sw / (2.0 * q);
            let k = 2.0 * a.sqrt() * alpha;
            let (ap1, am1) = (a + 1.0, a - 1.0);
            out.sections[0] = if kind == FilterType::LowShelf {
                BiquadCoefs::normalized(
                    a * (ap1 - am1 * cw + k),
                    2.0 * a * (am1 - ap1 * cw),
                    a * (ap1 - am1 * cw - k),
                    ap1 + am1 * cw + k,
                    -2.0 * (am1 + ap1 * cw),
                    ap1 + am1 * cw - k,
                )
            } else {
                BiquadCoefs::normalized(
                    a * (ap1 + am1 * cw + k),
                    -2.0 * a * (am1 + ap1 * cw),
                    a * (ap1 + am1 * cw - k),
                    ap1 - am1 * cw + k,
                    2.0 * (am1 - ap1 * cw),
                    ap1 - am1 * cw - k,
                )
            };
        }
        FilterType::LowPass | FilterType::HighPass => {
            let low = kind == FilterType::LowPass;
            let order = slope.order();
            let (mut qs, pairs) = butterworth_qs(order);
            if pairs > 0 {
                qs[0] *= q / FRAC_1_SQRT_2;
            }
            let mut len = 0;
            if order % 2 == 1 {
                // First order, bilinear with pre-warp: K = tan(w0/2).
                let k = (w0 / 2.0).dtan();
                out.sections[len] = if low {
                    BiquadCoefs::normalized(k, k, 0.0, k + 1.0, k - 1.0, 0.0)
                } else {
                    BiquadCoefs::normalized(1.0, -1.0, 0.0, k + 1.0, k - 1.0, 0.0)
                };
                len += 1;
            }
            for &qk in &qs[..pairs] {
                let alpha = sw / (2.0 * qk);
                out.sections[len] = if low {
                    BiquadCoefs::normalized(
                        (1.0 - cw) / 2.0,
                        1.0 - cw,
                        (1.0 - cw) / 2.0,
                        1.0 + alpha,
                        -2.0 * cw,
                        1.0 - alpha,
                    )
                } else {
                    BiquadCoefs::normalized(
                        (1.0 + cw) / 2.0,
                        -(1.0 + cw),
                        (1.0 + cw) / 2.0,
                        1.0 + alpha,
                        -2.0 * cw,
                        1.0 - alpha,
                    )
                };
                len += 1;
            }
            out.len = len;
        }
    }
    out
}

/// Band-pass with 0 dB at `freq` (RBJ, constant peak gain), bandwidth
/// set by `q`. The dynamic EQ's bell detector.
#[must_use]
pub fn band_pass(sample_rate: f64, freq: f64, q: f64) -> BiquadCoefs {
    let freq = freq.min(MAX_FREQ_RATIO * sample_rate).max(1.0);
    let w0 = 2.0 * PI * freq / sample_rate;
    let (cw, sw) = (w0.dcos(), w0.dsin());
    let alpha = sw / (2.0 * q);
    BiquadCoefs::normalized(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cw, 1.0 - alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(x: f64) -> f64 {
        20.0 * x.log10()
    }

    #[test]
    fn butterworth_section_qs() {
        let (q, n) = butterworth_qs(2);
        assert_eq!(n, 1);
        assert!((q[0] - FRAC_1_SQRT_2).abs() < 1e-12);
        let (q, n) = butterworth_qs(4);
        assert_eq!(n, 2);
        assert!((q[0] - 1.306_562_964_876_376_6).abs() < 1e-9);
        assert!((q[1] - 0.541_196_100_146_197).abs() < 1e-9);
        let (q, n) = butterworth_qs(3);
        assert_eq!(n, 1);
        assert!((q[0] - 1.0).abs() < 1e-12);
        assert_eq!(butterworth_qs(1).1, 0);
        assert_eq!(butterworth_qs(8).1, 4);
    }

    #[test]
    fn section_count_matches_slope() {
        for (slope, n) in Slope::ALL.iter().zip([1, 1, 2, 2, 3, 4]) {
            let d = design(
                FilterType::LowPass,
                48_000.0,
                1000.0,
                0.0,
                FRAC_1_SQRT_2,
                *slope,
            );
            assert_eq!(d.len, n, "{slope:?}");
        }
        assert_eq!(
            design(FilterType::Bell, 48_000.0, 1000.0, 3.0, 1.0, Slope::Db48).len,
            1
        );
    }

    #[test]
    fn identity_is_flat() {
        for f in [20.0, 1000.0, 20_000.0] {
            assert!((BiquadCoefs::IDENTITY.magnitude(48_000.0, f) - 1.0).abs() < 1e-15);
        }
    }

    #[test]
    fn bell_and_shelves_hit_their_gain() {
        let sr = 48_000.0;
        let bell = design(FilterType::Bell, sr, 1000.0, 6.0, 1.0, Slope::Db12);
        assert!((db(bell.magnitude(sr, 1000.0)) - 6.0).abs() < 1e-9);
        assert!(db(bell.magnitude(sr, 20.0)).abs() < 0.05);
        let ls = design(
            FilterType::LowShelf,
            sr,
            200.0,
            -9.0,
            FRAC_1_SQRT_2,
            Slope::Db12,
        );
        assert!((db(ls.magnitude(sr, 10.0)) + 9.0).abs() < 0.05);
        assert!(db(ls.magnitude(sr, 15_000.0)).abs() < 0.05);
        let hs = design(
            FilterType::HighShelf,
            sr,
            5000.0,
            4.0,
            FRAC_1_SQRT_2,
            Slope::Db12,
        );
        assert!((db(hs.magnitude(sr, 23_000.0)) - 4.0).abs() < 0.05);
        assert!(db(hs.magnitude(sr, 50.0)).abs() < 0.05);
    }
}
