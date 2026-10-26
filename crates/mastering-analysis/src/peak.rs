//! Peak and level meter: sample peak, true peak, clipped samples, RMS.

use mastering_dsp::TruePeakDetector;
use mastering_protocol::TpOversampling;

/// A sample at or above full scale counts as clipped: it was clipped, or
/// will be by any fixed-point conversion.
const CLIP_LEVEL: f32 = 1.0;

#[derive(Debug, Clone)]
pub struct PeakMeter {
    detectors: [TruePeakDetector; 2],
    sample_peak: [f32; 2],
    true_peak: [f32; 2],
    clipped: u64,
    sum_sq: [f64; 2],
    frames: u64,
}

impl Default for PeakMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl PeakMeter {
    /// True peak with the BS.1770-4 annex 2 interpolator (4x).
    #[must_use]
    pub fn new() -> Self {
        Self {
            detectors: [
                TruePeakDetector::new(TpOversampling::X4),
                TruePeakDetector::new(TpOversampling::X4),
            ],
            sample_peak: [0.0; 2],
            true_peak: [0.0; 2],
            clipped: 0,
            sum_sq: [0.0; 2],
            frames: 0,
        }
    }

    /// Feed a stereo block. Real-time safe. Non-finite samples count as
    /// silence.
    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            for (ch, x) in [l, r].into_iter().enumerate() {
                let x = if x.is_finite() { x } else { 0.0 };
                let a = x.abs();
                self.sample_peak[ch] = self.sample_peak[ch].max(a);
                if a >= CLIP_LEVEL {
                    self.clipped += 1;
                }
                let tp = self.detectors[ch].process_sample(x);
                // A true peak is never below the sample peak.
                self.true_peak[ch] = self.true_peak[ch].max(tp).max(a);
                self.sum_sq[ch] += f64::from(x) * f64::from(x);
            }
            self.frames += 1;
        }
    }

    /// Largest absolute sample per channel, linear.
    #[must_use]
    pub fn sample_peak(&self) -> [f32; 2] {
        self.sample_peak
    }

    /// Largest interpolated peak per channel, linear.
    #[must_use]
    pub fn true_peak(&self) -> [f32; 2] {
        self.true_peak
    }

    /// Samples (both channels) at or above full scale.
    #[must_use]
    pub fn clipped_samples(&self) -> u64 {
        self.clipped
    }

    /// RMS per channel, linear (0 before any sample).
    #[must_use]
    pub fn rms(&self) -> [f64; 2] {
        if self.frames == 0 {
            return [0.0; 2];
        }
        #[allow(clippy::cast_precision_loss)]
        let n = self.frames as f64;
        self.sum_sq.map(|s| (s / n).sqrt())
    }

    /// RMS of both channels together, linear.
    #[must_use]
    pub fn rms_stereo(&self) -> f64 {
        if self.frames == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let n = 2.0 * self.frames as f64;
        ((self.sum_sq[0] + self.sum_sq[1]) / n).sqrt()
    }

    /// Clear peaks, counts and filter history. Real-time safe.
    pub fn reset(&mut self) {
        for d in &mut self.detectors {
            d.reset();
        }
        self.sample_peak = [0.0; 2];
        self.true_peak = [0.0; 2];
        self.clipped = 0;
        self.sum_sq = [0.0; 2];
        self.frames = 0;
    }
}
