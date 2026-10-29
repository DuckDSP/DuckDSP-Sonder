//! Polyphase IIR half-band filters for 2× resampling (ADR 0006 §3.3,
//! É6): two parallel chains of first-order all-passes in `z⁻²`
//! (Valenzuela and Constantinides), coefficients from the elliptic
//! design used by Laurent de Soras's HIIR. Minimum phase, no latency
//! beyond the filter's own group delay, about 4 multiplies per
//! coefficient and sample pair.
//!
//! `H(z) = ½·(A₀(z²) + z⁻¹·A₁(z²))`, `A₀` taking the even coefficients
//! and `A₁` the odd ones. Upsampling: `y[2n] = A₀(x)[n]`,
//! `y[2n+1] = A₁(x)[n]`; downsampling: `y[n] = ½·(A₀(x[2n+1]) + A₁(x[2n]))`.

use crate::det::Det;
use std::f64::consts::PI;

/// Most coefficients of one half-band.
pub const MAX_COEFS: usize = 12;

/// All-passes of the first 2× stage and of the second one (4×).
pub const STAGE1_COEFS: usize = 12;
pub const STAGE2_COEFS: usize = 6;

/// Transition band of the first stage at base rate `sr`: the pass band
/// reaches 20 kHz (at least 0.02, the narrowest kept above 120 dB).
#[must_use]
pub fn stage1_transition(sr: f64) -> f64 {
    (0.25 - 20_000.0 / (2.0 * sr)).clamp(0.02, 0.2)
}

/// Transition band of the second stage (from 2× to 4×).
#[must_use]
pub fn stage2_transition(sr: f64) -> f64 {
    (0.25 - 20_000.0 / (4.0 * sr)).clamp(0.1, 0.2)
}

/// Coefficients of a half-band with `n` all-passes and transition band
/// `transition` (fraction of the high sample rate, `0 < t < 0.5`; the
/// pass band ends at `(0.25 − t)·fs`).
#[must_use]
pub fn design(n: usize, transition: f64) -> [f64; MAX_COEFS] {
    assert!(n <= MAX_COEFS);
    let k = ((1.0 - transition * 2.0) * PI / 4.0).dtan().powi(2);
    let kksqrt = (1.0 - k * k).dpowf(0.25);
    let e = 0.5 * (1.0 - kksqrt) / (1.0 + kksqrt);
    let e2 = e * e;
    let e4 = e2 * e2;
    let q = e * (1.0 + e4 * (2.0 + e4 * (15.0 + 150.0 * e4)));
    #[allow(clippy::cast_precision_loss)]
    let order = (n * 2 + 1) as f64;
    let mut out = [0.0; MAX_COEFS];
    for (i, c) in out.iter_mut().take(n).enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let c_idx = (i + 1) as f64;
        let num = acc_num(q, order, c_idx) * q.dpowf(0.25);
        let den = acc_den(q, order, c_idx) + 0.5;
        let ww = num / den;
        let wwsq = ww * ww;
        let x = ((1.0 - wwsq * k) * (1.0 - wwsq / k)).sqrt() / (1.0 + wwsq);
        *c = (1.0 - x) / (1.0 + x);
    }
    out
}

fn acc_num(q: f64, order: f64, c: f64) -> f64 {
    let (mut acc, mut j, mut i) = (0.0, 1.0, 0i32);
    loop {
        let t = q.powi(i * (i + 1)) * (f64::from(i * 2 + 1) * c * PI / order).dsin() * j;
        acc += t;
        j = -j;
        i += 1;
        if t.abs() <= 1e-100 || i > 1000 {
            return acc;
        }
    }
}

fn acc_den(q: f64, order: f64, c: f64) -> f64 {
    let (mut acc, mut j, mut i) = (0.0, -1.0, 1i32);
    loop {
        let t = q.powi(i * i) * (f64::from(i * 2) * c * PI / order).dcos() * j;
        acc += t;
        j = -j;
        i += 1;
        if t.abs() <= 1e-100 || i > 1000 {
            return acc;
        }
    }
}

/// One chain of first-order all-passes at the low rate:
/// `y = a·(x − y₋₁) + x₋₁` per stage.
#[derive(Debug, Clone, Copy, Default)]
struct Chain {
    coefs: [f64; MAX_COEFS / 2],
    x1: [f64; MAX_COEFS / 2],
    y1: [f64; MAX_COEFS / 2],
    n: usize,
}

impl Chain {
    #[inline]
    fn process(&mut self, mut x: f64) -> f64 {
        for i in 0..self.n {
            let y = self.coefs[i] * (x - self.y1[i]) + self.x1[i];
            self.x1[i] = x;
            self.y1[i] = y;
            x = y;
        }
        x
    }

    fn reset(&mut self) {
        self.x1 = [0.0; MAX_COEFS / 2];
        self.y1 = [0.0; MAX_COEFS / 2];
    }

    fn flush(&mut self, floor: f64) {
        for v in self.x1.iter_mut().chain(self.y1.iter_mut()) {
            if v.abs() < floor {
                *v = 0.0;
            }
        }
    }
}

/// The two chains of one half-band.
#[derive(Debug, Clone, Copy, Default)]
pub struct HalfBand {
    a0: Chain,
    a1: Chain,
}

impl HalfBand {
    /// `coefs[..n]` from [`design`].
    #[must_use]
    pub fn new(coefs: &[f64]) -> Self {
        let mut h = Self::default();
        for (i, &c) in coefs.iter().enumerate() {
            let chain = if i % 2 == 0 { &mut h.a0 } else { &mut h.a1 };
            chain.coefs[chain.n] = c;
            chain.n += 1;
        }
        h
    }

    /// One input sample, two output samples (in time order).
    #[inline]
    pub fn upsample(&mut self, x: f64) -> [f64; 2] {
        [self.a0.process(x), self.a1.process(x)]
    }

    /// Two input samples (in time order), one output sample.
    #[inline]
    pub fn downsample(&mut self, x: [f64; 2]) -> f64 {
        0.5 * (self.a0.process(x[1]) + self.a1.process(x[0]))
    }

    pub fn reset(&mut self) {
        self.a0.reset();
        self.a1.reset();
    }

    /// Zero state values below `floor` (no subnormal numbers).
    pub fn flush_denormals(&mut self, floor: f64) {
        self.a0.flush(floor);
        self.a1.flush(floor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Magnitude (dB) of the half-band at `f` (fraction of the high rate).
    fn response_db(coefs: &[f64], f: f64) -> f64 {
        let w = 2.0 * PI * f;
        // A(z²) for one chain at z = e^{jw}: product of (a + z⁻²)/(1 + a z⁻²).
        let chain = |cs: Vec<f64>| {
            let (zr, zi) = ((2.0 * w).cos(), -(2.0 * w).sin());
            let mut acc = (1.0, 0.0);
            for a in cs {
                let num = (a + zr, zi);
                let den = (1.0 + a * zr, a * zi);
                let d = den.0 * den.0 + den.1 * den.1;
                let q = (
                    (num.0 * den.0 + num.1 * den.1) / d,
                    (num.1 * den.0 - num.0 * den.1) / d,
                );
                acc = (acc.0 * q.0 - acc.1 * q.1, acc.0 * q.1 + acc.1 * q.0);
            }
            acc
        };
        let a0 = chain(coefs.iter().step_by(2).copied().collect());
        let a1 = chain(coefs.iter().skip(1).step_by(2).copied().collect());
        let (dr, di) = (w.cos(), -w.sin());
        let b = (a1.0 * dr - a1.1 * di, a1.0 * di + a1.1 * dr);
        let h = (0.5 * (a0.0 + b.0), 0.5 * (a0.1 + b.1));
        10.0 * (h.0 * h.0 + h.1 * h.1).log10()
    }

    #[test]
    fn exciter_designs_reach_their_attenuation() {
        for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            for (n, t, floor) in [
                (STAGE1_COEFS, stage1_transition(sr), -120.0),
                (STAGE2_COEFS, stage2_transition(sr), -100.0),
            ] {
                let c = design(n, t);
                let pass = (0..200)
                    .map(|i| response_db(&c[..n], (0.25 - t) * f64::from(i) / 200.0).abs())
                    .fold(0.0, f64::max);
                let stop = (0..200)
                    .map(|i| response_db(&c[..n], 0.25 + t + (0.25 - t) * f64::from(i) / 200.0))
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(pass < 1e-6, "{sr} {n}: ripple {pass} dB");
                assert!(stop < floor, "{sr} {n}: stop band {stop} dB");
            }
        }
    }
}
