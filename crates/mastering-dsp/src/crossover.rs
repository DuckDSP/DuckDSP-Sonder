//! Linkwitz-Riley crossovers (ADR 0006 §3.2), shared by the multiband
//! compressor (É4) and the imager (É5).
//!
//! A [`LinkwitzRiley4`] split is two cascaded 2nd-order Butterworth
//! low-passes and two high-passes (24 dB/oct, −6 dB at the crossover).
//! Low plus high is a 2nd-order all-pass at the crossover frequency, so
//! [`BandSplitter4`] runs the lower bands through the all-passes of the
//! splits above them: the four bands then sum to one all-pass, flat in
//! magnitude.

use crate::det::Det;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

use mastering_protocol::{FilterType, Slope};

use crate::biquad::{Biquad, BiquadCoefs, design};

/// Highest design frequency, as a fraction of the sample rate.
const MAX_FREQ_RATIO: f64 = 0.49;

/// 2nd-order all-pass at `freq` with Butterworth Q: the phase of a
/// Linkwitz-Riley 24 dB/oct split.
#[must_use]
pub fn all_pass(sample_rate: f64, freq: f64) -> BiquadCoefs {
    let freq = freq.min(MAX_FREQ_RATIO * sample_rate).max(1.0);
    let w0 = 2.0 * PI * freq / sample_rate;
    let (cw, sw) = (w0.dcos(), w0.dsin());
    let alpha = sw / (2.0 * FRAC_1_SQRT_2);
    let inv = 1.0 / (1.0 + alpha);
    BiquadCoefs {
        b0: (1.0 - alpha) * inv,
        b1: -2.0 * cw * inv,
        b2: 1.0,
        a1: -2.0 * cw * inv,
        a2: (1.0 - alpha) * inv,
    }
}

/// One stereo Linkwitz-Riley 24 dB/oct split.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkwitzRiley4 {
    lp: [Biquad; 2],
    hp: [Biquad; 2],
}

impl LinkwitzRiley4 {
    /// New crossover frequency, keeping the state.
    pub fn set_freq(&mut self, sample_rate: f64, freq: f64) {
        let lp = design(
            FilterType::LowPass,
            sample_rate,
            freq,
            0.0,
            FRAC_1_SQRT_2,
            Slope::Db12,
        )
        .sections[0];
        let hp = design(
            FilterType::HighPass,
            sample_rate,
            freq,
            0.0,
            FRAC_1_SQRT_2,
            Slope::Db12,
        )
        .sections[0];
        for b in &mut self.lp {
            b.set_coefs(lp);
        }
        for b in &mut self.hp {
            b.set_coefs(hp);
        }
    }

    pub fn reset(&mut self) {
        for b in self.lp.iter_mut().chain(self.hp.iter_mut()) {
            b.reset();
        }
    }

    /// `((low l, low r), (high l, high r))`.
    #[inline]
    pub fn split(&mut self, l: f64, r: f64) -> ((f64, f64), (f64, f64)) {
        let (a, b) = self.lp[0].process_sample(l, r);
        let low = self.lp[1].process_sample(a, b);
        let (a, b) = self.hp[0].process_sample(l, r);
        let high = self.hp[1].process_sample(a, b);
        (low, high)
    }

    /// The high-pass half alone (the low-pass state is left as is).
    #[inline]
    pub fn high(&mut self, l: f64, r: f64) -> (f64, f64) {
        let (a, b) = self.hp[0].process_sample(l, r);
        self.hp[1].process_sample(a, b)
    }

    /// Zero state values below `floor` (no subnormal numbers).
    pub fn flush_denormals(&mut self, floor: f64) {
        self.flush(floor);
    }

    fn flush(&mut self, floor: f64) {
        for b in self.lp.iter_mut().chain(self.hp.iter_mut()) {
            b.flush_denormals(floor);
        }
    }
}

/// Four bands from three crossovers, summing to an all-pass.
#[derive(Debug, Clone, Copy, Default)]
pub struct BandSplitter4 {
    x: [LinkwitzRiley4; 3],
    /// Band 1 through the all-passes of crossovers 2 and 3, band 2
    /// through the one of crossover 3.
    ap1: [Biquad; 2],
    ap2: Biquad,
}

impl BandSplitter4 {
    /// New crossovers (ascending), keeping the state.
    pub fn set_freqs(&mut self, sample_rate: f64, freqs: [f64; 3]) {
        for (x, f) in self.x.iter_mut().zip(freqs) {
            x.set_freq(sample_rate, f);
        }
        self.ap1[0].set_coefs(all_pass(sample_rate, freqs[1]));
        self.ap1[1].set_coefs(all_pass(sample_rate, freqs[2]));
        self.ap2.set_coefs(all_pass(sample_rate, freqs[2]));
    }

    pub fn reset(&mut self) {
        for x in &mut self.x {
            x.reset();
        }
        for b in self.ap1.iter_mut().chain(std::iter::once(&mut self.ap2)) {
            b.reset();
        }
    }

    /// The four bands, low to high, as `(l, r)`.
    #[inline]
    pub fn split(&mut self, l: f64, r: f64) -> [(f64, f64); 4] {
        let (b1, rest) = self.x[0].split(l, r);
        let (b2, rest) = self.x[1].split(rest.0, rest.1);
        let (b3, b4) = self.x[2].split(rest.0, rest.1);
        let b1 = self.ap1[0].process_sample(b1.0, b1.1);
        let b1 = self.ap1[1].process_sample(b1.0, b1.1);
        let b2 = self.ap2.process_sample(b2.0, b2.1);
        [b1, b2, b3, b4]
    }

    /// Zero state values below `floor` (no subnormal numbers).
    pub fn flush_denormals(&mut self, floor: f64) {
        for x in &mut self.x {
            x.flush(floor);
        }
        for b in self.ap1.iter_mut().chain(std::iter::once(&mut self.ap2)) {
            b.flush_denormals(floor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Magnitude (dB) of the summed bands at `freq`, from a long sine.
    fn sum_db(sr: f64, freqs: [f64; 3], f: f64) -> f64 {
        let mut s = BandSplitter4::default();
        s.set_freqs(sr, freqs);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (sr * 0.5) as usize;
        let (mut e_in, mut e_out) = (0.0, 0.0);
        for i in 0..n {
            #[allow(clippy::cast_precision_loss)]
            let x = (2.0 * PI * f * i as f64 / sr).sin();
            let y: f64 = s.split(x, x).iter().map(|b| b.0).sum();
            if i > n / 2 {
                e_in += x * x;
                e_out += y * y;
            }
        }
        10.0 * (e_out / e_in).log10()
    }

    #[test]
    fn bands_sum_flat() {
        for f in [
            20.0, 100.0, 120.0, 1000.0, 3000.0, 5000.0, 15_000.0, 20_000.0,
        ] {
            let db = sum_db(48_000.0, [120.0, 1000.0, 5000.0], f);
            assert!(db.abs() < 0.01, "{f} Hz: {db} dB");
        }
    }
}
