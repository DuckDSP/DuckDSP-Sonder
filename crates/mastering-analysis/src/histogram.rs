//! Fixed-size loudness histogram for gating without allocation.
//!
//! Blocks are binned by loudness, 0.01 LU per bin from -70 to +10 LUFS.
//! The last bin also takes every louder block, so a threshold above the
//! range still keeps it. Each bin keeps its block count and
//! the exact sum of their energies, so means over whole bins are exact;
//! only the bin that contains a gating threshold is approximated (the
//! whole bin is in or out by its centre), an error under 0.01 LU
//! (ADR 0004 §3.3).

use crate::energy_to_lufs;

const LOW: f64 = -70.0;
const STEP: f64 = 0.01;
pub(crate) const BINS: usize = 8_000;

#[derive(Debug, Clone)]
pub(crate) struct Histogram {
    count: Box<[u64]>,
    energy: Box<[f64]>,
    total_count: u64,
    total_energy: f64,
}

impl Histogram {
    pub(crate) fn new() -> Self {
        Self {
            count: vec![0; BINS].into_boxed_slice(),
            energy: vec![0.0; BINS].into_boxed_slice(),
            total_count: 0,
            total_energy: 0.0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.count.fill(0);
        self.energy.fill(0.0);
        self.total_count = 0;
        self.total_energy = 0.0;
    }

    /// Add a block above the absolute gate (`lufs > -70`).
    pub(crate) fn add(&mut self, lufs: f64, energy: f64) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = (((lufs - LOW) / STEP).floor().max(0.0) as usize).min(BINS - 1);
        self.count[i] += 1;
        self.energy[i] += energy;
        self.total_count += 1;
        self.total_energy += energy;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.total_count == 0
    }

    fn centre(i: usize) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let lo = LOW + i as f64 * STEP;
        lo + STEP / 2.0
    }

    /// First bin whose blocks are above `threshold` LUFS (by centre).
    /// Never past the last bin, which holds everything louder than the
    /// range.
    fn first_above(threshold: f64) -> usize {
        // centre(i) > threshold  <=>  i > (threshold - LOW) / STEP - 0.5
        let x = (threshold - LOW) / STEP - 0.5;
        if x < 0.0 {
            return 0;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = (x.floor() as usize).saturating_add(1);
        i.min(BINS - 1)
    }

    /// Mean energy of all blocks, or `None` if empty.
    pub(crate) fn mean_energy(&self) -> Option<f64> {
        #[allow(clippy::cast_precision_loss)]
        (!self.is_empty()).then(|| self.total_energy / self.total_count as f64)
    }

    /// BS.1770-4 integrated loudness: relative gate 10 LU under the mean
    /// of the absolute-gated blocks.
    pub(crate) fn gated_loudness(&self, relative_lu: f64) -> f64 {
        let Some(mean) = self.mean_energy() else {
            return f64::NEG_INFINITY;
        };
        let threshold = energy_to_lufs(mean) - relative_lu;
        let from = Self::first_above(threshold);
        let (n, e) = (from..BINS).fold((0u64, 0.0), |(n, e), i| {
            (n + self.count[i], e + self.energy[i])
        });
        if n == 0 {
            return f64::NEG_INFINITY;
        }
        #[allow(clippy::cast_precision_loss)]
        energy_to_lufs(e / n as f64)
    }

    /// EBU Tech 3342 loudness range: relative gate `relative_lu` under the
    /// mean, then the spread between the 10th and 95th percentiles of the
    /// remaining short-term values.
    pub(crate) fn range(&self, relative_lu: f64) -> f64 {
        let Some(mean) = self.mean_energy() else {
            return 0.0;
        };
        let from = Self::first_above(energy_to_lufs(mean) - relative_lu);
        let n: u64 = self.count[from..].iter().sum();
        if n == 0 {
            return 0.0;
        }
        let percentile = |q: f64| {
            // Same rank rule as the EBU reference code: round(q·(n-1)).
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let rank = (q * (n - 1) as f64).round() as u64;
            let mut seen = 0u64;
            for i in from..BINS {
                seen += self.count[i];
                if seen > rank {
                    return Self::centre(i);
                }
            }
            Self::centre(BINS - 1)
        };
        percentile(0.95) - percentile(0.10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lufs_to_energy;

    #[test]
    fn exact_mean_over_whole_bins() {
        let mut h = Histogram::new();
        for l in [-23.0, -23.0, -20.0] {
            h.add(l, lufs_to_energy(l));
        }
        let want = energy_to_lufs((2.0 * lufs_to_energy(-23.0) + lufs_to_energy(-20.0)) / 3.0);
        assert!((h.gated_loudness(10.0) - want).abs() < 1e-12);
        // A block 15 LU under is gated out by the relative gate.
        h.add(-40.0, lufs_to_energy(-40.0));
        assert!((h.gated_loudness(10.0) - want).abs() < 1e-12);
    }

    #[test]
    fn empty_and_extremes() {
        let mut h = Histogram::new();
        assert_eq!(h.gated_loudness(10.0), f64::NEG_INFINITY);
        assert_eq!(h.range(20.0), 0.0);
        h.add(25.0, lufs_to_energy(25.0));
        assert!((h.gated_loudness(10.0) - 25.0).abs() < 1e-9);
        h.clear();
        assert!(h.is_empty());
    }
}
