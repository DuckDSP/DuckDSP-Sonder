//! Whole-file analysis for the agent (ADR 0005 É3, cahier §5.1): the
//! measurement [`Report`] plus spectral balance, stereo image and the
//! evolution over time. Offline only: it allocates and reads the whole
//! signal, never runs in the audio thread.
//!
//! Spectral levels are **band powers** in dBFS (mean square of the signal
//! in the band, a sine of amplitude `A` reads `20·log10(A) − 3.01`): over
//! constant-ratio bands, pink noise is flat and white noise rises
//! 3 dB/octave. That is the balance a mastering engineer reads, and
//! [`Spectrum::slope_db_per_oct`] is 0 for pink noise.
//!
//! The spectrum is a Welch average: Hann windows of about 0.68 s (32 768
//! points at 48 kHz, scaled with the rate), half overlap, the powers of
//! both channels averaged ((|L|² + |R|²) / 2, as in the editor's
//! analyzer). The cross spectrum of the same frames gives the correlation
//! per band, so no filter shapes it.

use realfft::RealFftPlanner;

use crate::peaks::{Peaks, peaks};
use crate::report::{Report, measure};

/// Version of [`AnalysisReport`]'s format. Bump on any change.
pub const ANALYSIS_VERSION: u32 = 3;
/// Lowest spectrum band centre.
const MIN_FREQ: f64 = 20.0;
/// Highest spectrum band centre (or 0.45 fs, below).
const MAX_FREQ: f64 = 20_000.0;
/// Band width and spacing: 1/6 octave.
const BANDS_PER_OCTAVE: f64 = 6.0;
/// Range of the spectral slope fit.
const SLOPE_FROM_HZ: f64 = 50.0;
const SLOPE_TO_HZ: f64 = 10_000.0;
/// Length of a section.
pub const SECTION_S: f64 = 3.0;

/// Fixed frequency bands of [`AnalysisReport::bands`], edges in Hz.
pub const BANDS: [(&str, f64, f64); 5] = [
    ("sub", 20.0, 60.0),
    ("low", 60.0, 250.0),
    ("low_mid", 250.0, 2_000.0),
    ("high_mid", 2_000.0, 6_000.0),
    ("high", 6_000.0, 20_000.0),
];
/// Block length and hop of [`AnalysisReport::band_dynamics`].
pub const DYNAMICS_BLOCK_S: f64 = 0.4;
const DYNAMICS_HOP_S: f64 = 0.2;
/// Blocks quieter than this (whole spectrum, mean square in dBFS) are
/// left out of [`AnalysisReport::band_dynamics`]: silence is not dynamics.
const DYNAMICS_GATE_DB: f64 = -70.0;
/// Lower and upper percentiles of the band dynamics.
const DYNAMICS_LOW_PCT: f64 = 0.10;
const DYNAMICS_HIGH_PCT: f64 = 0.95;

/// How one band of [`BANDS`] moves over time, from levels over 0.4 s
/// blocks (0.2 s hop).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BandDynamics {
    pub name: &'static str,
    pub from_hz: f64,
    pub to_hz: f64,
    /// 95th minus 10th percentile of the band's level, dB: how much it
    /// moves, with the music.
    pub range_db: Option<f64>,
    /// Same of the band's level relative to the rest of the spectrum in
    /// each block, dB: how much it moves on its own (a band that jumps out in
    /// some passages). Steady material gives a few dB.
    pub relative_range_db: Option<f64>,
    /// 95th percentile of the relative level minus its median, dB: how
    /// far the loud moments of the band rise above its usual share.
    pub relative_peak_db: Option<f64>,
}

/// Bands of [`StereoStats::band_correlation`], edges in Hz.
pub const CORRELATION_BANDS: [(&str, f64, f64); 3] = [
    ("low", 20.0, 250.0),
    ("mid", 250.0, 4_000.0),
    ("high", 4_000.0, 20_000.0),
];

/// Average spectrum over 1/6-octave bands.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Spectrum {
    /// Band centres, Hz: 20 Hz · 2^(k/6), up to 20 kHz or 0.45 fs.
    pub freqs_hz: Vec<f64>,
    /// Band power, dBFS; `None` for silence in the band.
    pub level_db: Vec<Option<f64>>,
    /// Least-squares slope of `level_db` against octaves, 50 Hz–10 kHz:
    /// 0 for pink noise, +3 for white noise. `None` with fewer than two
    /// bands above silence.
    pub slope_db_per_oct: Option<f64>,
}

/// Energy in one of [`BANDS`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BandEnergy {
    pub name: &'static str,
    pub from_hz: f64,
    /// Upper edge, clipped to the Nyquist frequency.
    pub to_hz: f64,
    /// Band power, dBFS.
    pub level_db: Option<f64>,
    /// Share of the power between 20 Hz and 20 kHz, dB (0 = all of it).
    pub share_db: Option<f64>,
}

/// Correlation in one of [`CORRELATION_BANDS`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BandCorrelation {
    pub name: &'static str,
    pub from_hz: f64,
    pub to_hz: f64,
    /// −1…1; `None` when a channel is silent in the band.
    pub correlation: Option<f64>,
}

/// Stereo image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct StereoStats {
    /// Pearson correlation of L and R over the whole file (no mean
    /// removal, as a correlation meter): 1 mono, 0 unrelated, −1 opposite
    /// phase. `None` when a channel is silent.
    pub correlation: Option<f64>,
    pub band_correlation: Vec<BandCorrelation>,
    /// RMS of M = (L + R) / 2 and S = (L − R) / 2, dBFS.
    pub mid_rms_dbfs: Option<f64>,
    pub side_rms_dbfs: Option<f64>,
    /// S over M, dB: −inf (`None`) for mono, 0 for unrelated channels of
    /// equal level.
    pub side_to_mid_db: Option<f64>,
    /// Integrated loudness lost when the file plays in mono (M on both
    /// channels), LU: 0 for mono content, about 3 for unrelated channels.
    /// `None` when either loudness is below the gate (silence, or a mono
    /// sum that cancels).
    pub mono_loss_lu: Option<f64>,
}

/// One section of [`SECTION_S`] seconds.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Section {
    pub start_s: f64,
    /// Short-term loudness of the section (3 s window, ungated).
    pub loudness_lufs: Option<f64>,
    pub sample_peak_dbfs: Option<f64>,
    pub rms_dbfs: Option<f64>,
    pub correlation: Option<f64>,
}

/// Everything [`analyze`] measures.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AnalysisReport {
    /// [`ANALYSIS_VERSION`].
    pub version: u32,
    /// The measurement report, as `measure` gives it.
    pub levels: Report,
    pub spectrum: Spectrum,
    pub bands: Vec<BandEnergy>,
    pub stereo: StereoStats,
    /// Consecutive sections; a last partial section is left out.
    pub sections: Vec<Section>,
    /// How each of [`BANDS`] moves over time (dynamic EQ, multiband).
    pub band_dynamics: Vec<BandDynamics>,
    /// Estimated tempo, from the onset envelope.
    pub tempo: Option<Tempo>,
    /// Peaks per band and the loudest true peaks with their dominant
    /// band (version 3).
    pub peaks: Peaks,
}

/// A tempo estimate. Like any estimate it can land on half or double
/// the felt tempo; `confidence` is low on music without a clear pulse.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Tempo {
    /// Beats per minute, 70 to 180.
    pub bpm: f64,
    /// Normalized autocorrelation of the onset envelope at that period,
    /// 0 to 1: above about 0.3 the pulse is clear.
    pub confidence: f64,
}

fn db10(power: f64) -> Option<f64> {
    (power > 0.0).then(|| 10.0 * power.log10())
}

fn correlation(lr: f64, ll: f64, rr: f64) -> Option<f64> {
    (ll > 0.0 && rr > 0.0).then(|| (lr / (ll * rr).sqrt()).clamp(-1.0, 1.0))
}

/// FFT size for the average spectrum: 32 768 at 48 kHz, scaled with the
/// rate (same resolution, about 1.5 Hz), a power of two.
#[must_use]
pub fn fft_size(sample_rate: f64) -> usize {
    let target = 32_768.0 * sample_rate / 48_000.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let exp = target.max(1024.0).log2().round() as u32;
    1usize << exp
}

/// One-sided power and cross spectra, averaged over frames, normalized
/// so that the sum over all bins is the mean square of the signal.
struct WelchSpectra {
    bin_hz: f64,
    /// (|L|² + |R|²) / 2 per bin.
    power: Vec<f64>,
    left: Vec<f64>,
    right: Vec<f64>,
    /// Re(L·conj(R)) per bin.
    cross: Vec<f64>,
}

fn welch(left: &[f32], right: &[f32], sample_rate: f64) -> WelchSpectra {
    let n = fft_size(sample_rate);
    let len = left.len().min(right.len());
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    #[allow(clippy::cast_precision_loss)]
    let window: Vec<f64> = (0..n)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos())
        .collect();
    let w2: f64 = window.iter().map(|w| w * w).sum();
    let bins = n / 2 + 1;
    let mut acc = [vec![0.0; bins], vec![0.0; bins], vec![0.0; bins]];
    let (mut in_l, mut in_r) = (fft.make_input_vec(), fft.make_input_vec());
    let (mut out_l, mut out_r) = (fft.make_output_vec(), fft.make_output_vec());
    let mut scratch = fft.make_scratch_vec();
    let mut frames = 0usize;
    // Frames start every n/2; a file shorter than n is zero padded (one
    // frame), and the tail past the last full frame gets its own.
    let mut start = 0usize;
    loop {
        for (i, w) in window.iter().enumerate() {
            let j = start + i;
            let (l, r) = if j < len {
                (f64::from(left[j]), f64::from(right[j]))
            } else {
                (0.0, 0.0)
            };
            in_l[i] = l * w;
            in_r[i] = r * w;
        }
        fft.process_with_scratch(&mut in_l, &mut out_l, &mut scratch)
            .expect("buffer sizes come from the plan");
        fft.process_with_scratch(&mut in_r, &mut out_r, &mut scratch)
            .expect("buffer sizes come from the plan");
        for k in 0..bins {
            let (a, b) = (out_l[k], out_r[k]);
            acc[0][k] += a.norm_sqr();
            acc[1][k] += b.norm_sqr();
            acc[2][k] += a.re * b.re + a.im * b.im;
        }
        frames += 1;
        if start + n >= len {
            break;
        }
        start += n / 2;
    }
    // Mean square of the windowed frame = power / Σw²; one-sided: interior
    // bins count twice. Frames that run past the end hold zeros, so the
    // frame count is the share of the file each frame stands for.
    #[allow(clippy::cast_precision_loss)]
    let norm = |k: usize| {
        let side = if k == 0 || k == n / 2 { 1.0 } else { 2.0 };
        side / (n as f64 * w2 * frames as f64)
    };
    let scale =
        |v: &[f64]| -> Vec<f64> { v.iter().enumerate().map(|(k, x)| x * norm(k)).collect() };
    let (l, r, c) = (scale(&acc[0]), scale(&acc[1]), scale(&acc[2]));
    #[allow(clippy::cast_precision_loss)]
    WelchSpectra {
        bin_hz: sample_rate / n as f64,
        power: l.iter().zip(&r).map(|(a, b)| (a + b) / 2.0).collect(),
        left: l,
        right: r,
        cross: c,
    }
}

/// Sum of `v` over `[from_hz, to_hz)`, each bin weighted by the share of
/// its width `[f − Δ/2, f + Δ/2)` that falls in the range.
fn band_sum(v: &[f64], bin_hz: f64, from_hz: f64, to_hz: f64) -> f64 {
    let mut s = 0.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let first = ((from_hz / bin_hz - 0.5).floor().max(0.0)) as usize;
    for (k, x) in v.iter().enumerate().skip(first) {
        #[allow(clippy::cast_precision_loss)]
        let lo = (k as f64 - 0.5) * bin_hz;
        let hi = lo + bin_hz;
        if lo >= to_hz {
            break;
        }
        let overlap = (hi.min(to_hz) - lo.max(from_hz)).max(0.0) / bin_hz;
        s += x * overlap;
    }
    s
}

fn spectrum(w: &WelchSpectra, top_hz: f64) -> Spectrum {
    let half = 2f64.powf(0.5 / BANDS_PER_OCTAVE);
    let mut freqs_hz = Vec::new();
    let mut level_db = Vec::new();
    let mut k = 0;
    loop {
        let f = MIN_FREQ * 2f64.powf(f64::from(k) / BANDS_PER_OCTAVE);
        if f > top_hz * 1.000_001 {
            break;
        }
        freqs_hz.push(f);
        level_db.push(db10(band_sum(&w.power, w.bin_hz, f / half, f * half)));
        k += 1;
    }
    // Least squares of dB against octaves over the fit range.
    let pts: Vec<(f64, f64)> = freqs_hz
        .iter()
        .zip(&level_db)
        .filter(|(f, _)| (SLOPE_FROM_HZ..=SLOPE_TO_HZ).contains(*f))
        .filter_map(|(f, l)| l.map(|l| ((f / 1_000.0).log2(), l)))
        .collect();
    let slope_db_per_oct = (pts.len() >= 2).then(|| {
        #[allow(clippy::cast_precision_loss)]
        let m = pts.len() as f64;
        let (sx, sy) = pts.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
        let (mx, my) = (sx / m, sy / m);
        let (num, den) = pts.iter().fold((0.0, 0.0), |(n, d), (x, y)| {
            (n + (x - mx) * (y - my), d + (x - mx) * (x - mx))
        });
        num / den
    });
    Spectrum {
        freqs_hz,
        level_db,
        slope_db_per_oct,
    }
}

/// Analyze a stereo signal. `left` and `right` should have the same
/// length (the shorter one bounds the analysis). Offline: allocates.
#[must_use]
pub fn analyze(left: &[f32], right: &[f32], sample_rate: f64) -> AnalysisReport {
    let n = left.len().min(right.len());
    let (left, right) = (&left[..n], &right[..n]);
    let nyquist = sample_rate / 2.0;
    let top_hz = MAX_FREQ.min(0.45 * sample_rate);

    let levels = measure(left, right, sample_rate);
    // The short-term series has a point every second once 3 s are in:
    // the point at the end of a section is that section's loudness (100 ms
    // blocks, and every supported rate is a multiple of 10 Hz).
    let section_loudness = |end_s: f64| {
        levels
            .short_term_series
            .iter()
            .find(|p| (p.time_s - end_s).abs() < 1e-9)
            .and_then(|p| p.short_term_lufs)
    };
    let w = welch(left, right, sample_rate);

    let total = band_sum(&w.power, w.bin_hz, MIN_FREQ, MAX_FREQ.min(nyquist));
    let bands = BANDS
        .iter()
        .map(|&(name, from, to)| {
            let to = to.min(nyquist);
            let p = band_sum(&w.power, w.bin_hz, from, to);
            BandEnergy {
                name,
                from_hz: from,
                to_hz: to,
                level_db: db10(p),
                share_db: (total > 0.0).then(|| p / total).and_then(db10),
            }
        })
        .collect();
    let band_correlation = CORRELATION_BANDS
        .iter()
        .map(|&(name, from, to)| {
            let to = to.min(nyquist);
            let s = |v: &[f64]| band_sum(v, w.bin_hz, from, to);
            BandCorrelation {
                name,
                from_hz: from,
                to_hz: to,
                correlation: correlation(s(&w.cross), s(&w.left), s(&w.right)),
            }
        })
        .collect();

    // Time domain: correlation, M/S, sections.
    let (mut ll, mut rr, mut lr) = (0.0f64, 0.0f64, 0.0f64);
    let mut mono = Vec::with_capacity(n);
    for (&l, &r) in left.iter().zip(right) {
        let (l, r) = (f64::from(l), f64::from(r));
        ll += l * l;
        rr += r * r;
        lr += l * r;
        #[allow(clippy::cast_possible_truncation)]
        mono.push(((l + r) * 0.5) as f32);
    }
    #[allow(clippy::cast_precision_loss)]
    let frames = n.max(1) as f64;
    // M² + S² = (L² + R²) / 2 per sample; M² − S² = L·R.
    let mid_ms = (ll + rr + 2.0 * lr) / 4.0 / frames;
    let side_ms = ((ll + rr - 2.0 * lr) / 4.0 / frames).max(0.0);
    let mono_levels = measure(&mono, &mono, sample_rate);
    let stereo = StereoStats {
        correlation: correlation(lr, ll, rr),
        band_correlation,
        mid_rms_dbfs: db10(mid_ms),
        side_rms_dbfs: db10(side_ms),
        side_to_mid_db: (mid_ms > 0.0).then(|| side_ms / mid_ms).and_then(db10),
        mono_loss_lu: levels
            .integrated_lufs
            .zip(mono_levels.integrated_lufs)
            .map(|(s, m)| s - m),
    };

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let section_len = (SECTION_S * sample_rate).round() as usize;
    let sections = (0..n / section_len.max(1))
        .map(|i| {
            let range = i * section_len..(i + 1) * section_len;
            let (l, r) = (&left[range.clone()], &right[range]);
            let (mut sl, mut sr, mut slr, mut peak) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for (&a, &b) in l.iter().zip(r) {
                let (a, b) = (f64::from(a), f64::from(b));
                sl += a * a;
                sr += b * b;
                slr += a * b;
                peak = peak.max(a.abs()).max(b.abs());
            }
            #[allow(clippy::cast_precision_loss)]
            let rms = (sl + sr) / (2 * section_len) as f64;
            #[allow(clippy::cast_precision_loss)]
            let start_s = (i * section_len) as f64 / sample_rate;
            Section {
                start_s,
                loudness_lufs: section_loudness(start_s + SECTION_S),
                sample_peak_dbfs: (peak > 0.0).then(|| 20.0 * peak.log10()),
                rms_dbfs: db10(rms),
                correlation: correlation(slr, sl, sr),
            }
        })
        .collect();

    AnalysisReport {
        version: ANALYSIS_VERSION,
        levels,
        spectrum: spectrum(&w, top_hz),
        bands,
        stereo,
        sections,
        band_dynamics: band_dynamics(left, right, sample_rate),
        tempo: tempo(left, right, sample_rate),
        peaks: peaks(left, right, sample_rate),
    }
}

/// Tempo range searched, BPM.
const TEMPO_MIN_BPM: f64 = 70.0;
const TEMPO_MAX_BPM: f64 = 180.0;
/// Onset envelope frame, seconds.
const ONSET_HOP_S: f64 = 0.01;

/// Tempo from the autocorrelation of the onset envelope (rises of the
/// log energy over 10 ms frames), with at least 8 s of audio.
fn tempo(left: &[f32], right: &[f32], sample_rate: f64) -> Option<Tempo> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let hop = (ONSET_HOP_S * sample_rate).round() as usize;
    let n = left.len().min(right.len());
    if hop == 0 || n < hop * 800 {
        return None;
    }
    let energy: Vec<f64> = (0..n / hop)
        .map(|i| {
            let e: f64 = (i * hop..(i + 1) * hop)
                .map(|j| {
                    let m = (f64::from(left[j]) + f64::from(right[j])) * 0.5;
                    m * m
                })
                .sum();
            #[allow(clippy::cast_precision_loss)]
            (e / hop as f64 + 1e-10).log10()
        })
        .collect();
    let mut onset: Vec<f64> = energy.windows(2).map(|w| (w[1] - w[0]).max(0.0)).collect();
    #[allow(clippy::cast_precision_loss)]
    let mean = onset.iter().sum::<f64>() / onset.len() as f64;
    for x in &mut onset {
        *x -= mean;
    }
    let ac = |lag: usize| -> f64 { onset.iter().zip(&onset[lag..]).map(|(a, b)| a * b).sum() };
    let zero = ac(0);
    if zero <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lag_of = |bpm: f64| (60.0 / bpm / ONSET_HOP_S).round() as usize;
    let (lo, hi) = (lag_of(TEMPO_MAX_BPM), lag_of(TEMPO_MIN_BPM));
    let (lag, best) = (lo..=hi)
        .map(|l| (l, ac(l)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if best <= 0.0 {
        return None;
    }
    // Refine between frames with a parabola through the peak.
    let (a, c) = (ac(lag - 1), ac(lag + 1));
    let d = a - 2.0 * best + c;
    #[allow(clippy::cast_precision_loss)]
    let exact = lag as f64 + if d < 0.0 { 0.5 * (a - c) / d } else { 0.0 };
    #[allow(clippy::cast_precision_loss)]
    let norm = zero * (onset.len() - lag) as f64 / onset.len() as f64;
    Some(Tempo {
        bpm: 60.0 / (exact * ONSET_HOP_S),
        confidence: (best / norm).clamp(0.0, 1.0),
    })
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[i]
}

/// Band levels over 0.4 s Hann blocks, every 0.2 s; silent blocks out.
fn band_dynamics(left: &[f32], right: &[f32], sample_rate: f64) -> Vec<BandDynamics> {
    let nyquist = sample_rate / 2.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (block, hop) = (
        (DYNAMICS_BLOCK_S * sample_rate).round() as usize,
        (DYNAMICS_HOP_S * sample_rate).round() as usize,
    );
    let len = left.len().min(right.len());
    let n = block.next_power_of_two();
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    #[allow(clippy::cast_precision_loss)]
    let window: Vec<f64> = (0..block)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / block as f64).cos())
        .collect();
    let w2: f64 = window.iter().map(|w| w * w).sum();
    #[allow(clippy::cast_precision_loss)]
    let bin_hz = sample_rate / n as f64;
    let bins = n / 2 + 1;
    let (mut in_l, mut in_r) = (fft.make_input_vec(), fft.make_input_vec());
    let (mut out_l, mut out_r) = (fft.make_output_vec(), fft.make_output_vec());
    let mut scratch = fft.make_scratch_vec();
    let mut power = vec![0.0; bins];
    // Per band: (level, level relative to the block's total) per block.
    let mut levels: Vec<Vec<(f64, f64)>> = vec![Vec::new(); BANDS.len()];
    let mut start = 0usize;
    while hop > 0 && start + block <= len {
        for i in 0..n {
            let (l, r) = if i < block {
                let w = window[i];
                (
                    f64::from(left[start + i]) * w,
                    f64::from(right[start + i]) * w,
                )
            } else {
                (0.0, 0.0)
            };
            in_l[i] = l;
            in_r[i] = r;
        }
        fft.process_with_scratch(&mut in_l, &mut out_l, &mut scratch)
            .expect("buffer sizes come from the plan");
        fft.process_with_scratch(&mut in_r, &mut out_r, &mut scratch)
            .expect("buffer sizes come from the plan");
        #[allow(clippy::cast_precision_loss)]
        for k in 0..bins {
            let side = if k == 0 || k == n / 2 { 1.0 } else { 2.0 };
            power[k] = (out_l[k].norm_sqr() + out_r[k].norm_sqr()) / 2.0 * side / (n as f64 * w2);
        }
        let total = band_sum(&power, bin_hz, MIN_FREQ, MAX_FREQ.min(nyquist));
        if db10(total).is_some_and(|t| t > DYNAMICS_GATE_DB) {
            for (b, &(_, from, to)) in BANDS.iter().enumerate() {
                let p = band_sum(&power, bin_hz, from, to.min(nyquist));
                if let (Some(level), Some(rest)) = (db10(p), db10(total - p)) {
                    levels[b].push((level, level - rest));
                }
            }
        }
        start += hop;
    }
    BANDS
        .iter()
        .zip(levels)
        .map(|(&(name, from, to), v)| {
            let spread = |f: fn(&(f64, f64)) -> f64| -> Option<(f64, f64, f64)> {
                if v.len() < 3 {
                    return None;
                }
                let mut x: Vec<f64> = v.iter().map(f).collect();
                x.sort_by(f64::total_cmp);
                Some((
                    percentile(&x, DYNAMICS_LOW_PCT),
                    percentile(&x, 0.5),
                    percentile(&x, DYNAMICS_HIGH_PCT),
                ))
            };
            let abs = spread(|p| p.0);
            let rel = spread(|p| p.1);
            BandDynamics {
                name,
                from_hz: from,
                to_hz: to.min(nyquist),
                range_db: abs.map(|(lo, _, hi)| hi - lo),
                relative_range_db: rel.map(|(lo, _, hi)| hi - lo),
                relative_peak_db: rel.map(|(_, mid, hi)| hi - mid),
            }
        })
        .collect()
}
