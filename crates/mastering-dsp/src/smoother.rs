//! Parameter smoothing.

/// Linear ramp to a target over a fixed time.
///
/// Advances exactly one step per sample, so the output depends only on
/// the sample index at which targets are set, never on block size.
#[derive(Debug, Clone)]
pub struct LinearSmoother {
    current: f64,
    target: f64,
    step: f64,
    remaining: u32,
    ramp_samples: u32,
}

impl LinearSmoother {
    #[must_use]
    pub fn new(initial: f64) -> Self {
        Self {
            current: initial,
            target: initial,
            step: 0.0,
            remaining: 0,
            ramp_samples: 0,
        }
    }

    /// Set the ramp duration. Called from `prepare`.
    pub fn set_ramp(&mut self, sample_rate: f64, ramp_ms: f64) {
        let n = (sample_rate * ramp_ms / 1000.0).round();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            self.ramp_samples = n.clamp(0.0, f64::from(u32::MAX)) as u32;
        }
    }

    /// Start a ramp to `target`. A target equal to the current target
    /// does not restart the ramp.
    #[inline]
    pub fn set_target(&mut self, target: f64) {
        if target == self.target {
            return;
        }
        self.target = target;
        if self.ramp_samples == 0 {
            self.current = target;
            self.remaining = 0;
        } else {
            self.remaining = self.ramp_samples;
            self.step = (target - self.current) / f64::from(self.ramp_samples);
        }
    }

    /// Jump to `value` immediately (state restore, reset).
    pub fn snap(&mut self, value: f64) {
        self.current = value;
        self.target = value;
        self.remaining = 0;
    }

    #[inline]
    #[must_use]
    pub fn is_ramping(&self) -> bool {
        self.remaining > 0
    }

    /// Samples left in the running ramp (0 when settled).
    #[inline]
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.remaining as usize
    }

    #[inline]
    #[must_use]
    pub fn current(&self) -> f64 {
        self.current
    }

    #[inline]
    #[must_use]
    pub fn target(&self) -> f64 {
        self.target
    }

    /// Advance one sample and return the new value.
    #[inline]
    pub fn next_value(&mut self) -> f64 {
        if self.remaining > 0 {
            self.remaining -= 1;
            // Land exactly on target to avoid accumulated rounding.
            self.current = if self.remaining == 0 {
                self.target
            } else {
                self.current + self.step
            };
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_target_exactly_after_ramp() {
        let mut s = LinearSmoother::new(0.0);
        s.set_ramp(48_000.0, 10.0);
        s.set_target(1.0);
        let mut last = 0.0;
        for i in 0..480 {
            let v = s.next_value();
            assert!(v >= last, "monotonic at {i}");
            last = v;
        }
        assert_eq!(s.current(), 1.0);
        assert!(!s.is_ramping());
    }

    #[test]
    fn zero_ramp_is_immediate() {
        let mut s = LinearSmoother::new(0.0);
        s.set_ramp(48_000.0, 0.0);
        s.set_target(2.0);
        assert_eq!(s.next_value(), 2.0);
    }

    #[test]
    fn retarget_mid_ramp_is_continuous() {
        let mut s = LinearSmoother::new(0.0);
        s.set_ramp(1000.0, 10.0); // 10 samples
        s.set_target(1.0);
        for _ in 0..5 {
            s.next_value();
        }
        let before = s.current();
        s.set_target(0.0);
        let after = s.next_value();
        assert!(
            (after - before).abs() <= 0.11,
            "no jump: {before} -> {after}"
        );
    }
}
