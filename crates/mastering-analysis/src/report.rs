//! Whole-file measurement report (cahier §10 phase 2, « rapport de
//! mesures »), built with the same streaming meters as the plugin.

use crate::{LoudnessMeter, PeakMeter, amp_to_db};

/// Short-term loudness over time, one point per second once 3 s are in.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SeriesPoint {
    /// End of the 3 s window, in seconds from the start.
    pub time_s: f64,
    /// `None` for digital silence (-inf).
    pub short_term_lufs: Option<f64>,
}

/// Measurements of a stereo signal. Levels in dB are `None` for
/// digital silence (-inf), so the JSON stays valid.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Report {
    /// 1 for a mono signal measured as such (BS.1770: one channel), 2
    /// otherwise.
    pub channels: u16,
    pub sample_rate: f64,
    pub frames: u64,
    pub duration_s: f64,
    /// BS.1770-4 / EBU R128.
    pub integrated_lufs: Option<f64>,
    /// EBU Tech 3342.
    pub loudness_range_lu: f64,
    pub max_momentary_lufs: Option<f64>,
    pub max_short_term_lufs: Option<f64>,
    /// BS.1770-4 annex 2 (4x), per channel then the larger. A mono
    /// report gives the same value for both entries.
    pub true_peak_dbtp: [Option<f64>; 2],
    pub max_true_peak_dbtp: Option<f64>,
    pub sample_peak_dbfs: [Option<f64>; 2],
    pub max_sample_peak_dbfs: Option<f64>,
    /// RMS of both channels together (sine at 0 dBFS = -3.01 dBFS).
    pub rms_dbfs: Option<f64>,
    /// Sample peak over RMS, dB.
    pub crest_factor_db: Option<f64>,
    /// Peak to loudness ratio: max true peak minus integrated loudness.
    pub plr_db: Option<f64>,
    /// Samples (all channels) at or above full scale.
    pub clipped_samples: u64,
    pub short_term_series: Vec<SeriesPoint>,
}

fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}

/// Measure a stereo signal. `left` and `right` must have the same length
/// (the shorter one bounds the measurement). Blocks of 100 ms, so the
/// result is exactly what the plugin's meters read after the same audio.
#[must_use]
pub fn measure(left: &[f32], right: &[f32], sample_rate: f64) -> Report {
    measure_with(left, right, false, sample_rate)
}

/// Measure a mono signal as BS.1770 does: one channel, weight 1. A mono
/// signal played on a stereo bus (the same samples left and right) reads
/// 3 LU louder: measure that with [`measure`]`(x, x, …)`.
#[must_use]
pub fn measure_mono(signal: &[f32], sample_rate: f64) -> Report {
    measure_with(signal, signal, true, sample_rate)
}

fn measure_with(left: &[f32], right: &[f32], mono: bool, sample_rate: f64) -> Report {
    let n = left.len().min(right.len());
    let mut loud = LoudnessMeter::new(sample_rate);
    let mut peak = PeakMeter::new();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let block = ((sample_rate / 10.0).round() as usize).max(1);
    // Mono: the loudness meter sees the signal and a silent channel, so
    // the channel sum holds it once.
    let silence = if mono { vec![0.0; block] } else { Vec::new() };
    let mut series = Vec::new();
    let mut blocks = 0usize;
    let mut pos = 0;
    while pos < n {
        let end = (pos + block).min(n);
        let r = if mono {
            &silence[..end - pos]
        } else {
            &right[pos..end]
        };
        loud.process(&left[pos..end], r);
        peak.process(&left[pos..end], &right[pos..end]);
        pos = end;
        if end.is_multiple_of(block) {
            blocks += 1;
            if blocks.is_multiple_of(10) && blocks >= 30 {
                #[allow(clippy::cast_precision_loss)]
                let time_s = (blocks / 10) as f64;
                series.push(SeriesPoint {
                    time_s,
                    short_term_lufs: finite(loud.short_term_lufs()),
                });
            }
        }
    }

    let tp = peak.true_peak().map(|p| finite(amp_to_db(f64::from(p))));
    let sp = peak.sample_peak().map(|p| finite(amp_to_db(f64::from(p))));
    let max = |a: [Option<f64>; 2]| match a {
        [Some(x), Some(y)] => Some(x.max(y)),
        [x, None] | [None, x] => x,
    };
    let integrated = finite(loud.integrated_lufs());
    let rms = finite(amp_to_db(peak.rms_stereo()));
    let max_sp = max(sp);
    let max_tp = max(tp);
    // Mono went through the peak meter on both sides: count it once.
    let clipped = if mono {
        peak.clipped_samples() / 2
    } else {
        peak.clipped_samples()
    };
    #[allow(clippy::cast_precision_loss)]
    Report {
        channels: if mono { 1 } else { 2 },
        sample_rate,
        frames: n as u64,
        duration_s: n as f64 / sample_rate,
        integrated_lufs: integrated,
        loudness_range_lu: loud.loudness_range_lu(),
        max_momentary_lufs: finite(loud.max_momentary_lufs()),
        max_short_term_lufs: finite(loud.max_short_term_lufs()),
        true_peak_dbtp: tp,
        max_true_peak_dbtp: max_tp,
        sample_peak_dbfs: sp,
        max_sample_peak_dbfs: max_sp,
        rms_dbfs: rms,
        crest_factor_db: max_sp.zip(rms).map(|(p, r)| p - r),
        plr_db: max_tp.zip(integrated).map(|(p, i)| p - i),
        clipped_samples: clipped,
        short_term_series: series,
    }
}
