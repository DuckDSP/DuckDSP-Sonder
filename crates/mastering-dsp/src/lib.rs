//! Framework-independent DSP for the mastering chain.
//!
//! Rules for everything in this crate:
//! - `process` never allocates, locks, blocks or does I/O; buffers are
//!   sized in `prepare`.
//! - Output is a pure function of (state, parameters, input), sample by
//!   sample, so it does not depend on host block size. The plugin
//!   adapter and the offline renderer drive the same code.
//! - Non-finite input never propagates to the output.

use det::Det;

pub mod biquad;
pub mod compressor;
pub mod correlation;
pub mod crossover;
pub mod denormal;
pub mod det;
pub mod dither;
pub mod dynamic_eq;
pub mod eq;
pub mod exciter;
pub mod gain;
pub mod halfband;
pub mod imager;
pub mod limiter;
pub mod multiband;
pub mod resample;
pub mod smoother;
pub mod true_peak;
mod true_peak_x8;

pub use compressor::Compressor;
pub use correlation::CorrelationMeter;
pub use dynamic_eq::{DynamicEq, dyn_eq_band_response_db};
pub use eq::{ParametricEq, eq_channel_magnitude_db, eq_magnitude_db};
pub use exciter::Exciter;
pub use gain::GainStage;
pub use imager::StereoImager;
pub use limiter::TruePeakLimiter;
pub use multiband::MultibandDynamics;
pub use true_peak::TruePeakDetector;

/// A stereo processing module.
pub trait StereoProcessor: Send {
    /// Called off the audio thread when sample rate or maximum block
    /// size changes. May allocate.
    fn prepare(&mut self, sample_rate: f64, max_block_size: usize);

    /// Clear internal signal state (filters, envelopes) without
    /// touching parameters. Real-time safe.
    fn reset(&mut self);

    /// Latency introduced by this module, in samples.
    fn latency_samples(&self) -> u32 {
        0
    }

    /// Process `left` and `right` in place. Both slices have the same
    /// length, which may exceed the `max_block_size` given to `prepare`
    /// only if the module documents support for it.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
}

/// Convert decibels to linear amplitude.
#[inline]
#[must_use]
pub fn db_to_gain(db: f64) -> f64 {
    10f64.dpowf(db / 20.0)
}

/// Convert linear amplitude to decibels. Returns `-inf` for 0.
#[inline]
#[must_use]
pub fn gain_to_db(gain: f64) -> f64 {
    20.0 * gain.dlog10()
}
