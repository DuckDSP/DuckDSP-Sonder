//! Objective observations on an analysis (ADR 0005 É7, §5 point 5).
//!
//! Each one is a fixed threshold on one measured figure, with where the
//! threshold comes from. They point at things to look at; they never
//! compute a setting, and a threshold crossed is not by itself a defect
//! (a club master can be meant to be loud and narrow in the lows).

use mastering_analysis::full::AnalysisReport;
use serde::Serialize;

/// How much attention an observation asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// A delivery or playback problem is likely.
    Warning,
    /// Worth knowing; often intended.
    Note,
}

/// One threshold crossed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Observation {
    /// Stable identifier (`true_peak_over`, `clipping`, …).
    pub id: &'static str,
    pub severity: Severity,
    pub measured: f64,
    pub threshold: f64,
    pub unit: &'static str,
    /// Where the threshold comes from.
    pub source: &'static str,
    pub message: String,
}

/// True peak above which streaming delivery is at risk.
pub const TRUE_PEAK_MAX_DBTP: f64 = -1.0;
/// Low-band correlation below which the low end loses in mono.
pub const LOW_CORRELATION_MIN: f64 = 0.5;
pub const MONO_LOSS_MAX_LU: f64 = 3.0;
pub const LRA_MIN_LU: f64 = 3.0;
/// Spectral slope interval, dB/oct relative to pink noise (0): wide on
/// purpose, only clear tilts fall outside.
pub const SLOPE_RANGE: (f64, f64) = (-4.5, 1.5);
/// Distance from the loudness target that is reported.
pub const TARGET_TOLERANCE_LU: f64 = 1.0;

/// The observations for `r`, in a fixed order. `target_lufs` adds the
/// distance to a chosen integrated loudness.
#[must_use]
pub fn observe(r: &AnalysisReport, target_lufs: Option<f64>) -> Vec<Observation> {
    let mut out = Vec::new();
    let l = &r.levels;
    if let Some(tp) = l.max_true_peak_dbtp
        && tp > TRUE_PEAK_MAX_DBTP
    {
        out.push(Observation {
            id: "true_peak_over",
            severity: Severity::Warning,
            measured: tp,
            threshold: TRUE_PEAK_MAX_DBTP,
            unit: "dBTP",
            source: "AES TD1008 / EBU R128 s1: at most -1 dBTP for lossy streaming delivery",
            message: format!(
                "true peak {tp:.2} dBTP is above {TRUE_PEAK_MAX_DBTP} dBTP: lossy encoding may clip"
            ),
        });
    }
    if l.clipped_samples > 0 {
        #[allow(clippy::cast_precision_loss)]
        let n = l.clipped_samples as f64;
        out.push(Observation {
            id: "clipping",
            severity: Severity::Warning,
            measured: n,
            threshold: 0.0,
            unit: "samples",
            source: "samples at or beyond full scale (|x| >= 1)",
            message: format!("{n} sample(s) at full scale: the file is probably clipped"),
        });
    }
    if let Some(c) = r
        .stereo
        .band_correlation
        .iter()
        .find(|b| b.name == "low")
        .and_then(|b| b.correlation)
        && c < LOW_CORRELATION_MIN
    {
        out.push(Observation {
            id: "low_correlation",
            severity: Severity::Warning,
            measured: c,
            threshold: LOW_CORRELATION_MIN,
            unit: "",
            source: "mastering practice: lows (< 250 Hz) kept near mono for mono playback and vinyl",
            message: format!(
                "correlation below 250 Hz is {c:.2} (< {LOW_CORRELATION_MIN}): the low end thins out in mono"
            ),
        });
    }
    if let Some(m) = r.stereo.mono_loss_lu
        && m > MONO_LOSS_MAX_LU
    {
        out.push(Observation {
            id: "mono_loss",
            severity: Severity::Warning,
            measured: m,
            threshold: MONO_LOSS_MAX_LU,
            unit: "LU",
            source: "unrelated channels lose 3 LU in mono; more means opposite-phase content",
            message: format!("the mono sum is {m:.1} LU quieter: some content cancels in mono"),
        });
    }
    if l.integrated_lufs.is_some() && l.loudness_range_lu < LRA_MIN_LU {
        out.push(Observation {
            id: "low_loudness_range",
            severity: Severity::Note,
            measured: l.loudness_range_lu,
            threshold: LRA_MIN_LU,
            unit: "LU",
            source: "EBU Tech 3342 loudness range; below 3 LU is heavily levelled",
            message: format!(
                "loudness range {:.1} LU: very little macro-dynamics left",
                l.loudness_range_lu
            ),
        });
    }
    if let Some(s) = r.spectrum.slope_db_per_oct
        && !(SLOPE_RANGE.0..=SLOPE_RANGE.1).contains(&s)
    {
        let (threshold, how) = if s < SLOPE_RANGE.0 {
            (SLOPE_RANGE.0, "dark (falls faster than pink noise)")
        } else {
            (SLOPE_RANGE.1, "bright (rises above pink noise)")
        };
        out.push(Observation {
            id: "spectral_slope",
            severity: Severity::Note,
            measured: s,
            threshold,
            unit: "dB/oct",
            source: "slope 50 Hz-10 kHz relative to pink noise (0); wide interval, genre dependent",
            message: format!("spectral slope {s:+.1} dB/oct: the balance is clearly {how}"),
        });
    }
    if let (Some(t), Some(i)) = (target_lufs, l.integrated_lufs)
        && (i - t).abs() > TARGET_TOLERANCE_LU
    {
        out.push(Observation {
            id: "loudness_vs_target",
            severity: Severity::Note,
            measured: i,
            threshold: t,
            unit: "LUFS",
            source: "the target chosen for this request",
            message: format!(
                "integrated loudness {i:.1} LUFS is {:+.1} LU from the {t:.1} LUFS target",
                i - t
            ),
        });
    }
    out
}
