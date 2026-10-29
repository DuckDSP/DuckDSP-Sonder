//! Objective observations on an analysis (ADR 0005 É7, §5 point 5).
//!
//! Each one is a fixed threshold on one measured figure, with where the
//! threshold comes from. They point at things to look at; they never
//! compute a setting, and a threshold crossed is not by itself a defect
//! (a club master can be meant to be loud and narrow in the lows).

use mastering_analysis::ReferenceComparison;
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
/// Sibilance region and its neighbour below, Hz.
pub const SIBILANCE_HZ: (f64, f64) = (5_000.0, 9_000.0);
pub const PRESENCE_HZ: (f64, f64) = (2_000.0, 4_500.0);
/// Excess of the sibilance region over the presence region, dB, in band
/// powers (pink noise reads 0).
pub const SIBILANCE_MAX_DB: f64 = 2.0;
/// Rise of a band's loud moments above its usual share of the spectrum
/// (relative 95th percentile minus median, 0.4 s blocks) that is
/// reported, dB. Steady noise reads 1-3 dB.
pub const BAND_PEAK_DB: f64 = 6.0;
/// Below this many seconds, measurements depend on the passage.
pub const SHORT_WINDOW_S: f64 = 20.0;
/// Matched band difference to a reference that is reported, dB.
pub const REFERENCE_BAND_DB: f64 = 3.0;
/// Spread between references above which a band is not reported: they
/// disagree there.
pub const REFERENCE_SPREAD_DB: f64 = 4.0;
/// Differences of crest factor or PLR to a reference that are reported.
pub const REFERENCE_DYNAMICS_DB: f64 = 3.0;
/// Difference of low-band correlation to a reference that is reported.
pub const REFERENCE_LOW_CORRELATION: f64 = 0.2;

/// Mean band power over `[lo, hi]`, dB.
fn region_db(r: &AnalysisReport, (lo, hi): (f64, f64)) -> Option<f64> {
    let v: Vec<f64> = r
        .spectrum
        .freqs_hz
        .iter()
        .zip(&r.spectrum.level_db)
        .filter(|(f, _)| (lo..=hi).contains(*f))
        .filter_map(|(_, l)| *l)
        .collect();
    #[allow(clippy::cast_precision_loss)]
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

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
                "correlation below 250 Hz is {c:.2} (< {LOW_CORRELATION_MIN}): the low end thins out in mono (the imager's mono bass is the tool to look at)"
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
            message: format!(
                "the mono sum is {m:.1} LU quieter: some content cancels in mono (check the imager's width)"
            ),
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
    if let (Some(s), Some(p)) = (region_db(r, SIBILANCE_HZ), region_db(r, PRESENCE_HZ))
        && s - p > SIBILANCE_MAX_DB
    {
        out.push(Observation {
            id: "sibilance",
            severity: Severity::Note,
            measured: s - p,
            threshold: SIBILANCE_MAX_DB,
            unit: "dB",
            source: "5-9 kHz over 2-4.5 kHz in band powers (pink noise reads 0); a lasting excess, not single esses",
            message: format!(
                "5-9 kHz sits {:.1} dB above 2-4.5 kHz: possible sibilance or harshness (a dynamic EQ band acts only when it is there)",
                s - p
            ),
        });
    }
    for b in &r.band_dynamics {
        if let Some(peak) = b.relative_peak_db
            && peak > BAND_PEAK_DB
        {
            let tool = if b.to_hz <= 250.0 {
                "multiband compressor on the low band, or a dynamic EQ band"
            } else {
                "dynamic EQ band (or multiband) acting only in those moments"
            };
            out.push(Observation {
                id: "band_moves",
                severity: Severity::Note,
                measured: peak,
                threshold: BAND_PEAK_DB,
                unit: "dB",
                source: "band level relative to the rest of the spectrum over 0.4 s blocks: 95th percentile minus median (steady noise reads 1-3 dB); a heuristic, listen before acting",
                message: format!(
                    "{} ({:.0}-{:.0} Hz) jumps {peak:.1} dB above its usual share in its loud moments: if it sounds like a problem there, a {tool} treats it without changing the rest of the time",
                    b.name, b.from_hz, b.to_hz
                ),
            });
        }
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

/// Observations on a comparison with references (phase 4 É11): where the
/// source differs clearly from references that agree. A difference is a
/// fact about two pieces of music, not a fault: the reference is not a
/// target.
#[must_use]
pub fn observe_reference(c: &ReferenceComparison) -> Vec<Observation> {
    const SOURCE: &str =
        "difference to the reference(s) at equal loudness; a reference is not a target";
    let mut out = Vec::new();
    for b in &c.bands {
        if let (Some(m), Some(sp)) = (b.delta.mean, b.delta.spread)
            && m.abs() > REFERENCE_BAND_DB
            && sp <= REFERENCE_SPREAD_DB
        {
            let more = if m > 0.0 { "less" } else { "more" };
            out.push(Observation {
                id: "reference_band",
                severity: Severity::Note,
                measured: m,
                threshold: REFERENCE_BAND_DB,
                unit: "dB",
                source: SOURCE,
                message: format!(
                    "the source has {:.1} dB {more} {} than the reference(s) at equal loudness",
                    m.abs(),
                    b.name
                ),
            });
        }
    }
    for (id, v, what) in [
        ("reference_crest", c.levels.crest_factor_db, "crest factor"),
        ("reference_plr", c.levels.plr_db, "PLR"),
    ] {
        if let Some(d) = v
            && d.abs() > REFERENCE_DYNAMICS_DB
        {
            let how = if d > 0.0 {
                "more compressed or limited than"
            } else {
                "more dynamic than"
            };
            out.push(Observation {
                id,
                severity: Severity::Note,
                measured: d,
                threshold: REFERENCE_DYNAMICS_DB,
                unit: "dB",
                source: SOURCE,
                message: format!(
                    "{what} differs by {d:+.1} dB: the source is {how} the reference(s)"
                ),
            });
        }
    }
    if let Some(d) = c
        .stereo
        .band_correlation
        .iter()
        .find(|b| b.name == "low")
        .and_then(|b| b.delta.mean)
        && d > REFERENCE_LOW_CORRELATION
    {
        out.push(Observation {
            id: "reference_low_correlation",
            severity: Severity::Note,
            measured: d,
            threshold: REFERENCE_LOW_CORRELATION,
            unit: "",
            source: SOURCE,
            message: format!(
                "the reference(s) have lows {d:.2} closer to mono (correlation below 250 Hz): see the imager's mono bass"
            ),
        });
    }
    out
}
