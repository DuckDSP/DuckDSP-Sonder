//! Loudness meter: ITU-R BS.1770-4, EBU R128, EBU Tech 3341 / 3342.
//!
//! The K-weighted signal is cut in 100 ms sub-blocks (an integer number
//! of samples at every supported rate). Momentary loudness is the last
//! 4 sub-blocks (400 ms), short-term the last 30 (3 s). Every sub-block
//! closes a 400 ms gating block (75 % overlap) and, after 3 s, a
//! short-term value: those feed the integrated loudness and the loudness
//! range through preallocated histograms.

use crate::energy_to_lufs;
use crate::histogram::Histogram;
use crate::kweight::KWeighting;

const ABSOLUTE_GATE_LUFS: f64 = -70.0;
const INTEGRATED_RELATIVE_LU: f64 = 10.0;
const RANGE_RELATIVE_LU: f64 = 20.0;
const MOMENTARY_SUBBLOCKS: usize = 4;
const SHORT_TERM_SUBBLOCKS: usize = 30;

#[derive(Debug, Clone)]
pub struct LoudnessMeter {
    sample_rate: f64,
    filter: KWeighting,
    /// Samples per 100 ms sub-block.
    subblock_len: usize,
    /// Running sum of `l² + r²` (K-weighted) in the current sub-block.
    acc: f64,
    acc_len: usize,
    /// Mean energies of the last 30 sub-blocks, ring buffer.
    subblocks: [f64; SHORT_TERM_SUBBLOCKS],
    next: usize,
    /// Sub-blocks completed since the last window reset.
    filled: usize,
    momentary: f64,
    short_term: f64,
    max_momentary: f64,
    max_short_term: f64,
    gating: Histogram,
    short_terms: Histogram,
    integrated: f64,
    range: f64,
}

impl LoudnessMeter {
    /// Allocates the two histograms (about 256 kB).
    #[must_use]
    pub fn new(sample_rate: f64) -> Self {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let subblock_len = ((sample_rate / 10.0).round() as usize).max(1);
        Self {
            sample_rate,
            filter: KWeighting::new(sample_rate),
            subblock_len,
            acc: 0.0,
            acc_len: 0,
            subblocks: [0.0; SHORT_TERM_SUBBLOCKS],
            next: 0,
            filled: 0,
            momentary: f64::NEG_INFINITY,
            short_term: f64::NEG_INFINITY,
            max_momentary: f64::NEG_INFINITY,
            max_short_term: f64::NEG_INFINITY,
            gating: Histogram::new(),
            short_terms: Histogram::new(),
            integrated: f64::NEG_INFINITY,
            range: 0.0,
        }
    }

    #[must_use]
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Feed a stereo block (any length; `left` and `right` the same
    /// length, the shorter one bounds the work). Real-time safe.
    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            let l = if l.is_finite() { f64::from(l) } else { 0.0 };
            let r = if r.is_finite() { f64::from(r) } else { 0.0 };
            let (l, r) = self.filter.process_sample(l, r);
            self.acc += l * l + r * r;
            self.acc_len += 1;
            if self.acc_len == self.subblock_len {
                self.close_subblock();
            }
        }
    }

    fn close_subblock(&mut self) {
        #[allow(clippy::cast_precision_loss)]
        let mean = self.acc / self.subblock_len as f64;
        self.acc = 0.0;
        self.acc_len = 0;
        self.subblocks[self.next] = mean;
        self.next = (self.next + 1) % SHORT_TERM_SUBBLOCKS;
        self.filled += 1;

        if self.filled >= MOMENTARY_SUBBLOCKS {
            let e = self.window_energy(MOMENTARY_SUBBLOCKS);
            self.momentary = energy_to_lufs(e);
            self.max_momentary = self.max_momentary.max(self.momentary);
            if self.momentary > ABSOLUTE_GATE_LUFS {
                self.gating.add(self.momentary, e);
                self.integrated = self.gating.gated_loudness(INTEGRATED_RELATIVE_LU);
            }
        }
        if self.filled >= SHORT_TERM_SUBBLOCKS {
            let e = self.window_energy(SHORT_TERM_SUBBLOCKS);
            self.short_term = energy_to_lufs(e);
            self.max_short_term = self.max_short_term.max(self.short_term);
            if self.short_term > ABSOLUTE_GATE_LUFS {
                self.short_terms.add(self.short_term, e);
                self.range = self.short_terms.range(RANGE_RELATIVE_LU);
            }
        }
    }

    /// Mean energy of the last `n` sub-blocks.
    fn window_energy(&self, n: usize) -> f64 {
        let sum: f64 = (1..=n)
            .map(|k| self.subblocks[(self.next + SHORT_TERM_SUBBLOCKS - k) % SHORT_TERM_SUBBLOCKS])
            .sum();
        #[allow(clippy::cast_precision_loss)]
        let mean = sum / n as f64;
        mean
    }

    /// Momentary loudness (400 ms), LUFS. `-inf` until 400 ms were fed.
    #[must_use]
    pub fn momentary_lufs(&self) -> f64 {
        self.momentary
    }

    /// Short-term loudness (3 s), LUFS. `-inf` until 3 s were fed.
    #[must_use]
    pub fn short_term_lufs(&self) -> f64 {
        self.short_term
    }

    /// Integrated (programme) loudness, LUFS. `-inf` while no gating
    /// block passed the absolute gate.
    #[must_use]
    pub fn integrated_lufs(&self) -> f64 {
        self.integrated
    }

    /// Loudness range, LU. 0 until 3 s above the absolute gate.
    #[must_use]
    pub fn loudness_range_lu(&self) -> f64 {
        self.range
    }

    #[must_use]
    pub fn max_momentary_lufs(&self) -> f64 {
        self.max_momentary
    }

    #[must_use]
    pub fn max_short_term_lufs(&self) -> f64 {
        self.max_short_term
    }

    /// Restart the sliding windows and the filters, keep the integrated
    /// loudness, the loudness range and the maxima: what the plugin does
    /// when the host stops or relocates (ADR 0004 §3.3). Real-time safe.
    pub fn reset_windows(&mut self) {
        self.filter.reset();
        self.acc = 0.0;
        self.acc_len = 0;
        self.subblocks = [0.0; SHORT_TERM_SUBBLOCKS];
        self.next = 0;
        self.filled = 0;
        self.momentary = f64::NEG_INFINITY;
        self.short_term = f64::NEG_INFINITY;
    }

    /// Start over: windows, integrated loudness, range and maxima (the
    /// user's reset button). Real-time safe, clears 256 kB.
    pub fn reset(&mut self) {
        self.reset_windows();
        self.gating.clear();
        self.short_terms.clear();
        self.integrated = f64::NEG_INFINITY;
        self.range = 0.0;
        self.max_momentary = f64::NEG_INFINITY;
        self.max_short_term = f64::NEG_INFINITY;
    }
}
