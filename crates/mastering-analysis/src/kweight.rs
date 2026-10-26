//! K-weighting filter of ITU-R BS.1770-4, at any sample rate.
//!
//! BS.1770 publishes coefficients for 48 kHz only. They are rebuilt here
//! from the analog prototypes they come from (high-shelf at ~1682 Hz,
//! +4 dB; high-pass at ~38 Hz), with the bilinear transform at the
//! actual rate, as libebur128 does. At 48 kHz this reproduces the
//! published coefficients (test below).

use mastering_dsp::biquad::{Biquad, BiquadCoefs};

const SHELF_F0: f64 = 1_681.974_450_955_533;
const SHELF_GAIN_DB: f64 = 3.999_843_853_973_347;
const SHELF_Q: f64 = 0.707_175_236_955_419_6;
const HP_F0: f64 = 38.135_470_876_024_44;
const HP_Q: f64 = 0.500_327_037_323_877_3;

/// Stage 1 (head-related shelf) coefficients at `sample_rate`.
#[must_use]
pub fn shelf(sample_rate: f64) -> BiquadCoefs {
    let k = (std::f64::consts::PI * SHELF_F0 / sample_rate).tan();
    let vh = 10f64.powf(SHELF_GAIN_DB / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / SHELF_Q + k * k;
    BiquadCoefs {
        b0: (vh + vb * k / SHELF_Q + k * k) / a0,
        b1: 2.0 * (k * k - vh) / a0,
        b2: (vh - vb * k / SHELF_Q + k * k) / a0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / SHELF_Q + k * k) / a0,
    }
}

/// Stage 2 (RLB high-pass) coefficients at `sample_rate`.
#[must_use]
pub fn highpass(sample_rate: f64) -> BiquadCoefs {
    let k = (std::f64::consts::PI * HP_F0 / sample_rate).tan();
    let a0 = 1.0 + k / HP_Q + k * k;
    BiquadCoefs {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / HP_Q + k * k) / a0,
    }
}

/// Stereo K-weighting filter: shelf then high-pass, f64 state.
#[derive(Debug, Clone, Copy)]
pub struct KWeighting {
    stage1: Biquad,
    stage2: Biquad,
}

impl KWeighting {
    #[must_use]
    pub fn new(sample_rate: f64) -> Self {
        let mut stage1 = Biquad::default();
        stage1.set_coefs(shelf(sample_rate));
        let mut stage2 = Biquad::default();
        stage2.set_coefs(highpass(sample_rate));
        Self { stage1, stage2 }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f64, r: f64) -> (f64, f64) {
        let (l, r) = self.stage1.process_sample(l, r);
        self.stage2.process_sample(l, r)
    }

    pub fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficients_at_48k_are_the_published_ones() {
        // ITU-R BS.1770-4, tables 1 and 2.
        let s = shelf(48_000.0);
        for (got, want) in [
            (s.b0, 1.535_124_859_586_97),
            (s.b1, -2.691_696_189_406_38),
            (s.b2, 1.198_392_810_852_85),
            (s.a1, -1.690_659_293_182_41),
            (s.a2, 0.732_480_774_215_85),
        ] {
            assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        }
        let h = highpass(48_000.0);
        assert_eq!((h.b0, h.b1, h.b2), (1.0, -2.0, 1.0));
        assert!((h.a1 - -1.990_047_454_833_98).abs() < 1e-9);
        assert!((h.a2 - 0.990_072_250_366_21).abs() < 1e-9);
    }

    #[test]
    fn response_is_the_same_curve_at_every_rate() {
        // +0.7 dB at 1 kHz (what makes a -23 dBFS stereo sine read
        // -23 LUFS), a ~4 dB shelf above 4 kHz, the high-pass below
        // 100 Hz.
        for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            let db = |f: f64| {
                20.0 * (shelf(sr).magnitude(sr, f) * highpass(sr).magnitude(sr, f)).log10()
            };
            // The bilinear transform is exact at the prototype corners,
            // not at 1 kHz: 0.671 dB at 192 kHz against 0.691 at 48 kHz,
            // a 0.02 LU difference (EBU tolerance: 0.1 LU).
            assert!((db(1_000.0) - 0.691).abs() < 0.025, "{sr}: {}", db(1_000.0));
            assert!((db(10_000.0) - 4.0).abs() < 0.2, "{sr}: {}", db(10_000.0));
            assert!(db(20.0) < -10.0, "{sr}: {}", db(20.0));
        }
    }
}
