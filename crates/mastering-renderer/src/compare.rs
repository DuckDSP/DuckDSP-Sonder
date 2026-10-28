//! Sample-by-sample comparison of two renders (null test, ADR 0002 É8).

use crate::StereoAudio;

/// Linear gain to dBFS; 0 gives negative infinity.
#[must_use]
pub fn gain_to_db(gain: f64) -> f64 {
    20.0 * gain.log10()
}

/// Result of [`compare`]. Levels are linear; residual = `b - a`.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub frames_a: usize,
    pub frames_b: usize,
    /// Frames compared: the shorter of the two.
    pub compared: usize,
    /// Peak of the residual per channel.
    pub peak: [f64; 2],
    /// Frame and channel of the largest residual sample.
    pub peak_at: Option<(usize, usize)>,
    /// RMS of the residual over both channels.
    pub rms: f64,
    /// First frame whose residual exceeds the threshold, on either channel.
    pub first_above: Option<usize>,
    /// Last such frame.
    pub last_above: Option<usize>,
    /// Same length and every compared sample bit-identical.
    pub bit_exact: bool,
}

impl Comparison {
    /// Largest residual over both channels, in dBFS.
    #[must_use]
    pub fn peak_db(&self) -> f64 {
        gain_to_db(self.peak[0].max(self.peak[1]))
    }

    #[must_use]
    pub fn rms_db(&self) -> f64 {
        gain_to_db(self.rms)
    }
}

/// Compare `b` against `a` over their common length. `threshold` is the
/// linear residual above which a frame counts as divergent.
#[must_use]
pub fn compare(a: &StereoAudio, b: &StereoAudio, threshold: f64) -> Comparison {
    compare_from(a, b, threshold, 0)
}

/// [`compare`] that ignores the first `skip` frames: the residual,
/// `bit_exact` and `compared` cover frames `skip..` only; frame numbers
/// stay absolute. Used for a bounce whose start carries the host's
/// previous state (phase 2 report, automation test).
#[must_use]
pub fn compare_from(a: &StereoAudio, b: &StereoAudio, threshold: f64, skip: usize) -> Comparison {
    let common = a.frames().min(b.frames());
    let start = skip.min(common);
    let compared = common - start;
    let mut peak = [0.0f64; 2];
    let mut peak_at = None;
    let mut best = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut first_above = None;
    let mut last_above = None;
    let mut bit_exact = a.frames() == b.frames();
    for i in start..common {
        let pairs = [(a.left[i], b.left[i]), (a.right[i], b.right[i])];
        for (ch, (x, y)) in pairs.into_iter().enumerate() {
            bit_exact &= x.to_bits() == y.to_bits();
            let d = (f64::from(y) - f64::from(x)).abs();
            sum_sq += d * d;
            peak[ch] = peak[ch].max(d);
            if d > best {
                best = d;
                peak_at = Some((i, ch));
            }
            if d > threshold {
                first_above.get_or_insert(i);
                last_above = Some(i);
            }
        }
    }
    let rms = if compared == 0 {
        0.0
    } else {
        (sum_sq / (2 * compared) as f64).sqrt()
    };
    Comparison {
        frames_a: a.frames(),
        frames_b: b.frames(),
        compared,
        peak,
        peak_at,
        rms,
        first_above,
        last_above,
        bit_exact,
    }
}

/// Offset of `b` relative to `a`, in frames, within `±max_lag`: the lag
/// that best lines up `window` frames of the left channel, starting at
/// the first frame of `a` above -60 dBFS. Positive: `b` is late. `None`
/// when `a` is silent or too short.
#[must_use]
pub fn best_lag(a: &StereoAudio, b: &StereoAudio, max_lag: usize, window: usize) -> Option<i64> {
    let start = a.left.iter().position(|s| s.abs() > 1e-3)?;
    let max_lag = i64::try_from(max_lag).ok()?;
    let mut best: Option<(f64, i64)> = None;
    for lag in -max_lag..=max_lag {
        let mut err = 0.0f64;
        let mut n = 0usize;
        for i in start..(start + window).min(a.left.len()) {
            let j = i as i64 + lag;
            let Some(y) = usize::try_from(j).ok().and_then(|j| b.left.get(j)) else {
                continue;
            };
            let d = f64::from(*y) - f64::from(a.left[i]);
            err += d * d;
            n += 1;
        }
        if n < window / 2 {
            continue;
        }
        let err = err / n as f64;
        if best.is_none_or(|(e, _)| err < e) {
            best = Some((err, lag));
        }
    }
    best.map(|(_, lag)| lag)
}
