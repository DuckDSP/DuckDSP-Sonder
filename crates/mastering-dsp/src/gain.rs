//! Output gain with click-free global bypass: the phase 0 test module.

use mastering_protocol::{GLOBAL_BYPASS, OUTPUT_GAIN};

use crate::smoother::LinearSmoother;
use crate::{StereoProcessor, db_to_gain};

/// Broadband gain plus bypass crossfade.
///
/// Gain is smoothed in the linear domain. Bypass crossfades between the
/// processed and the dry signal, so toggling it never clicks.
#[derive(Debug, Clone)]
pub struct GainStage {
    gain: LinearSmoother,
    /// 1.0 = processed, 0.0 = bypassed.
    wet: LinearSmoother,
    non_finite_samples: u64,
}

impl Default for GainStage {
    fn default() -> Self {
        Self::new()
    }
}

impl GainStage {
    #[must_use]
    pub fn new() -> Self {
        let gain = db_to_gain(OUTPUT_GAIN.kind.default_plain());
        let wet = if GLOBAL_BYPASS.kind.default_plain() >= 0.5 {
            0.0
        } else {
            1.0
        };
        Self {
            gain: LinearSmoother::new(gain),
            wet: LinearSmoother::new(wet),
            non_finite_samples: 0,
        }
    }

    /// Set the gain target in dB. Out-of-range or non-finite values are
    /// sanitized against the protocol spec.
    #[inline]
    pub fn set_gain_db(&mut self, db: f64) {
        self.gain
            .set_target(db_to_gain(OUTPUT_GAIN.kind.sanitize(db)));
    }

    #[inline]
    pub fn set_bypass(&mut self, bypass: bool) {
        self.wet.set_target(if bypass { 0.0 } else { 1.0 });
    }

    /// Jump straight to the given values (state restore before playback).
    pub fn snap(&mut self, gain_db: f64, bypass: bool) {
        self.gain
            .snap(db_to_gain(OUTPUT_GAIN.kind.sanitize(gain_db)));
        self.wet.snap(if bypass { 0.0 } else { 1.0 });
    }

    /// Number of non-finite input samples replaced by silence since
    /// creation. Diagnostic only.
    #[must_use]
    pub fn non_finite_samples(&self) -> u64 {
        self.non_finite_samples
    }

    #[inline]
    fn sanitize(&mut self, x: f32) -> f32 {
        if x.is_finite() {
            x
        } else {
            self.non_finite_samples += 1;
            0.0
        }
    }
}

impl StereoProcessor for GainStage {
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.gain.set_ramp(sample_rate, OUTPUT_GAIN.smoothing_ms);
        self.wet.set_ramp(sample_rate, GLOBAL_BYPASS.smoothing_ms);
    }

    fn reset(&mut self) {
        let (g, w) = (self.gain.target(), self.wet.target());
        self.gain.snap(g);
        self.wet.snap(w);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        debug_assert_eq!(left.len(), right.len());
        let steady = !self.gain.is_ramping() && !self.wet.is_ramping();
        if steady {
            // y = x * (1 + (g - 1) * wet), constant over the block.
            #[allow(clippy::cast_possible_truncation)]
            let k = (1.0 + (self.gain.current() - 1.0) * self.wet.current()) as f32;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                *l = self.sanitize(*l) * k;
                *r = self.sanitize(*r) * k;
            }
            return;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let g = self.gain.next_value();
            let w = self.wet.next_value();
            #[allow(clippy::cast_possible_truncation)]
            let k = (1.0 + (g - 1.0) * w) as f32;
            *l = self.sanitize(*l) * k;
            *r = self.sanitize(*r) * k;
        }
    }
}
