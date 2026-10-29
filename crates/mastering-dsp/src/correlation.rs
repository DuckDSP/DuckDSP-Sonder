//! Stereo correlation and mono loss meter (ADR 0006 §3.4, É5).
//!
//! Exponential averages (time constant [`CORRELATION_TAU_MS`]) of `l·r`,
//! `l²` and `r²`, without mean removal, as the offline
//! `mastering_analysis` correlation: 1 mono, 0 unrelated, −1 opposite
//! polarity. Mono loss is the level drop of `(l + r)/2` against the
//! stereo signal, `−10·log10((l² + r² + 2lr) / (2·(l² + r²)))`: 0 dB for
//! mono, 3 dB for unrelated channels, capped at [`MONO_LOSS_MAX_DB`].

use crate::det::Det;

/// Integration time constant, ms.
pub const CORRELATION_TAU_MS: f64 = 300.0;
/// Mono loss shown for opposite polarity (and anything beyond).
pub const MONO_LOSS_MAX_DB: f64 = 60.0;

/// Below this mean power the meter reads as silence (correlation 1,
/// mono loss 0).
const SILENCE: f64 = 1e-12;

#[derive(Debug, Clone, Copy)]
pub struct CorrelationMeter {
    coef: f64,
    lr: f64,
    ll: f64,
    rr: f64,
}

impl Default for CorrelationMeter {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl CorrelationMeter {
    #[must_use]
    pub fn new(sample_rate: f64) -> Self {
        let mut m = Self {
            coef: 0.0,
            lr: 0.0,
            ll: 0.0,
            rr: 0.0,
        };
        m.set_sample_rate(sample_rate);
        m
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.coef = 1.0 - (-1000.0 / (CORRELATION_TAU_MS * sample_rate)).dexp();
    }

    pub fn reset(&mut self) {
        (self.lr, self.ll, self.rr) = (0.0, 0.0, 0.0);
    }

    #[inline]
    pub fn push(&mut self, l: f64, r: f64) {
        let c = self.coef;
        self.lr += c * (l * r - self.lr);
        self.ll += c * (l * l - self.ll);
        self.rr += c * (r * r - self.rr);
        if self.ll + self.rr < 1e-30 {
            self.reset(); // no subnormal numbers
        }
    }

    /// −1 to 1; 1 for silence.
    #[must_use]
    pub fn correlation(&self) -> f64 {
        if self.ll < SILENCE || self.rr < SILENCE {
            // One channel silent: unrelated, unless both are.
            return if self.ll + self.rr < SILENCE {
                1.0
            } else {
                0.0
            };
        }
        (self.lr / (self.ll * self.rr).sqrt()).clamp(-1.0, 1.0)
    }

    /// Positive dB, 0 for mono or silence.
    #[must_use]
    pub fn mono_loss_db(&self) -> f64 {
        let p = self.ll + self.rr;
        if p < SILENCE {
            return 0.0;
        }
        let ratio = (p + 2.0 * self.lr) / (2.0 * p);
        if ratio <= 0.0 {
            return MONO_LOSS_MAX_DB;
        }
        (-10.0 * ratio.dlog10()).clamp(0.0, MONO_LOSS_MAX_DB)
    }
}
